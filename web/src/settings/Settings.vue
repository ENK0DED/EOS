<script setup lang="ts">
import { acceptServer, applyEdits, createJsonDrafts, jsonDraftKey, saveEdits } from "./editor";
import { computed, provide, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { onBeforeRouteLeave, useRoute, useRouter, type RouteLocationRaw } from "vue-router";
import { useEventListener } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Tick02Icon, ArrowDown01Icon, AlertCircleIcon } from "@hugeicons/core-free-icons";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectItemIndicator,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/vue/select";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { api, type Config } from "@/api";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { useHome } from "@/state";
import BackupsPanel from "./BackupsPanel.vue";
import ConfirmDialog from "./ConfirmDialog.vue";
import SettingsNavigation from "./SettingsNavigation.vue";
import SettingsSaveBar from "./SettingsSaveBar.vue";
import SettingsBlock from "./SettingsBlock.vue";
import SettingsField from "./SettingsField.vue";
import SetupWizard from "./SetupWizard.vue";
import { changes, getAt, pathText, setAt, touches, type Change } from "./draft";
import { nodeAt, problemsOf, providerSettings, rootNode, titleOf, type Path } from "./schema";
import {
  changesIn,
  isSectionId,
  providerSections,
  sectionPaths,
  sections,
  type Section,
  type SectionId,
} from "./sections";
import { needsSetup } from "./setup";

const { t, te } = useI18n();
const route = useRoute();
const router = useRouter();
provide("initialField", typeof route.query.path === "string" ? route.query.path : "");
const { config, busy, unsaved, loading, loadError, execute, applyConfig, refresh } = useHome();

const base = shallowRef<Config | null>(null);
const draft = shallowRef<Config | null>(null);
provide(
  "weatherProvider",
  computed(() => draft.value?.weather?.provider),
);
const errors = shallowRef<Record<string, string>>({});
const root = rootNode();
const open = computed<Change[]>(() =>
  base.value && draft.value ? changes(root, base.value, draft.value) : [],
);

const jsonDrafts = createJsonDrafts();
provide(jsonDraftKey, jsonDrafts);
const invalid = computed(jsonDrafts.entries);
const pending = computed(() => [
  ...open.value,
  ...invalid.value.filter((field) => !open.value.some((write) => touches(field, write.path))),
]);

const conflicts = shallowRef<Path[]>([]);
function removalPending(path: Path) {
  return getAt(base.value, path) !== undefined && getAt(draft.value, path) === undefined;
}

function resolveRemoval(path: Path, keep: boolean) {
  if (keep) update(path, getAt(base.value, path));
  conflicts.value = conflicts.value.filter((item) => item !== path);
}

function loadDraft(next: Config, pending: readonly Change[]) {
  const accepted = acceptServer(next, pending);
  base.value = accepted.base;
  draft.value = accepted.draft;
  const unresolved = [...conflicts.value, ...accepted.conflicts].filter(removalPending);
  conflicts.value = [...new Map(unresolved.map((path) => [JSON.stringify(path), path])).values()];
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
const setupNeeded = computed(() => (config.value ? needsSetup(config.value) : false));

const providerPaths = (name: string): Path[] =>
  providerSettings(getAt(draft.value, [name, "provider"]) as string | null, providerSections);
const pathsOf = (item: Section): Path[] => {
  if (item.id === "advanced") return [[]];
  if (item.id === "setup" || item.id === "backups") return [];
  return sectionPaths(item, providerPaths);
};
const counts = computed(() =>
  Object.fromEntries(
    sections.map((item) => [item.id, changesIn(pending.value, pathsOf(item)).length]),
  ),
);

const problems = computed(() =>
  open.value.flatMap((change) => problemsOf(nodeAt(change.path), change.value, change.path)),
);
const disabled = computed(() => busy.value !== null);

function update(path: Path, value: unknown) {
  if (!draft.value) return;
  draft.value = setAt(draft.value, path, value);
  conflicts.value = conflicts.value.filter(removalPending);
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

/** Write the open changes below the paths one after another; stop at the first refusal. */
async function apply(paths: readonly Path[] = [[]]): Promise<boolean> {
  if (conflicts.value.some((path) => paths.some((scope) => touches({ path }, scope)))) return false;
  const program = applyEdits(open.value, paths, api.setConfig, invalid.value);
  if (!program) return false;
  const outcome = await execute(program, "settings");
  if (!outcome) return false;
  if (outcome.last) {
    loadDraft(outcome.last, outcome.remaining);
    applyConfig(outcome.last, outcome.persistence === "pending");
  }
  errors.value = outcome.failed ? { [outcome.failed.path]: outcome.failed.message } : {};
  return outcome.failed === null && changesIn(outcome.remaining, paths).length === 0;
}

function discard() {
  conflicts.value = [];
  jsonDrafts.discard();
  if (base.value) draft.value = structuredClone(base.value);
  errors.value = {};
}

async function save(): Promise<boolean> {
  if (!(await apply())) return false;
  const saved = await execute(saveEdits(api.saveConfig), "save");
  if (!saved) return false;
  applyConfig(saved.last, false);
  return true;
}
async function reset() {
  const next = await execute(api.resetConfig(), "reset");
  if (next) {
    discard();
    applyConfig(next, false);
  }
}
async function revert(id: string) {
  const next = await execute(api.revertConfig(id), "revert");
  if (next) {
    discard();
    applyConfig(next, true);
  }
}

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
  return path === undefined ? null : { path, message };
});
function leave() {
  const target = leaving.value;
  discard();
  if (target) void router.push(target);
}

const parts = computed(() => Object.keys(root.props ?? {}));
const part = computed(() => {
  const requested = route.query.part;
  return typeof requested === "string" && parts.value.includes(requested) ? requested : "general";
});
const partLabel = (key: string) =>
  te(`settings.part.${key}`) ? t(`settings.part.${key}`) : titleOf(key, undefined);
function choosePart(next: unknown) {
  if (typeof next === "string") void router.replace({ query: { ...route.query, part: next } });
}

const saveMode = computed(() => config.value?.general?.config_save_mode ?? null);
const saveInterval = computed(
  () => getAt(config.value, ["general", "config_save_interval_sec"]) as number | null,
);
const status = computed(() => {
  if (pending.value.length > 0) return "pending";
  if (unsaved.value) return saveMode.value === "AUTOMATIC" ? "automatic" : "unsaved";
  return "saved";
});
</script>

<template>
  <div class="settings">
    <div class="page-title line flex-wrap">
      <div>
        <h1>{{ t("settings.title") }}</h1>
        <p class="subtitle">{{ t("settings.subtitle") }}</p>
      </div>
      <Badge
        v-if="config"
        :variant="status === 'saved' ? 'secondary' : 'default'"
        class="status"
        role="status"
      >
        <HugeiconsIcon
          :icon="status !== 'saved' ? AlertCircleIcon : Tick02Icon"
          :stroke-width="2"
          aria-hidden="true"
        />
        {{ t(`settings.status.${status}`, { n: pending.length }) }}
      </Badge>
    </div>

    <div v-if="!config && loading" class="panel state" role="status">{{ t("ui.loading") }}</div>
    <div v-else-if="!config" class="panel state" role="alert">
      <p>{{ loadError ?? t("ui.failed") }}</p>
      <Button variant="outline" @click="refresh()">{{ t("ui.retry") }}</Button>
    </div>

    <div v-else-if="draft && base" class="layout">
      <SettingsNavigation :section="section" :setup-needed="setupNeeded" :counts="counts" />

      <div class="content panel">
        <div v-for="path in conflicts" :key="pathText(path)" class="line flex-wrap gap-3">
          <p role="alert" class="problem">
            {{ t("settings.removalConflict", { path: pathText(path) }) }}
          </p>
          <Button variant="outline" :disabled="disabled" @click="resolveRemoval(path, true)">{{
            t("settings.keepEntry", { name: path.at(-1) })
          }}</Button>
          <Button variant="outline" :disabled="disabled" @click="resolveRemoval(path, false)">{{
            t("settings.confirmRemoval", { name: path.at(-1) })
          }}</Button>
        </div>
        <div class="content-head">
          <h2 class="section-title">{{ t(`settings.section.${section}`) }}</h2>
          <p class="lead">{{ t(`settings.sectionHint.${section}`) }}</p>
        </div>

        <div v-if="section === 'weather'" class="line flex-wrap gap-3">
          <p class="lead min-w-0 flex-1 basis-64" id="weather-preset">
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

        <SetupWizard
          v-if="section === 'setup'"
          :config="config"
          :draft="draft"
          :base="base"
          :errors="errors"
          :disabled="disabled"
          :apply="apply"
          :finish="save"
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
              <SelectTrigger class="part-trigger"
                ><SelectValue /><HugeiconsIcon
                  :icon="ArrowDown01Icon"
                  :stroke-width="2"
                  aria-hidden="true"
              /></SelectTrigger>
              <SelectContent class="popup">
                <SelectItem v-for="key in parts" :key="key" :value="key" class="option"
                  >{{ partLabel(key)
                  }}<span
                    v-if="changesIn(pending, [[key]]).length"
                    class="dot" /><SelectItemIndicator class="check"
                    ><HugeiconsIcon
                      :icon="Tick02Icon"
                      :stroke-width="2"
                      aria-hidden="true" /></SelectItemIndicator
                ></SelectItem>
              </SelectContent>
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
      v-if="config && (pending.length > 0 || (unsaved && section !== 'backups'))"
      :pending="pending.length"
      :problems="problems.length + invalid.length + conflicts.length"
      :refused="refused"
      :automatic="saveMode === 'AUTOMATIC'"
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
      danger
      @confirm="discard"
    />
    <ConfirmDialog
      :open="leaving !== null && pending.length > 0"
      :title="t('settings.leaveTitle')"
      :description="t('settings.leaveText', { n: pending.length })"
      :confirm-label="t('settings.leave')"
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
.subtitle,
.lead {
  color: var(--quiet);
  font-size: 15px;
}
.status {
  gap: 6px;
  flex: none;
}
.status svg {
  width: 14px;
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
.part-trigger {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-height: 40px;
  padding: 0 12px;
  border: 1px solid var(--border);
  border-radius: 11px;
  background: var(--card);
  font-size: 15px;
}
.part-trigger svg {
  width: 16px;
  color: var(--quiet);
}
.popup {
  z-index: 50;
  min-width: var(--anchor-width);
  max-height: min(360px, var(--available-height, 360px));
  overflow-y: auto;
  background: var(--card);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: 0 8px 28px #0e1b3426;
  padding: 4px;
}
.option {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 8px;
  font-size: 14px;
}
.option[data-highlighted] {
  background: var(--muted);
}
.check {
  margin-left: auto;
  color: var(--primary);
  display: inline-flex;
}
.check svg {
  width: 16px;
}
.dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--sun);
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
