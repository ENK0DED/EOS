<script setup lang="ts">
import {
  acceptServer,
  applyEdits,
  createJsonDrafts,
  createSecretTags,
  guardedWrite,
  hiddenPaths,
  refusal,
} from "./editor";
import { computed, nextTick, shallowRef, useTemplateRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { onBeforeRouteLeave, useRoute, useRouter, type RouteLocationRaw } from "vue-router";
import { useEventListener } from "@vueuse/core";
import type { Effect } from "effect";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  AlertCircleIcon,
  ArrowRight01Icon,
  Delete02Icon,
  PencilEdit02Icon,
  RefreshCwIcon,
  ServerStack01Icon,
  SunCloud01Icon,
  Tick02Icon,
  Undo02Icon,
} from "@hugeicons/core-free-icons";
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
import { toast } from "@/components/ui/toast";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { useHome } from "@/state";
import BackupsPanel from "./BackupsPanel.vue";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import { Message } from "@/components/ui/message";
import SettingsNavigation from "./SettingsNavigation.vue";
import SettingsSaveBar from "./SettingsSaveBar.vue";
import SettingsBlock from "./SettingsBlock.vue";
import SettingRows from "./SettingRows.vue";
import AllSettings from "./AllSettings.vue";
import AppearancePanel from "./AppearancePanel.vue";
import LocationFinder from "./LocationFinder.vue";
import SetupWizard from "./SetupWizard.vue";
import {
  carryOver,
  changes,
  deepEqual,
  getAt,
  inEffect,
  joined,
  problemsIn,
  pathText,
  setAt,
  takeOver,
  touches,
  type Change,
} from "./draft";
import { provideSettings } from "./context";
import { createHomeSource, provideHomeAssistant } from "./home";
import { provideProfiles } from "./pickers/profiles";
import { rootNode, type Path } from "./schema";
import { containsSecret } from "./secrets";
import { removal, restored } from "./entries";
import { coupled, followUps } from "./sources";
import { usePathLabel, useStepName } from "./labels";
import { ownerOf } from "./measurements";
import { areaSections, type ReadinessState } from "./readiness";
import {
  blockRows,
  changesOf,
  hasGap,
  routeTo,
  sectionOfRoute,
  sections,
  type SectionId,
} from "./sections";
import { needsSetup, openSteps } from "./setup";

const { t } = useI18n();
const route = useRoute();
const router = useRouter();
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
const errors = shallowRef<Record<string, string>>({});
const root = rootNode();
const open = computed<Change[]>(() =>
  base.value && draft.value ? changes(root, base.value, draft.value) : [],
);

const jsonDrafts = createJsonDrafts();
const invalid = computed(jsonDrafts.entries);
const secretTags = createSecretTags((path) => read(api.configValue(path)));
const pathLabel = usePathLabel(() => draft.value);
/** A removed entry has its name only in the settings in effect. */
const savedName = useStepName(() => base.value);
const pending = computed(() => [
  ...open.value,
  ...invalid.value.filter((field) => !open.value.some((write) => touches(field, write.path))),
]);

/** The draft as if no entry had been removed, with the names and connections of all of them. */
let complete: Config | null = null;
watch(
  draft,
  (next, before) => {
    if (complete) complete = carryOver(before, next, complete) as Config;
  },
  { flush: "sync" },
);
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
    const together = coupled(path, draft.value, base.value);
    for (const field of invalid.value)
      if (together.some((at) => touches(field, at))) jsonDrafts.change(field.path);
    for (const at of together) draft.value = takeOver(draft.value, base.value, at);
    // An entry that stays also keeps its name and connections, which its removal took along.
    if (conflict.removal)
      for (const [at, value] of restored(draft.value, complete ?? base.value, path, base.value))
        draft.value = setAt(draft.value, at, value);
  } else {
    // What the kept value needs or excludes, now that the settings around it are others.
    if (!conflict.removal)
      for (const [at, value] of followUps(draft.value, base.value, path, getAt(draft.value, path)))
        draft.value = setAt(draft.value, at, value);
    beginSecrets(path);
  }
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
const section = computed<SectionId>(
  () => sectionOfRoute(route.params.section, route.query.path) ?? initialSection,
);
const current = computed(() => sections.find((item) => item.id === section.value)!);
/** Sources and devices have a part of their own, all other settings of the page are together. */
const parts = computed(() => current.value.blocks.filter(({ kind }) => kind !== "settings"));
const settings = computed(() => {
  const blocks = current.value.blocks.filter(({ kind, inside }) => kind === "settings" && !inside);
  // An older server does not report the settings of a newer part and would refuse them.
  return blocks
    .filter(({ path }) => path.length === 1 || getAt(draft.value, path) !== undefined)
    .flatMap(blockRows);
});
const headed = computed(() => new Set(settings.value.map(({ group }) => group[0])).size > 1);
const missing = computed<ReadonlySet<SectionId>>(() => {
  if (!config.value) return new Set();
  const open = openSteps(draft.value, readiness.value, pending.value).length > 0;
  const areas = typeof readiness.value === "object" ? Object.entries(readiness.value.areas) : [];
  return new Set([
    ...(open ? (["setup"] as const) : []),
    ...areas.flatMap(([area, texts]) => (texts.length && areaSections[area]) || []),
    ...sections.filter((item) => hasGap(item, draft.value)).map(({ id }) => id),
  ]);
});
const counts = computed(() =>
  Object.fromEntries(sections.map(({ id }) => [id, changesOf(pending.value, id).length])),
);

const problems = computed(() => problemsIn(open.value, draft.value));
const firstProblem = computed(() => {
  const path = (problems.value[0] ?? invalid.value[0])?.path;
  return path ? { label: pathLabel(path), to: routeTo(draft.value, path) } : null;
});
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

/** Remove a device, room or area with everything that uses it. */
function remove(entry: Path) {
  if (!draft.value) return;
  const before = complete ?? draft.value;
  for (const [path, value] of removal(draft.value, base.value, entry)) update(path, value);
  complete = before;
}

provideSettings({
  draft,
  base,
  errors,
  disabled,
  target: computed(() => (typeof route.query.path === "string" ? route.query.path : "")),
  jsonDrafts,
  update,
  remove,
});

// Every picker of this visit shares one list. A new connection gives a new list.
const homeAssistant = createHomeSource(() => read(api.homeAssistantHome()));
provideHomeAssistant(homeAssistant);
const { home } = homeAssistant;
/** Without Home Assistant or with an older server, there is nothing to try again. */
const homeState = computed(() => {
  const state = homeAssistant.state.value;
  return state === "none" || state === "older" ? "absent" : state;
});
provideProfiles((kind) => read(api.deviceProfiles(kind)));
/** What decides which Home Assistant answers. A new access key has the same mask. */
watch(
  () => getAt(config.value, ["adapter", "homeassistant", "base_url"]),
  (_, before) => before !== undefined && void homeAssistant.renew(),
);
watch(
  () => config.value && JSON.stringify(getAt(config.value, ["adapter"]) ?? null),
  () => config.value && homeAssistant.state.value !== "ready" && void homeAssistant.load(),
  { immediate: true },
);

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
 * Write all open changes one after another; stop at the first refusal. Part of a held operation.
 * Only what the server has afterwards counts. The settings then in effect if that is what was
 * written, else null. Since the file gets all of it, the settings must be what the page showed
 * before, and nothing else may change between the writes.
 */
async function write(): Promise<Config | null> {
  // Not behind a change that waits in the server, and against the values of now.
  const seen = config.value;
  if (!(await readSettings())) return null;
  await nextTick();
  if (conflicts.value.length > 0) return null;
  if (!same(seen, config.value)) return changedMeanwhile();
  const edits = joined(open.value, base.value);
  const before = config.value;
  const send = guardedWrite(api, base.value, secretTags, before);
  const program = applyEdits(edits, send, invalid.value, base.value);
  if (!program) return null;
  if (edits.length === 0) return before;
  doubtSettings();
  const { accepted, remaining, last, failed } = await read(program);
  accepted.forEach(secretTags.forget);
  if (last) loadDraft(last, remaining);
  if (remaining.length === 0) complete = null;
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
      if (others || isOutdated(error)) return changedMeanwhile();
      // Nobody knows what else happened until the answer got lost, e.g. to a hidden secret.
      notice.value = t("settings.unconfirmed");
      return null;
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
  return known && remaining.length === 0 ? last : null;
}
function changedMeanwhile() {
  notice.value = t("settings.changedMeanwhile");
  return null;
}
function discard() {
  raised.value = [];
  complete = null;
  secretTags.clear();
  jsonDrafts.discard();
  if (base.value) draft.value = structuredClone(base.value);
  errors.value = {};
}

/** Write everything and the file. False too if nobody knows what the file holds afterwards. */
const save = async () =>
  !!(await hold("save", async () => {
    const applied = await write();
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
    if (saved.value) toast(t("settings.status.saved"));
    return saved.value !== null;
  }));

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

/** The control of an open row, not the help or the row around it. */
const controlOf = (field: HTMLElement) =>
  field.querySelector<HTMLElement>(
    "input:not([type=hidden], [aria-hidden=true]), textarea, button:not([aria-haspopup=dialog], [aria-expanded=true])",
  );
// A link to a field moves to it. The sections around it open by themselves, and the content of
// some of them is loaded only then.
watch(
  () => route.query.path,
  async (path) => {
    if (typeof path !== "string") return;
    await nextTick();
    for (let frame = 0; frame < 60 && route.query.path === path; frame++) {
      const owner = ownerOf(path.split("/"));
      const field =
        document.getElementById("field-" + path) ??
        (owner && document.getElementById("field-" + owner.join("/")));
      if (field) return controlOf(field)?.focus();
      await new Promise(requestAnimationFrame);
    }
  },
  { immediate: true, flush: "post" },
);

const part = computed(() => {
  const requested = route.query.part;
  return typeof requested === "string" && root.props?.[requested] ? requested : null;
});
function choosePart(next: string | null) {
  void router.replace({ query: { ...route.query, part: next ?? undefined } });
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
      <h1>{{ t("settings.title") }}</h1>
      <Badge v-if="config" :variant="status === 'saved' ? 'neutral' : 'info'" role="status">
        <HugeiconsIcon
          :icon="status !== 'saved' ? AlertCircleIcon : Tick02Icon"
          :stroke-width="2"
          aria-hidden="true"
        />
        {{ t(`settings.status.${status}`, { n: pending.length }) }}
      </Badge>
    </div>

    <div v-if="!config && loading" role="status">
      <span class="sr-only">{{ t("ui.loading") }}</span>
      <div class="page-skeleton" aria-hidden="true"><i /><i /></div>
    </div>
    <div v-else-if="!config" class="panel state" role="alert">
      <Message tone="error" class="w-full">{{ loadError ?? t("ui.failed") }}</Message>
      <Button variant="secondary" @click="refresh()"
        ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.retry")
        }}</Button
      >
    </div>

    <div v-else-if="draft && base" class="layout">
      <SettingsNavigation :section="section" :missing="missing" :counts="counts" />

      <div class="content panel">
        <Message
          v-if="settingsLock === 'queued' || (settingsLock && !busy)"
          role="alert"
          tone="error"
        >
          {{ t(`settings.lock.${settingsLock}`) }}

          <template #actions
            ><Button v-if="settingsLock === 'unread'" variant="secondary" @click="readSettings()"
              ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
                t("ui.retry")
              }}</Button
            >
          </template></Message
        >
        <div v-if="conflicts.length" ref="conflictList" class="grid gap-4">
          <Message
            v-for="item in conflicts"
            :key="JSON.stringify(item.path)"
            role="alert"
            tone="error"
          >
            {{
              t(item.removal ? "settings.removalConflict" : "settings.editConflict", {
                path: item.removal ? savedName(item.path).name : pathLabel(item.path),
              })
            }}

            <template #actions
              ><Button variant="secondary" :disabled="disabled" @click="settle(item, true)"
                ><HugeiconsIcon
                  :icon="item.removal ? Undo02Icon : ServerStack01Icon"
                  :stroke-width="2"
                  aria-hidden="true"
                />{{
                  item.removal
                    ? t("settings.keepEntry", { name: savedName(item.path).name })
                    : t("settings.useServer")
                }}</Button
              >
              <Button variant="secondary" :disabled="disabled" @click="settle(item, false)"
                ><HugeiconsIcon
                  :icon="item.removal ? Delete02Icon : PencilEdit02Icon"
                  :stroke-width="2"
                  aria-hidden="true"
                />{{
                  item.removal
                    ? t("settings.confirmRemoval", { name: savedName(item.path).name })
                    : t("settings.keepEdit")
                }}</Button
              >
            </template></Message
          >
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
            variant="secondary"
            :disabled="disabled"
            aria-describedby="weather-preset"
            @click="stageWeatherPreset"
            ><HugeiconsIcon :icon="SunCloud01Icon" :stroke-width="2" aria-hidden="true" />
            {{ t("settings.weather.preset") }}
          </Button>
        </div>

        <Message v-if="section === 'planning'">{{ t("settings.setup.plansOnly") }}</Message>

        <LocationFinder
          v-if="section === 'location'"
          :home-assistant="readiness !== 'loading' && readiness !== 'absent'"
          :disabled="disabled"
          @update="update"
        />

        <SetupWizard
          v-if="section === 'setup'"
          :config="config"
          :pending="open"
          :readiness="readiness"
          :saved="saved === true"
          :home="home"
          :home-state="homeState"
          @recheck="checkReadiness"
          @ask-home="homeAssistant.load"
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

        <AllSettings
          v-else-if="section === 'advanced'"
          :pending="pending"
          :part="part"
          @choose="choosePart"
        />
        <template v-else>
          <SettingsBlock v-for="block in parts" :key="block.path.join('/')" :block="block" />
          <SettingRows v-if="settings.length" :rows="settings" :headed="headed" />
        </template>
      </div>
    </div>

    <SettingsSaveBar
      v-if="config && (pending.length > 0 || saved === false)"
      :pending="pending.length"
      :problems="problems.length + invalid.length + conflicts.length"
      :first="firstProblem"
      :refused="refused"
      :automatic="automatic"
      :overdue="overdue"
      :save-interval="saveInterval"
      :disabled="disabled"
      @discard="confirmDiscard = true"
      @save="save"
    />

    <ConfirmDialog
      v-model:open="confirmDiscard"
      :title="t('settings.discardTitle')"
      :description="t('settings.discardText', { n: pending.length })"
      :confirm-label="t('settings.discard')"
      :icon="Undo02Icon"
      :disabled="disabled"
      danger
      @confirm="discard"
    />
    <ConfirmDialog
      :open="leaving !== null && pending.length > 0"
      :title="t('settings.leaveTitle')"
      :description="t('settings.leaveText', { n: pending.length })"
      :confirm-label="t('settings.leave')"
      :icon="ArrowRight01Icon"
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
  gap: 24px;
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
  font-size: 1.5rem;
}
@media (width < 840px) {
  .layout {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
