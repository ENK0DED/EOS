<script setup lang="ts">
import {
  acceptServer,
  applyEdits,
  createJsonDrafts,
  createSecretTags,
  guardedWrite,
  hiddenPaths,
  jsonDraftKey,
  refusal,
} from "./editor";
import { computed, nextTick, provide, shallowRef, useTemplateRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { onBeforeRouteLeave, useRoute, useRouter, type RouteLocationRaw } from "vue-router";
import { useEventListener } from "@vueuse/core";
import type { Effect } from "effect";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Tick02Icon, AlertCircleIcon } from "@hugeicons/core-free-icons";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import {
  api,
  isApiError,
  isMissingValue,
  isNotFound,
  isOutdated,
  sameSettings,
  type ApiError,
  type Config,
} from "@/api";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { useHome } from "@/state";
import BackupsPanel from "./BackupsPanel.vue";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import SettingsNavigation from "./SettingsNavigation.vue";
import SettingsSaveBar from "./SettingsSaveBar.vue";
import SettingsBlock from "./SettingsBlock.vue";
import SettingsField from "./SettingsField.vue";
import AppearancePanel from "./AppearancePanel.vue";
import LocationFinder from "./LocationFinder.vue";
import SetupWizard from "./SetupWizard.vue";
import {
  changes,
  deepEqual,
  getAt,
  inEffect,
  pathText,
  setAt,
  takeOver,
  touches,
  type Change,
} from "./draft";
import { problemsAt, rootNode, type Path } from "./schema";
import { containsSecret } from "./secrets";
import { usePartLabel, usePathLabel } from "./labels";
import type { ReadinessState } from "./readiness";
import {
  changesIn,
  isSectionId,
  blockPaths,
  sections,
  type Section,
  type SectionId,
} from "./sections";
import { needsSetup, openSteps } from "./setup";

const { t } = useI18n();
const route = useRoute();
const router = useRouter();
provide(
  "initialField",
  computed(() => (typeof route.query.path === "string" ? route.query.path : "")),
);
const {
  config,
  busy,
  saved,
  autosaves,
  unsavedFor,
  settingsLock,
  loading,
  loadError,
  error: notice,
  hold,
  read,
  doubtSettings,
  readSettings,
  refresh,
} = useHome();

const readiness = shallowRef<ReadinessState>("loading");
let readinessCheck = 0;
async function checkReadiness() {
  const check = ++readinessCheck;
  // An older server takes the route for the path of a setting it does not have.
  const answer = await read(api.readiness()).catch((error: unknown) =>
    isApiError(error) && (isNotFound(error) || isMissingValue(error)) ? "absent" : "failed",
  );
  if (check === readinessCheck) readiness.value = answer;
}
watch(config, (next) => next && void checkReadiness(), { immediate: true });

const base = shallowRef<Config | null>(null);
const draft = shallowRef<Config | null>(null);
provide(
  "weatherProvider",
  computed(() => draft.value?.weather?.provider),
);
provide(
  "solarProvider",
  computed(() => draft.value?.pvforecast?.provider),
);
const errors = shallowRef<Record<string, string>>({});
const root = rootNode();
const open = computed<Change[]>(() =>
  base.value && draft.value ? changes(root, base.value, draft.value) : [],
);

const jsonDrafts = createJsonDrafts();
provide(jsonDraftKey, jsonDrafts);
const invalid = computed(jsonDrafts.entries);
const secretTags = createSecretTags((path) => read(api.configValue(path)));
const pathLabel = usePathLabel();
const pending = computed(() => [
  ...open.value,
  ...invalid.value.filter((field) => !open.value.some((write) => touches(field, write.path))),
]);

/** An edit that waits for a decision, because the server's value changed as well. */
type Conflict = { path: Path; removal: boolean };
const raised = shallowRef<Conflict[]>([]);
const conflicts = computed(() => raised.value.filter(stillOpen));
function stillOpen({ path, removal }: Conflict) {
  if (invalid.value.some((field) => touches(field, path))) return true;
  const [server, own] = [getAt(base.value, path), getAt(draft.value, path)];
  return removal ? server !== undefined && own === undefined : !deepEqual(server, own);
}
/** Add conflicts, one for each path, and drop those that are settled. */
function raise(found: readonly Conflict[]) {
  const all = [...raised.value, ...found].filter(stillOpen);
  raised.value = [...new Map(all.map((item) => [JSON.stringify(item.path), item])).values()];
}

const heading = useTemplateRef("heading");
const conflictList = useTemplateRef("conflictList");
async function settle(conflict: Conflict, useServer: boolean) {
  const { path } = conflict;
  secretTags.forget(pathText(path));
  if (useServer && draft.value) {
    for (const field of invalid.value) if (touches(field, path)) jsonDrafts.change(field.path);
    draft.value = takeOver(draft.value, base.value, path);
  } else beginSecrets(path);
  clearErrors(path);
  raised.value = raised.value.filter((item) => item !== conflict);
  // The pressed button is gone: go on with the next decision, or with the page.
  await nextTick();
  (conflictList.value?.querySelector("button") ?? heading.value)?.focus();
}

function loadDraft(next: Config, pending: readonly Change[]) {
  const shown =
    base.value && draft.value
      ? { base: base.value, draft: draft.value, invalid: invalid.value }
      : undefined;
  const accepted = acceptServer(next, pending, shown);
  base.value = accepted.base;
  draft.value = accepted.draft;
  raise([
    ...accepted.conflicts.map((path) => ({ path, removal: true })),
    ...accepted.changed.map((path) => ({ path, removal: false })),
  ]);
  // A refusal ends with its edit, also when the server turns out to have the value.
  errors.value = Object.fromEntries(
    Object.entries(errors.value).filter(([key]) =>
      open.value.some((change) => pathText(change.path) === key),
    ),
  );
}

watch(
  config,
  (next) => {
    if (next) loadDraft(next, open.value);
  },
  { immediate: true },
);

// Keep the initial step mounted when applying the last missing provider.
const initialSection = config.value && needsSetup(config.value) ? "setup" : "location";
const section = computed<SectionId>(() => {
  const requested = route.params.section;
  if (isSectionId(requested)) return requested;
  return initialSection;
});
const current = computed(() => sections.find((item) => item.id === section.value)!);
const setupNeeded = computed(
  () => !!config.value && openSteps(config.value, readiness.value).length > 0,
);

const pathsOf = (item: Section): Path[] => {
  if (item.id === "advanced") return [[]];
  if (item.id === "setup" || item.id === "backups") return [];
  return blockPaths(item.blocks, draft.value);
};
const counts = computed(() =>
  Object.fromEntries(
    sections.map((item) => [item.id, changesIn(pending.value, pathsOf(item)).length]),
  ),
);

const problems = computed(() =>
  open.value.flatMap((change) => problemsAt(change.path, change.value)),
);
const disabled = computed(() => busy.value !== null || settingsLock.value !== null);

/** Remember the tags of the hidden credentials at or below the path that the draft replaces. */
function beginSecrets(path: Path) {
  for (const secret of hiddenPaths(path, getAt(base.value, path))) {
    const own = getAt(draft.value, secret);
    if (own === getAt(base.value, secret)) secretTags.forget(pathText(secret));
    else if (own !== undefined) secretTags.begin(pathText(secret));
  }
}
function update(path: Path, value: unknown) {
  if (!draft.value) return;
  draft.value = setAt(draft.value, path, value);
  beginSecrets(path);
  raise([]);
  clearErrors(path);
}

function clearErrors(path: Path) {
  const prefix = pathText(path);
  errors.value = Object.fromEntries(
    Object.entries(errors.value).filter(([key]) => key !== prefix && !key.startsWith(`${prefix}/`)),
  );
}

function stageWeatherPreset() {
  update(["weather", "provider"], "OpenMeteo");
  update(["prediction", "weather_fallback_providers"], ["BrightSky", "ClearOutside"]);
  update(["prediction", "weather_max_age_hours"], 3);
}

/** Whether both answers show the same settings, for a server without tags also computed values. */
const same = (left: Config | null, right: Config | null) =>
  sameSettings(left, right) ?? deepEqual(left, right);

/**
 * Write the open changes below the paths one after another; stop at the first refusal. Part of a
 * held operation. Only what the server has afterwards counts. The settings then in effect if that
 * is what was written, else null. Before a save of the file they must also be what the page showed
 * and nothing else may change between the writes, since the file gets all of it.
 */
async function write(paths: readonly Path[] = [[]], forFile = false): Promise<Config | null> {
  // Not behind a change that waits in the server, and against the values of now.
  const seen = config.value;
  if (!(await readSettings())) return null;
  await nextTick();
  if (conflicts.value.some((item) => paths.some((scope) => touches(item, scope)))) return null;
  if (forFile && !same(seen, config.value)) return changedMeanwhile();
  const edits = open.value;
  const before = config.value;
  const send = guardedWrite(api, base.value, secretTags, forFile ? before : null);
  const program = applyEdits(edits, paths, send, invalid.value, base.value);
  if (!program) return null;
  if (changesIn(edits, paths).length === 0) return before;
  doubtSettings();
  const { accepted, remaining, last, failed } = await read(program);
  accepted.forEach(secretTags.forget);
  if (last) loadDraft(last, remaining);
  const reason = failed && refusal(failed.error);
  const uncertain = reason === "unanswered" || reason === "stale";
  const known = await readSettings(last || uncertain ? false : undefined);
  await nextTick();
  errors.value = {};
  if (failed) {
    const { path, error } = failed;
    const edit = edits.find((change) => pathText(change.path) === path)!;
    // The write may have taken effect, also one that the browser repeated after a broken
    // connection and that found the value of the first one. Only the server's value tells.
    if (uncertain && known && inEffect(config.value, edit)) {
      const others = changes(root, last ?? before, config.value).some(
        (change) => !touches(change, edit.path),
      );
      if (others || (forFile && isOutdated(error))) return changedMeanwhile();
      // Nobody knows what else happened until the answer got lost, e.g. to a hidden secret.
      if (forFile) {
        notice.value = t("settings.unconfirmed");
        return null;
      }
      return changesIn(pending.value, paths).length === 0 ? config.value : null;
    }
    // The edit itself was not refused. It stays open.
    if (isOutdated(error)) return changedMeanwhile();
    if (reason === "stale")
      raise(secretTags.below(path).map((key) => ({ path: key.split("/"), removal: false })));
    const secret = containsSecret(edit.path.at(-1) ?? "", edit.value);
    errors.value = {
      [path]: reason || secret ? t(`settings.refusal.${reason ?? "secret"}`) : error.message,
    };
    return null;
  }
  if (known && last && !same(last, config.value)) return changedMeanwhile();
  return known && changesIn(remaining, paths).length === 0 ? last : null;
}
function changedMeanwhile() {
  notice.value = t("settings.changedMeanwhile");
  return null;
}
const apply = async (paths?: readonly Path[]) => !!(await hold("settings", () => write(paths)));

function discard() {
  raised.value = [];
  secretTags.clear();
  jsonDrafts.discard();
  if (base.value) draft.value = structuredClone(base.value);
  errors.value = {};
}

/** Write everything and the file. True only if the file is known to hold the settings in effect. */
const save = async () =>
  !!(await hold("save", async () => {
    const applied = await write([[]], true);
    if (!applied) return false;
    doubtSettings();
    let written: Config | null = null;
    try {
      written = await read(api.saveConfig(applied));
    } catch (error) {
      if (!isApiError(error) || !isOutdated(error)) throw error;
    } finally {
      await readSettings(written !== null);
    }
    if (!written) return changedMeanwhile();
    // The file cannot keep an empty value over a default, nor one that the environment sets.
    if (saved.value === false) {
      if (!same(written, config.value)) return changedMeanwhile();
      notice.value = t("settings.notStorable");
    }
    return saved.value === true;
  }));

/** Save everything, then tell with a fresh answer whether something is missing. */
async function finish(): Promise<boolean> {
  if (!(await save())) return false;
  await checkReadiness();
  return pending.value.length === 0;
}

/**
 * Replace all settings. The confirmed discard holds unless nothing was replaced for certain: the
 * server refused, or the request was never sent.
 */
const replaceAll = (action: string, answer: Effect.Effect<Config, ApiError>, inFile: boolean) =>
  hold(action, async () => {
    if (!(await readSettings())) return;
    doubtSettings();
    const failure = await read(answer).then(
      () => null,
      (error: unknown) => error,
    );
    const refused = isApiError(failure) && refusal(failure) === null;
    if (!refused) discard();
    await readSettings(refused ? undefined : failure === null && inFile);
    if (refused) throw failure;
    if (failure !== null) notice.value = t("settings.replaced");
  });
const reset = () => replaceAll("reset", api.resetConfig(), true);
const revert = (id: string) => replaceAll("revert", api.revertConfig(id), false);

const confirmDiscard = shallowRef(false);
const leaving = shallowRef<RouteLocationRaw | null>(null);
onBeforeRouteLeave((to) => {
  if (pending.value.length === 0 || leaving.value === to.fullPath) return true;
  leaving.value = to.fullPath;
  return false;
});
useEventListener(window, "beforeunload", (event: BeforeUnloadEvent) => {
  if (pending.value.length > 0) event.preventDefault();
});
const refused = computed(() => {
  const [path, message] = Object.entries(errors.value)[0] ?? [];
  return path === undefined ? null : { path: pathLabel(path.split("/")), message };
});
function leave() {
  const target = leaving.value;
  discard();
  if (target) void router.push(target);
}

// A link to a field moves to it. The sections around it open by themselves.
watch(
  () => route.query.path,
  async (path) => {
    if (typeof path !== "string") return;
    await nextTick();
    const field = document.getElementById("field-" + path);
    field?.querySelector<HTMLElement>("input, textarea, button")?.focus();
  },
  { immediate: true, flush: "post" },
);

const parts = computed(() => Object.keys(root.props ?? {}));
const part = computed(() => {
  const requested = route.query.part;
  return typeof requested === "string" && parts.value.includes(requested) ? requested : "general";
});
const partLabel = usePartLabel();
const partOptions = computed(() =>
  parts.value.map((value) => ({
    value,
    label: partLabel(value),
    changed: changesIn(pending.value, [[value]]).length > 0,
  })),
);
function choosePart(next: unknown) {
  if (typeof next === "string") void router.replace({ query: { ...route.query, part: next } });
}

const saveMode = computed(() => config.value?.general?.config_save_mode ?? null);
const saveInterval = computed(
  () => getAt(config.value, ["general", "config_save_interval_sec"]) as number | null,
);
const automatic = computed(() => saveMode.value === "AUTOMATIC" && autosaves.value);
/** The server skips the automatic save, for example of a file that somebody edited. */
const overdue = computed(() => unsavedFor.value > 2 * (saveInterval.value ?? 0) * 1000 + 30_000);
const status = computed(() => {
  if (pending.value.length > 0) return "pending";
  if (saved.value === null) return "unknown";
  if (saved.value) return "saved";
  return automatic.value && !overdue.value ? "automatic" : "unsaved";
});
</script>

<template>
  <div class="settings">
    <div class="page-title line flex-wrap">
      <div>
        <h1>{{ t("settings.title") }}</h1>
        <p class="muted">{{ t("settings.subtitle") }}</p>
      </div>
      <Badge v-if="config" :variant="status === 'saved' ? 'secondary' : 'default'" role="status">
        <HugeiconsIcon
          :icon="status !== 'saved' ? AlertCircleIcon : Tick02Icon"
          :stroke-width="2"
          aria-hidden="true"
        />
        {{ t(`settings.status.${status}`, { n: pending.length }) }}
      </Badge>
    </div>

    <div v-if="!config && loading" class="panel muted state" role="status">
      {{ t("ui.loading") }}
    </div>
    <div v-else-if="!config" class="panel state" role="alert">
      <p class="problem">{{ loadError ?? t("ui.failed") }}</p>
      <Button variant="outline" @click="refresh()">{{ t("ui.retry") }}</Button>
    </div>

    <div v-else-if="draft && base" class="layout">
      <SettingsNavigation :section="section" :setup-needed="setupNeeded" :counts="counts" />

      <div class="content panel">
        <div
          v-if="settingsLock === 'queued' || (settingsLock && !busy)"
          class="line flex-wrap gap-3"
        >
          <p role="alert" class="problem min-w-0 flex-1 basis-64">
            {{ t(`settings.lock.${settingsLock}`) }}
          </p>
          <Button v-if="settingsLock === 'unread'" variant="outline" @click="readSettings()">{{
            t("ui.retry")
          }}</Button>
        </div>
        <div v-if="conflicts.length" ref="conflictList" class="grid gap-4">
          <div
            v-for="item in conflicts"
            :key="JSON.stringify(item.path)"
            class="line flex-wrap gap-3"
          >
            <p role="alert" class="problem">
              {{
                t(item.removal ? "settings.removalConflict" : "settings.editConflict", {
                  path: pathLabel(item.path),
                })
              }}
            </p>
            <Button variant="outline" :disabled="disabled" @click="settle(item, true)">{{
              item.removal
                ? t("settings.keepEntry", { name: item.path.at(-1) })
                : t("settings.useServer")
            }}</Button>
            <Button variant="outline" :disabled="disabled" @click="settle(item, false)">{{
              item.removal
                ? t("settings.confirmRemoval", { name: item.path.at(-1) })
                : t("settings.keepEdit")
            }}</Button>
          </div>
        </div>
        <div class="content-head">
          <h2 ref="heading" tabindex="-1" class="section-title">
            {{ t(`settings.section.${section}`) }}
          </h2>
          <p class="muted">{{ t(`settings.sectionHint.${section}`) }}</p>
        </div>

        <div v-if="section === 'weather'" class="line flex-wrap gap-3">
          <p class="muted min-w-0 flex-1 basis-64" id="weather-preset">
            {{ t("settings.weather.presetHint") }}
          </p>
          <Button
            variant="outline"
            :disabled="disabled"
            aria-describedby="weather-preset"
            @click="stageWeatherPreset"
          >
            {{ t("settings.weather.preset") }}
          </Button>
        </div>

        <LocationFinder
          v-if="section === 'location'"
          :home-assistant="readiness !== 'loading' && readiness !== 'absent'"
          :disabled="disabled"
          @update="update"
        />

        <SetupWizard
          v-if="section === 'setup'"
          :config="config"
          :draft="draft"
          :base="base"
          :pending="pending"
          :errors="errors"
          :disabled="disabled"
          :readiness="readiness"
          :saved="saved === true"
          :apply="apply"
          :finish="finish"
          @recheck="checkReadiness"
          @update="update"
        />

        <AppearancePanel
          v-else-if="section === 'appearance'"
          :draft="draft"
          :disabled="disabled"
          :errors="errors"
          @update="update"
        />
        <BackupsPanel
          v-else-if="section === 'backups'"
          :pending="pending.length"
          :disabled="disabled"
          @save="save"
          @reset="reset"
          @revert="revert"
        />

        <template v-else-if="section === 'advanced'">
          <Field class="part">
            <FieldLabel class="part-label">{{ t("settings.partLabel") }}</FieldLabel>
            <Select :value="part" @value-change="choosePart">
              <SelectOptions :options="partOptions" />
            </Select>
          </Field>
          <SettingsField
            v-if="root.props?.[part]"
            :key="part"
            :node="root.props[part]!"
            :path="[part]"
            :value="getAt(draft, [part])"
            :base="getAt(base, [part])"
            :errors="errors"
            :label="partLabel(part)"
            :disabled="disabled"
            @update="update"
          />
        </template>

        <template v-else>
          <SettingsBlock
            v-for="block in current.blocks"
            :key="JSON.stringify(block)"
            :block="block"
            :draft="draft"
            :base="base"
            :errors="errors"
            :disabled="disabled"
            @update="update"
          />
        </template>
      </div>
    </div>

    <SettingsSaveBar
      v-if="config && (pending.length > 0 || (saved === false && section !== 'backups'))"
      :pending="pending.length"
      :problems="problems.length + invalid.length + conflicts.length"
      :refused="refused"
      :automatic="automatic"
      :overdue="overdue"
      :save-interval="saveInterval"
      :disabled="disabled"
      @discard="confirmDiscard = true"
      @apply="apply()"
      @save="save"
    />

    <ConfirmDialog
      v-model:open="confirmDiscard"
      :title="t('settings.discardTitle')"
      :description="t('settings.discardText', { n: pending.length })"
      :confirm-label="t('settings.discard')"
      :disabled="disabled"
      danger
      @confirm="discard"
    />
    <ConfirmDialog
      :open="leaving !== null && pending.length > 0"
      :title="t('settings.leaveTitle')"
      :description="t('settings.leaveText', { n: pending.length })"
      :confirm-label="t('settings.leave')"
      :disabled="busy !== null"
      danger
      @update:open="(value) => !value && (leaving = null)"
      @confirm="leave"
    />
  </div>
</template>

<style scoped>
.settings:has(.bar) {
  padding-bottom: 220px;
}
.settings {
  min-width: 0;
}
.state {
  display: grid;
  gap: 12px;
  justify-items: start;
}
.layout {
  display: grid;
  grid-template-columns: 236px minmax(0, 1fr);
  gap: 20px;
  align-items: start;
}
.content {
  display: grid;
  gap: 24px;
  min-width: 0;
}
.content-head {
  display: grid;
  gap: 4px;
}
.section-title {
  font-size: 24px;
}
.part {
  display: grid;
  gap: 6px;
  max-width: 360px;
}
.part-label {
  font-size: 14px;
  font-weight: 600;
}
@media (max-width: 860px) {
  .layout {
    grid-template-columns: minmax(0, 1fr);
  }
}
@media (max-width: 520px) {
  .content {
    padding: 18px 16px;
  }
}
</style>
