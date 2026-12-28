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
import type { Config, Readiness } from "@/api";
import { Button } from "@/components/ui/button";
import SettingsBlock from "./SettingsBlock.vue";
import SettingsField from "./SettingsField.vue";
import LocationFinder from "./LocationFinder.vue";
import SetupTodo from "./SetupTodo.vue";
import { getAt } from "./draft";
import { nodeAt, type Path } from "./schema";
import { blockPaths } from "./sections";
import { plansAutomatically, setupGaps, setupBlocks, steps, type SetupStep } from "./setup";

const props = defineProps<{
  config: Config;
  draft: unknown;
  base: unknown;
  errors: Readonly<Record<string, string>>;
  disabled?: boolean;
  /** What the server still needs, null when it cannot tell. */
  readiness?: Readiness | null;
  /** Writes the open changes below the paths; false when one was refused. */
  apply: (paths: readonly Path[]) => Promise<boolean>;
  /** Writes everything and saves the file; false when that failed. */
  finish: () => Promise<boolean>;
}>();
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t } = useI18n();

const gaps = computed(() => setupGaps(props.config));
const missing = (step: SetupStep) => {
  const area = steps.find(({ id }) => id === step)!.area;
  return props.readiness
    ? (props.readiness.areas[area]?.length ?? 0) > 0
    : gaps.value.some((gap) => gap.step === step);
};
const firstGap = steps.findIndex((step) => missing(step.id));
const index = shallowRef(firstGap < 0 ? 0 : firstGap);
const current = computed(() => steps[index.value]!);
const blocks = computed(() => setupBlocks(current.value, props.draft));
const paths = computed(() => blockPaths(blocks.value, props.draft));
const last = computed(() => index.value === steps.length - 1);
/** Areas that have settings pages but no step here. */
const elsewhere = computed(() => {
  const own = new Set(steps.map(({ area }) => area));
  return Object.keys(props.readiness?.areas ?? {}).filter(
    (area) => !own.has(area) && props.readiness!.areas[area]!.length > 0,
  );
});
const open = computed(() =>
  Object.entries(props.readiness?.areas ?? {}).flatMap(([area, texts]) =>
    texts.length > 0 ? [area] : [],
  ),
);
const done = shallowRef(false);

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
        :data-missing="missing(step.id) || undefined"
      >
        <Button variant="ghost" size="pill" :disabled="disabled" @click="index = position">
          <span class="number">
            <HugeiconsIcon
              :icon="AlertCircleIcon"
              :stroke-width="2"
              aria-hidden="true"
              v-if="missing(step.id)"
            />
            <template v-else>{{ position + 1 }}</template>
          </span>
          <span>{{ t(`settings.setup.${step.id}`) }}</span>
          <span v-if="missing(step.id)" class="sr-only">{{ t("settings.setup.missing") }}</span>
        </Button>
      </li>
    </ol>

    <div v-if="done" class="done" role="status">
      <HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />
      <div>
        <h2>{{ t("settings.setup.doneTitle") }}</h2>
        <p class="muted">
          {{
            gaps.length + open.length > 0
              ? t("settings.setup.stillMissing")
              : t("settings.setup.doneText")
          }}
        </p>
      </div>
      <RouterLink :to="{ name: 'overview' }" class="link">{{
        t("settings.setup.toOverview")
      }}</RouterLink>
      <SetupTodo v-if="readiness && open.length" :readiness="readiness" :areas="open" linked />
    </div>

    <template v-else>
      <div class="intro">
        <h2>{{ t(`settings.setup.${current.id}`) }}</h2>
        <p class="muted">{{ t(`settings.setup.${current.id}Hint`) }}</p>
        <SetupTodo v-if="readiness" :readiness="readiness" :areas="[current.area]" />
        <ul v-else-if="gaps.some((gap) => gap.step === current.id)" class="callout mt-1">
          <li
            v-for="gap in gaps.filter((item) => item.step === current.id)"
            :key="gap.section + gap.reason"
          >
            {{
              t(`settings.setup.gap.${gap.reason}`, { section: t(`settings.group.${gap.section}`) })
            }}
          </li>
        </ul>
        <p
          v-if="!readiness && current.id === 'planning' && !plansAutomatically(config)"
          class="muted"
        >
          {{ t("settings.setup.manual") }}
        </p>
      </div>
      <LocationFinder
        v-if="current.id === 'location'"
        :home-assistant="!!readiness"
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
      <section v-if="last && readiness && elsewhere.length" class="grid gap-3">
        <h3 class="text-base font-semibold">{{ t("settings.setup.elsewhere") }}</h3>
        <SetupTodo :readiness="readiness" :areas="elsewhere" linked />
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
