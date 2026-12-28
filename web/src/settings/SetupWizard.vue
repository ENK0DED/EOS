<script setup lang="ts">
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ArrowLeftIcon,
  ArrowRightIcon,
  Tick02Icon,
  AlertCircleIcon,
} from "@hugeicons/core-free-icons";
import type { Config } from "@/api";
import { Button } from "@/components/ui/button";
import SettingsBlock from "./SettingsBlock.vue";
import SettingsField from "./SettingsField.vue";
import LocationFinder from "./LocationFinder.vue";
import SetupTodo from "./SetupTodo.vue";
import { getAt } from "./draft";
import { nodeAt, type Path } from "./schema";
import { blockPaths } from "./sections";
import type { ReadinessState } from "./readiness";
import {
  openSteps,
  plansAutomatically,
  setupBlocks,
  setupGaps,
  setupPaths,
  steps,
  type SetupGap,
} from "./setup";

const props = withDefaults(
  defineProps<{
    config: Config;
    draft: unknown;
    base: unknown;
    errors: Readonly<Record<string, string>>;
    disabled?: boolean;
    /** What the server still needs. Its answer counts, the rules of this page only without one. */
    readiness?: ReadinessState;
    /** Writes the open changes below the paths; false when one was refused. */
    apply: (paths: readonly Path[]) => Promise<boolean>;
    /** Writes everything and saves the file; false when that failed or left edits open. */
    finish: () => Promise<boolean>;
  }>(),
  { readiness: "absent" },
);
const emit = defineEmits<{ update: [path: Path, value: unknown]; recheck: [] }>();
const { t } = useI18n();

const answer = computed(() => (typeof props.readiness === "object" ? props.readiness : null));
const gaps = computed(() => (answer.value ? [] : setupGaps(props.config)));
const missing = computed(() => new Set(openSteps(props.config, props.readiness)));
const firstGap = steps.findIndex((step) => missing.value.has(step.id));
const index = shallowRef(firstGap < 0 ? 0 : firstGap);
const current = computed(() => steps[index.value]!);
const blocks = computed(() => setupBlocks(current.value, props.draft, props.config));
const paths = computed(() => setupPaths(blocks.value, props.draft));
const last = computed(() => index.value === steps.length - 1);
const open = computed(() =>
  Object.entries(answer.value?.areas ?? {}).flatMap(([area, texts]) =>
    texts.length > 0 ? [area] : [],
  ),
);
/** What the last step does not complete, with links to the settings that do. */
const elsewhere = computed(() => open.value.filter((area) => area !== current.value.area));
/** What the result says. It names a failed check, whatever the rules of this page find. */
const outcome = computed(() => {
  const unknown = !answer.value && props.readiness !== "absent";
  const missing = gaps.value.length + open.value.length > 0;
  if (missing) return unknown ? "unknownMissing" : "stillMissing";
  if (unknown) return "doneUnknown";
  return plansAutomatically(props.config) ? "doneText" : "doneManual";
});
const done = shallowRef(false);
const gapText = ({ reason, section }: SetupGap) =>
  reason === "horizon"
    ? t("settings.readiness.horizon", {
        hours: props.config.prediction?.hours ?? 0,
        horizon: props.config.optimization?.horizon_hours ?? 0,
      })
    : t(`settings.setup.gap.${reason}`, { section: t(`settings.group.${section}`) });

function show(position: number) {
  index.value = position;
  done.value = false;
}

async function next() {
  if (!(await props.apply(paths.value))) return;
  if (!last.value) index.value += 1;
}
async function complete() {
  done.value = await props.finish();
}
</script>

<template>
  <div class="wizard">
    <ol class="steps" :aria-label="t('settings.setup.progress')">
      <li
        v-for="(step, position) in steps"
        :key="step.id"
        :aria-current="position === index ? 'step' : undefined"
        :data-missing="missing.has(step.id) || undefined"
      >
        <Button variant="ghost" size="pill" :disabled="disabled" @click="show(position)">
          <span class="number">
            <HugeiconsIcon
              :icon="AlertCircleIcon"
              :stroke-width="2"
              aria-hidden="true"
              v-if="missing.has(step.id)"
            />
            <template v-else>{{ position + 1 }}</template>
          </span>
          <span>{{ t(`settings.setup.${step.id}`) }}</span>
          <span v-if="missing.has(step.id)" class="sr-only">{{ t("settings.setup.missing") }}</span>
        </Button>
      </li>
    </ol>

    <div v-if="done" class="done" role="status">
      <HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />
      <div>
        <h2>{{ t("settings.setup.doneTitle") }}</h2>
        <p class="muted">{{ t(`settings.setup.${outcome}`) }}</p>
      </div>
      <Button
        v-if="readiness === 'failed'"
        variant="outline"
        class="col-start-2 justify-self-start"
        :disabled="disabled"
        @click="emit('recheck')"
        >{{ t("ui.retry") }}</Button
      >
      <RouterLink :to="{ name: 'overview' }" class="link">{{
        t("settings.setup.toOverview")
      }}</RouterLink>
      <SetupTodo v-if="answer && open.length" :readiness="answer" :areas="open" linked />
    </div>

    <template v-else>
      <div class="intro">
        <h2>{{ t(`settings.setup.${current.id}`) }}</h2>
        <p class="muted">{{ t(`settings.setup.${current.id}Hint`) }}</p>
        <div v-if="readiness === 'failed'" class="line flex-wrap gap-3">
          <p class="muted min-w-0 flex-1 basis-64" role="status">
            {{ t("settings.setup.unknown") }}
          </p>
          <Button variant="outline" :disabled="disabled" @click="emit('recheck')">{{
            t("ui.retry")
          }}</Button>
        </div>
        <SetupTodo v-if="answer" :readiness="answer" :areas="[current.area]" />
        <ul v-else-if="gaps.some((gap) => gap.step === current.id)" class="callout mt-1">
          <li
            v-for="gap in gaps.filter((item) => item.step === current.id)"
            :key="gap.section + gap.reason"
          >
            {{ gapText(gap) }}
          </li>
        </ul>
        <p v-if="!answer && current.id === 'planning' && !plansAutomatically(config)" class="muted">
          {{ t("settings.setup.manual") }}
        </p>
      </div>
      <LocationFinder
        v-if="current.id === 'location'"
        :home-assistant="readiness !== 'loading' && readiness !== 'absent'"
        :disabled="disabled"
        @update="(path, value) => emit('update', path, value)"
      />
      <template v-for="block in blocks" :key="JSON.stringify(block)">
        <div v-if="block.kind === 'fields'" class="grid gap-4.5">
          <SettingsField
            v-for="path in blockPaths([block], draft)"
            :key="path.join('/')"
            :path="path"
            :node="nodeAt(path)!"
            :value="getAt(draft, path)"
            :base="getAt(base, path)"
            :errors="errors"
            :disabled="disabled"
            @update="(path, value) => emit('update', path, value)"
          />
        </div>
        <SettingsBlock
          v-else
          :block="block"
          :draft="draft"
          :base="base"
          :errors="errors"
          :disabled="disabled"
          @update="(path, value) => emit('update', path, value)"
        />
      </template>
      <section v-if="last && answer && elsewhere.length" class="grid gap-3">
        <h3 class="text-base font-semibold">{{ t("settings.setup.elsewhere") }}</h3>
        <SetupTodo :readiness="answer" :areas="elsewhere" linked />
      </section>
      <p v-if="last" class="muted">{{ t("settings.setup.finishHint") }}</p>
      <div class="actions">
        <Button v-if="index > 0" variant="ghost" size="lg" :disabled="disabled" @click="index -= 1"
          ><HugeiconsIcon :icon="ArrowLeftIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.setup.back")
          }}</Button
        >
        <Button v-if="!last" size="lg" :disabled="disabled" @click="next"
          >{{ t("settings.setup.next")
          }}<HugeiconsIcon :icon="ArrowRightIcon" :stroke-width="2" aria-hidden="true"
        /></Button>
        <Button v-else size="lg" :disabled="disabled" @click="complete"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.setup.finish")
          }}</Button
        >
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
  gap: 6px;
  list-style: none;
  padding: 0;
  margin: 0;
  overflow-x: auto;
  scrollbar-width: none;
}
.steps li {
  border-radius: 24px;
  color: var(--quiet);
}
.steps [aria-current] {
  background: var(--muted);
  color: var(--primary);
}
.number {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: var(--muted);
  font-size: 12px;
}
.steps [aria-current] .number {
  background: var(--primary);
  color: var(--primary-foreground);
}
.steps [data-missing] .number {
  color: var(--sun);
  background: color-mix(in srgb, var(--sun) 16%, var(--card));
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
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 8px;
}
.done {
  display: grid;
  grid-template-columns: auto 1fr;
  gap: 12px 16px;
  align-items: start;
}
.done > svg {
  width: 32px;
  height: 32px;
  padding: 6px;
  border-radius: 50%;
  color: var(--good);
  background: color-mix(in srgb, var(--good) 14%, var(--card));
}
.link {
  grid-column: 2;
  color: var(--primary);
  font-weight: 620;
}
</style>
