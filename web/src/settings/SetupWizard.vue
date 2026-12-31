<script setup lang="ts">
/**
 * The way to the first plan. Each step only edits, like the settings pages. Nothing is written
 * before the one save button of the page, so that every answer can still be changed at the end.
 */
import { computed, nextTick, shallowRef, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  AlertCircleIcon,
  ArrowLeftIcon,
  ArrowRightIcon,
  RefreshCwIcon,
  Tick02Icon,
  UnfoldMoreIcon,
} from "@hugeicons/core-free-icons";
import type { Config, HomeAssistantHome } from "@/api";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useSettings } from "./context";
import { useDescribe } from "./describe";
import { pathText, touches, type Change } from "./draft";
import { usePathLabel } from "./labels";
import LocationFinder from "./LocationFinder.vue";
import type { ReadinessState } from "./readiness";
import SettingRow from "./SettingRow.vue";
import type { Path } from "./schema";
import { routeTo } from "./sections";
import SettingsBlock from "./SettingsBlock.vue";
import { ownerOf } from "./measurements";
import SetupFound from "./SetupFound.vue";
import SetupTodo from "./SetupTodo.vue";
import {
  holdsFor,
  isConfirmed,
  openSteps,
  plansAutomatically,
  setupGaps,
  steps,
  type SetupStep,
} from "./setup";

const props = withDefaults(
  defineProps<{
    /** The settings in effect. */
    config: Config;
    /** All edits that are not saved yet. */
    pending?: readonly Change[];
    /** What the server still needs. Its answer counts, the rules of this page only without one. */
    readiness?: ReadinessState;
    /** The file is known to hold the settings in effect now. */
    saved?: boolean;
    /** What Home Assistant knows about the home. */
    home?: HomeAssistantHome | null;
    homeState?: "loading" | "failed" | "absent" | "ready";
    /** The step to begin with, else the first one with something missing. */
    start?: SetupStep;
  }>(),
  { readiness: "absent", pending: () => [], home: null, homeState: "absent" },
);
const emit = defineEmits<{ recheck: []; askHome: [] }>();
const { t } = useI18n();
const { draft, disabled, update } = useSettings();
const describe = useDescribe();
const pathLabel = usePathLabel(() => draft.value);

const edited = computed(() => props.pending.length > 0);
const answer = computed(() =>
  typeof props.readiness === "object" && !edited.value ? props.readiness : null,
);
const gaps = computed(() => (answer.value ? [] : setupGaps(draft.value)));
const missing = computed(() => new Set(openSteps(draft.value, props.readiness, props.pending)));
const position = (id: SetupStep | undefined) => steps.findIndex((step) => step.id === id);
// A home without any answer begins with the suggestions, else with what is missing.
const first = [...missing.value];
const index = shallowRef(
  Math.max(0, position(props.start ?? (first.length >= 3 ? "found" : (first[0] ?? "finish")))),
);
const current = computed(() => steps[index.value]!);
/** The server's answer for this step, also while something else is edited. */
const answerHere = computed(() =>
  typeof props.readiness === "object" && holdsFor(current.value.areas, props.pending)
    ? props.readiness
    : null,
);
const last = computed(() => index.value === steps.length - 1);
const heading = useTemplateRef("heading");
const bar = useTemplateRef("bar");
/** The steps that were left on this visit. */
const seen = shallowRef(new Set<SetupStep>());
/**
 * A complete step has a tick. What is missing counts only once the step was left: on a new home,
 * open steps are normal.
 */
const markOf = (step: (typeof steps)[number]) => {
  const left = seen.value.has(step.id);
  if (step.id === current.value.id) return null;
  if (missing.value.has(step.id)) return left ? "missing" : null;
  const known = isConfirmed(step, draft.value, props.readiness, props.pending);
  return known && (step.pages || left) ? "done" : null;
};
async function show(next: number) {
  seen.value = new Set([...seen.value, current.value.id]);
  index.value = next;
  await nextTick();
  bar.value?.children[next]?.scrollIntoView({ block: "nearest", inline: "center" });
  heading.value?.focus();
}

/** Devices have pages of their own. */
const pages = ["car", "appliances", "heating"] as const;
const horizon = [
  ["prediction", "hours"],
  ["optimization", "horizon_hours"],
];
/** The two times that have to fit, only while they do not or have an edit. */
const showsHorizon = computed(
  () =>
    setupGaps(draft.value).some(({ reason }) => reason === "horizon") ||
    props.pending.some((change) => horizon.some((path) => touches(change, path))),
);

const all = shallowRef(false);
const limit = 12;
/** The keys of the meters change with their sensors, in one answer. */
const isOwn = ({ path }: Change) => {
  const owner = ownerOf(path);
  return !owner || !props.pending.some((change) => touches(change, owner));
};
const answers = computed(() =>
  props.pending.filter(isOwn).map((change) => ({
    key: pathText(change.path),
    label: pathLabel(change.path),
    value:
      change.value === undefined
        ? t("settings.setup.removed")
        : describe(change.path, change.value),
    to: routeTo(draft.value, change.path),
  })),
);
const shown = computed(() => (all.value ? answers.value : answers.value.slice(0, limit)));

const open = computed(() =>
  Object.entries(answer.value?.areas ?? {}).flatMap(([area, texts]) =>
    texts.length > 0 ? [area] : [],
  ),
);
/** What the last step does not complete, with links to the settings that do. */
const elsewhere = computed(() => open.value.filter((area) => !steps.at(-1)!.areas.includes(area)));
const outcome = computed(() => {
  if (missing.value.size + open.value.length > 0) return "stillMissing";
  if (!answer.value && props.readiness !== "absent") return "doneUnknown";
  return plansAutomatically(props.config) ? "doneText" : "doneManual";
});
</script>

<template>
  <div class="wizard">
    <ol ref="bar" class="steps" :aria-label="t('settings.setup.progress')">
      <li
        v-for="(step, number) in steps"
        :key="step.id"
        :aria-current="number === index ? 'step' : undefined"
        :data-mark="markOf(step)"
      >
        <Button variant="text" :disabled="disabled" @click="show(number)">
          <span class="number">
            <HugeiconsIcon
              v-if="markOf(step)"
              :icon="markOf(step) === 'missing' ? AlertCircleIcon : Tick02Icon"
              :stroke-width="2"
              aria-hidden="true"
            />
            <span :class="{ 'sr-only': markOf(step) }">{{ number + 1 }}</span>
          </span>
          <span>{{ t(`settings.setup.short.${step.id}`) }}</span>
          <span v-if="markOf(step) === 'missing'" class="sr-only">{{
            t("settings.setup.missing")
          }}</span>
        </Button>
      </li>
    </ol>

    <SetupFound
      v-if="current.id === 'found'"
      :home="home"
      :state="homeState"
      @next="show(index + 1)"
      @retry="emit('askHome')"
    />

    <template v-else>
      <div class="intro">
        <h2 ref="heading" tabindex="-1">{{ t(`settings.setup.step.${current.id}`) }}</h2>
        <p class="muted">{{ t(`settings.setup.hint.${current.id}`) }}</p>
        <SetupTodo v-if="answerHere" :readiness="answerHere" :areas="current.areas" />
        <Message
          v-else-if="gaps.some((gap) => gap.step === current.id)"
          class="mt-1"
          tone="warning"
        >
          <p class="font-semibold">{{ t("settings.setup.gaps") }}</p>
          <ul>
            <template v-for="gap in gaps" :key="gap.reason"
              ><li v-if="gap.step === current.id">
                {{ t(`settings.setup.gap.${gap.reason}`) }}
              </li></template
            >
          </ul>
        </Message>
      </div>

      <LocationFinder
        v-if="current.id === 'location'"
        :home-assistant="readiness !== 'loading' && readiness !== 'absent'"
        :disabled="disabled"
        @update="update"
      />
      <SettingsBlock v-for="block in current.blocks" :key="block.path.join('/')" :block="block" />
      <p v-if="current.id === 'devices'" class="pages">
        {{ t("settings.setup.more") }}
        <RouterLink
          v-for="page in pages"
          :key="page"
          :to="{ name: 'settings', params: { section: page } }"
          class="link"
          >{{ t(`settings.section.${page}`) }}</RouterLink
        >
      </p>

      <template v-if="last">
        <SettingRow :path="['ems', 'mode']" opened />
        <div v-if="showsHorizon">
          <SettingRow v-for="path in horizon" :key="path[0]" :path="path" />
        </div>
        <Message>{{ t("settings.setup.plansOnly") }}</Message>

        <section v-if="edited" class="grid gap-2">
          <h3>{{ t("settings.setup.changes") }}</h3>
          <dl class="answers">
            <div v-for="item in shown" :key="item.key">
              <dt>
                <RouterLink
                  :to="item.to"
                  class="underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
                  >{{ item.label }}</RouterLink
                >
              </dt>
              <dd>{{ item.value }}</dd>
            </div>
          </dl>
          <Button
            v-if="answers.length > shown.length"
            variant="text"
            class="justify-self-start"
            @click="all = true"
            ><HugeiconsIcon :icon="UnfoldMoreIcon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.setup.moreChanges", { n: answers.length - shown.length })
            }}</Button
          >
          <p class="muted">{{ t("settings.setup.saveBelow") }}</p>
        </section>
        <div v-else class="done" role="status" :data-open="outcome === 'stillMissing' || undefined">
          <HugeiconsIcon
            :icon="outcome === 'stillMissing' ? AlertCircleIcon : Tick02Icon"
            :stroke-width="2"
            aria-hidden="true"
          />
          <div class="grid gap-1.5">
            <h3 v-if="saved">{{ t("settings.setup.nothingOpen") }}</h3>
            <p class="muted">{{ t(`settings.setup.${outcome}`) }}</p>
            <RouterLink v-if="outcome !== 'stillMissing'" :to="{ name: 'overview' }" class="link">{{
              t("settings.setup.toOverview")
            }}</RouterLink>
          </div>
        </div>
        <div v-if="readiness === 'failed'" class="line flex-wrap gap-3">
          <p class="muted min-w-0 flex-1 basis-64" role="status">
            {{ t("settings.setup.unknown") }}
          </p>
          <Button variant="secondary" :disabled="disabled" @click="emit('recheck')"
            ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
              t("ui.retry")
            }}</Button
          >
        </div>
        <section v-if="answer && elsewhere.length" class="grid gap-3">
          <h3>{{ t("settings.setup.elsewhere") }}</h3>
          <SetupTodo :readiness="answer" :areas="elsewhere" linked />
        </section>
      </template>

      <div class="actions">
        <Button variant="text" :disabled="disabled" @click="show(index - 1)"
          ><HugeiconsIcon :icon="ArrowLeftIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.setup.back")
          }}</Button
        >
        <Button v-if="!last" :disabled="disabled" @click="show(index + 1)"
          >{{ t("settings.setup.next")
          }}<HugeiconsIcon :icon="ArrowRightIcon" :stroke-width="2" aria-hidden="true"
        /></Button>
      </div>
    </template>
  </div>
</template>

<style scoped>
.wizard {
  display: grid;
  gap: 24px;
  min-width: 0;
}
.steps {
  /* Holds the hidden text of the steps, which would otherwise widen the page. */
  position: relative;
  display: flex;
  justify-content: space-between;
  gap: 2px;
  list-style: none;
  padding: 0;
  margin: 0;
  overflow-x: auto;
  scrollbar-width: none;
}
@media (width >= 600px) {
  .steps {
    flex-wrap: wrap;
    justify-content: flex-start;
  }
}
.steps li {
  border-radius: 8px;
  color: var(--on-surface-variant);
}
.steps [aria-current] {
  background: var(--surface-container);
  color: var(--primary);
}
.number {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: var(--surface-container);
  font-size: 0.75rem;
}
.steps [aria-current] .number {
  background: var(--primary);
  color: var(--on-primary);
}
.steps [data-mark="done"] .number {
  color: var(--success);
  background: color-mix(in oklab, var(--success) 14%, var(--surface));
}
.steps [data-mark="missing"] .number {
  color: var(--sun-line);
  background: color-mix(in oklab, var(--sun) 16%, var(--surface));
}
.number svg {
  width: 15px;
}
.intro {
  display: grid;
  gap: 6px;
}
.actions {
  display: flex;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
}
.done {
  display: grid;
  grid-template-columns: auto 1fr;
  gap: 12px 16px;
  align-items: start;
}
h3 {
  font-size: 1rem;
  font-weight: 600;
}
.pages {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 16px;
}
.answers {
  display: grid;
  margin: 0;
}
.answers > div {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 4px 16px;
  padding: 10px 0;
  border-top: 1px solid var(--outline-variant);
  overflow-wrap: anywhere;
}
.answers dd {
  margin: 0;
  font-weight: 600;
}
.done > svg {
  width: 32px;
  height: 32px;
  padding: 6px;
  border-radius: 50%;
  color: var(--success);
  background: color-mix(in oklab, var(--success) 14%, var(--surface));
}
.done[data-open] > svg {
  color: var(--sun-line);
  background: color-mix(in oklab, var(--sun) 16%, var(--surface));
}
.link {
  display: inline-flex;
  align-items: center;
  color: var(--primary);
  font-weight: 600;
}
</style>
