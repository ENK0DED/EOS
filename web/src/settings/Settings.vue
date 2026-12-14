<script setup lang="ts">
import { Effect, Result } from "effect";
import { computed, provide, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { onBeforeRouteLeave, useRoute, useRouter, type RouteLocationRaw } from "vue-router";
import { useEventListener } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Tick02Icon,
  ArrowDown01Icon,
  AlertCircleIcon,
  FloppyDiskIcon,
  Undo02Icon,
} from "@hugeicons/core-free-icons";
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
import SettingsBlock from "./SettingsBlock.vue";
import SettingsField from "./SettingsField.vue";
import SetupWizard from "./SetupWizard.vue";
import { changes, getAt, pathText, rebase, setAt, touches, type Change } from "./draft";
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

function loadDraft(next: Config, pending: readonly Change[]) {
  // The server omits default prediction settings, including after a reset. Compare
  // edits with their effective values while keeping the wire response intact.
  base.value = {
    ...next,
    prediction: {
      price_lookback_days: 35,
      keep_price_history: false,
      weather_fallback_providers: [],
      weather_max_age_hours: 0,
      ...next.prediction,
    },
  };
  draft.value = rebase(base.value, pending) as Config;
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
    sections.map((item) => [item.id, changesIn(open.value, pathsOf(item)).length]),
  ),
);

const problems = computed(() =>
  open.value.flatMap((change) => problemsOf(nodeAt(change.path), change.value, change.path)),
);
const disabled = computed(() => busy.value !== null);

function update(path: Path, value: unknown) {
  if (!draft.value) return;
  draft.value = setAt(draft.value, path, value);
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
  const list = open.value.filter((change) => paths.some((path) => touches(change, path)));
  if (list.length === 0) return true;
  if (list.some((change) => problemsOf(nodeAt(change.path), change.value, change.path).length > 0))
    return false;
  const program = Effect.gen(function* () {
    let last: Config | null = null;
    for (const change of list) {
      const result = yield* Effect.result(api.setConfig(pathText(change.path), change.value));
      if (Result.isFailure(result)) {
        return { last, failed: { path: pathText(change.path), message: result.failure.message } };
      }
      last = result.success;
    }
    return { last, failed: null };
  });
  const outcome = await execute(program, "settings");
  if (!outcome) return false;
  if (outcome.last) {
    // Retain edits outside this step or after the first rejection. Applied
    // credentials must be replaced with the server's masked response.
    const count = outcome.failed
      ? list.findIndex((c) => pathText(c.path) === outcome.failed?.path)
      : list.length;
    const accepted = new Set(list.slice(0, count));
    const pending = open.value.filter((change) => !accepted.has(change));
    loadDraft(outcome.last, pending);
    applyConfig(outcome.last, true);
  }
  errors.value = outcome.failed ? { [outcome.failed.path]: outcome.failed.message } : {};
  return outcome.failed === null;
}

function discard() {
  if (base.value) draft.value = structuredClone(base.value);
  errors.value = {};
}

async function save(): Promise<boolean> {
  if (!(await apply())) return false;
  const saved = await execute(api.saveConfig(), "save");
  if (!saved) return false;
  applyConfig(saved, false);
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
  if (open.value.length === 0 || leaving.value === to.fullPath) return true;
  leaving.value = to.fullPath;
  return false;
});
useEventListener(window, "beforeunload", (event: BeforeUnloadEvent) => {
  if (open.value.length > 0) event.preventDefault();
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
  if (open.value.length > 0) return "pending";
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
        {{ t(`settings.status.${status}`, { n: open.length }) }}
      </Badge>
    </div>

    <div v-if="!config && loading" class="panel state" role="status">{{ t("ui.loading") }}</div>
    <div v-else-if="!config" class="panel state" role="alert">
      <p>{{ loadError ?? t("ui.failed") }}</p>
      <Button variant="outline" @click="refresh()">{{ t("ui.retry") }}</Button>
    </div>

    <div v-else-if="draft && base" class="layout">
      <nav class="sections panel" :aria-label="t('settings.sections')">
        <RouterLink
          v-for="item in sections"
          :key="item.id"
          :to="{ name: 'settings', params: { section: item.id } }"
          :aria-current="item.id === section ? 'page' : undefined"
          class="section-link"
          :data-setup="item.id === 'setup' && setupNeeded ? '' : undefined"
        >
          <HugeiconsIcon :icon="item.icon" :stroke-width="2" aria-hidden="true" />
          <span class="name">{{ t(`settings.section.${item.id}`) }}</span>
          <span
            v-if="counts[item.id]"
            class="count"
            :aria-label="t('settings.changes', { n: counts[item.id] })"
            >{{ counts[item.id] }}</span
          >
          <HugeiconsIcon
            :icon="AlertCircleIcon"
            :stroke-width="2"
            aria-hidden="true"
            v-else-if="item.id === 'setup' && setupNeeded"
            class="alert"
          />
        </RouterLink>
      </nav>

      <div class="content panel">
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
          :pending="open.length"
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
                  }}<span v-if="changesIn(open, [[key]]).length" class="dot" /><SelectItemIndicator
                    class="check"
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

    <div
      v-if="config && (open.length > 0 || (unsaved && section !== 'backups'))"
      class="bar"
      role="region"
      :aria-label="t('settings.changesRegion')"
    >
      <div class="wrap bar-inner">
        <p class="bar-text">
          <template v-if="open.length > 0">
            {{ t("settings.pending", { n: open.length }) }}
            <span v-if="problems.length > 0" class="bar-problem">{{
              t("settings.fixFirst", { n: problems.length })
            }}</span>
            <span v-else-if="refused" class="bar-problem" role="alert">{{
              t("settings.refused", refused)
            }}</span>
          </template>
          <template v-else-if="saveMode === 'AUTOMATIC'">{{
            t("settings.autosave", { n: saveInterval ?? 0 })
          }}</template>
          <template v-else>{{ t("settings.notSaved") }}</template>
        </p>
        <div class="bar-actions">
          <template v-if="open.length > 0">
            <Button variant="ghost" size="lg" :disabled="disabled" @click="confirmDiscard = true"
              ><HugeiconsIcon :icon="Undo02Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.discard")
              }}</Button
            >
            <Button
              variant="outline"
              size="lg"
              :disabled="disabled || problems.length > 0"
              @click="apply()"
              >{{ t("settings.apply") }}</Button
            >
          </template>
          <Button size="lg" :disabled="disabled || problems.length > 0" @click="save"
            ><HugeiconsIcon :icon="FloppyDiskIcon" :stroke-width="2" aria-hidden="true" />{{
              open.length > 0 ? t("settings.applySave") : t("settings.save")
            }}</Button
          >
        </div>
      </div>
    </div>

    <ConfirmDialog
      v-model:open="confirmDiscard"
      :title="t('settings.discardTitle')"
      :description="t('settings.discardText', { n: open.length })"
      :confirm-label="t('settings.discard')"
      danger
      @confirm="discard"
    />
    <ConfirmDialog
      :open="leaving !== null && open.length > 0"
      :title="t('settings.leaveTitle')"
      :description="t('settings.leaveText', { n: open.length })"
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
.bar {
  max-height: 48dvh;
  overflow: auto;
}
.bar-text {
  overflow-wrap: anywhere;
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
.sections {
  position: sticky;
  top: 16px;
  display: grid;
  gap: 2px;
  padding: 10px;
}
.section-link {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 11px;
  font-size: 14px;
  font-weight: 580;
  color: var(--quiet);
  text-decoration: none;
}
.section-link svg {
  width: 17px;
  height: 17px;
  flex: none;
}
.section-link:hover,
.section-link[aria-current] {
  background: var(--muted);
  color: var(--primary);
}
.name {
  flex: 1;
  min-width: 0;
}
.count {
  min-width: 20px;
  height: 20px;
  padding: 0 6px;
  border-radius: 10px;
  background: var(--sun);
  color: #2a1a00;
  font-size: 12px;
  font-weight: 700;
  display: grid;
  place-items: center;
}
.alert {
  color: var(--sun);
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
.bar {
  position: fixed;
  left: 0;
  right: 0;
  bottom: 0;
  z-index: 20;
  background: var(--card);
  border-top: 1px solid var(--border);
  box-shadow: 0 -6px 24px #0e1b3414;
  padding: 12px 0 max(12px, env(safe-area-inset-bottom));
}
.bar-inner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.bar-text {
  font-size: 14px;
  font-weight: 600;
}
.bar-problem {
  display: block;
  color: var(--danger, #c2272d);
  font-weight: 500;
}
.bar-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}
@media (max-width: 860px) {
  .layout {
    grid-template-columns: minmax(0, 1fr);
  }
  .sections {
    position: static;
    display: flex;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 6px;
    border-radius: 14px;
  }
  .section-link {
    flex: none;
    padding: 8px 10px;
  }
}
@media (max-width: 520px) {
  .content {
    padding: 18px 16px;
  }
  .bar-actions {
    width: 100%;
  }
  .bar-actions > * {
    flex: 1;
  }
}
</style>
