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
import type { Path } from "./schema";
import type { Block } from "./sections";
import { plansAutomatically, setupGaps, type SetupStep } from "./setup";

const props = defineProps<{
  config: Config;
  draft: unknown;
  base: unknown;
  errors: Readonly<Record<string, string>>;
  disabled?: boolean;
  /** Writes the open changes below the paths; false when one was refused. */
  apply: (paths: readonly Path[]) => Promise<boolean>;
  /** Writes everything and saves the file; false when that failed. */
  finish: () => Promise<boolean>;
}>();
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t } = useI18n();

const steps: readonly { id: SetupStep; blocks: readonly Block[]; paths: readonly Path[] }[] = [
  {
    id: "location",
    blocks: [
      { kind: "fields", path: ["general"], fields: ["latitude", "longitude", "timezone_override"] },
    ],
    paths: [["general"]],
  },
  {
    id: "solar",
    blocks: [{ kind: "provider", section: "pvforecast" }, { kind: "planes" }],
    paths: [["pvforecast"], ["measurement"]],
  },
  {
    id: "load",
    blocks: [{ kind: "provider", section: "load" }],
    paths: [["load"], ["measurement"]],
  },
  {
    id: "prices",
    blocks: [
      { kind: "provider", section: "elecprice" },
      { kind: "provider", section: "feedintariff" },
    ],
    paths: [["elecprice"], ["feedintariff"]],
  },
  {
    id: "planning",
    blocks: [{ kind: "fields", path: ["ems"], fields: ["mode", "interval"] }],
    paths: [["ems"]],
  },
];

const gaps = computed(() => setupGaps(props.config));
const missing = (step: SetupStep) => gaps.value.some((gap) => gap.step === step);
const firstGap = steps.findIndex((step) => missing(step.id));
const index = shallowRef(firstGap < 0 ? 0 : firstGap);
const current = computed(() => steps[index.value]!);
const last = computed(() => index.value === steps.length - 1);
const done = shallowRef(false);

async function next() {
  if (!(await props.apply(current.value.paths))) return;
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
        <button type="button" :disabled="disabled" @click="index = position">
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
          <span v-if="missing(step.id)" class="visually-hidden">{{
            t("settings.setup.missing")
          }}</span>
        </button>
      </li>
    </ol>

    <div v-if="done" class="done" role="status">
      <HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />
      <div>
        <h2>{{ t("settings.setup.doneTitle") }}</h2>
        <p>
          {{ gaps.length > 0 ? t("settings.setup.stillMissing") : t("settings.setup.doneText") }}
        </p>
      </div>
      <RouterLink :to="{ name: 'overview' }" class="link">{{
        t("settings.setup.toOverview")
      }}</RouterLink>
    </div>

    <template v-else>
      <div class="intro">
        <h2>{{ t(`settings.setup.${current.id}`) }}</h2>
        <p>{{ t(`settings.setup.${current.id}Hint`) }}</p>
        <ul v-if="gaps.some((gap) => gap.step === current.id)" class="gaps">
          <li
            v-for="gap in gaps.filter((item) => item.step === current.id)"
            :key="gap.section + gap.reason"
          >
            {{
              t(`settings.setup.gap.${gap.reason}`, { section: t(`settings.group.${gap.section}`) })
            }}
          </li>
        </ul>
        <p v-if="current.id === 'planning' && !plansAutomatically(config)" class="note">
          {{ t("settings.setup.manual") }}
        </p>
      </div>
      <SettingsBlock
        v-for="block in current.blocks"
        :key="JSON.stringify(block)"
        :block="block"
        :draft="draft"
        :base="base"
        :errors="errors"
        :disabled="disabled"
        @update="(path, value) => emit('update', path, value)"
      />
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
  display: flex;
  gap: 6px;
  list-style: none;
  padding: 0;
  margin: 0;
  overflow-x: auto;
  scrollbar-width: none;
}
.steps button {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px 8px 8px;
  border-radius: 999px;
  font-size: 13px;
  font-weight: 600;
  color: var(--quiet);
  white-space: nowrap;
}
.steps [aria-current] button {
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
.intro p,
.note {
  color: var(--quiet);
  font-size: 14px;
}
.gaps {
  margin: 4px 0 0;
  padding-left: 18px;
  font-size: 14px;
  color: var(--foreground);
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
.done p {
  color: var(--quiet);
}
.link {
  grid-column: 2;
  color: var(--primary);
  font-weight: 620;
}
.visually-hidden {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
</style>
