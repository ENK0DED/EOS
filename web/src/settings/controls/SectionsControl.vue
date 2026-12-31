<script setup lang="ts">
/** The power of a run in sections of equal length. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
import IconButton from "@/components/IconButton.vue";
import { Button } from "@/components/ui/button";
import { defaultOf } from "../catalog";
import { useSetting, useSettings } from "../context";
import { getAt } from "../draft";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import LineChart from "./LineChart.vue";
import { useWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { draft, base: saved, update } = useSettings();
const { amount, length, unitAt } = useWords();
const { node, value, base, disabled, set } = useSetting(() => props.path);
const powers = computed(() => (Array.isArray(value.value) ? (value.value as unknown[]) : []));
/** The unit comes from the stored list, so that it stays while somebody types. */
const unit = unitAt(
  [...props.path, "0"],
  Array.isArray(base.value) ? Math.max(0, ...base.value.map(Number)) : undefined,
);
/** Sections without a length of their own are as long as the steps of the plan. */
const seconds = computed(() => {
  const own = getAt(draft.value, [...props.path.slice(0, -1), "load_profile_interval_seconds"]);
  const step = getAt(draft.value, ["optimization", "interval_sec"]);
  return typeof own === "number" && own > 0 ? own : typeof step === "number" ? step : 3600;
});
const clock = (index: number) => {
  const minutes = Math.round((index * seconds.value) / 60);
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}`;
};
const numbers = computed(() => powers.value.map((power) => Number(power ?? 0)));
const wrong = (power: unknown) => typeof power !== "number" || power < 0;
const energy = computed(
  () => (numbers.value.reduce((sum, power) => sum + power, 0) * seconds.value) / 3600,
);
const top = computed(() => Math.max(1, ...numbers.value));
const name = (index: number) =>
  t("settings.control.windows.span", { from: clock(index), until: clock(index + 1) });
/**
 * The server takes either the sections or the electricity and the length of a run. All three are
 * one change of the appliance.
 */
function write(next: unknown[] | null) {
  const appliance = props.path.slice(0, -1);
  if (props.path[1] === "home_appliances" && !next !== (powers.value.length === 0))
    for (const key of ["consumption_wh", "duration_h"]) {
      const before = getAt(saved.value, [...appliance, key]);
      const usual = key === "duration_h" ? defaultOf([...appliance, key]) : null;
      update([...appliance, key], next ? null : (before ?? usual));
    }
  set(next);
}
const change = (index: number, next: number | null) =>
  write(powers.value.map((power, at) => (at === index ? next : power)));
function remove(index: number) {
  const next = powers.value.filter((_, at) => at !== index);
  write(next.length === 0 && node.value.nullable ? null : next);
}
const energyUnit = computed(() =>
  energy.value < 1000
    ? { factor: 1, unit: "Wh", digits: 0 }
    : { factor: 1e-3, unit: "kWh", digits: 2 },
);
</script>
<template>
  <p v-if="powers.length === 0" class="muted">{{ t("settings.control.sections.none") }}</p>
  <template v-else>
    <LineChart
      v-if="powers.length > 1"
      :label="t('settings.control.sections.chart')"
      :lines="[
        {
          points: [...numbers, numbers.at(-1)!].map((y, x) => ({ x, y })),
        },
      ]"
      :ticks="[
        { x: 0, label: clock(0) },
        { x: powers.length, label: clock(powers.length) },
      ]"
      :low="amount(0, unit)"
      :high="amount(top, unit)"
      :range="[0, top]"
      filled
      steps
    />
    <p>
      <b>{{
        t("settings.control.sections.total", {
          length: length(powers.length * seconds),
          energy: amount(energy, energyUnit),
        })
      }}</b>
    </p>
    <ul class="sections">
      <li v-for="(power, index) in powers" :key="index">
        <span class="time">{{ name(index) }}</span>
        <AmountInput
          :value="power"
          :unit="unit"
          :label="`${t('settings.control.sections.section', { n: index + 1 })}, ${name(index)}`"
          :invalid="wrong(power)"
          :disabled="disabled"
          @change="(next) => change(index, next)"
        />
        <IconButton
          variant="ghost"
          size="icon"
          :disabled="disabled"
          :label="
            t('settings.control.remove', {
              name: t('settings.control.sections.section', { n: index + 1 }),
            })
          "
          @click="remove(index)"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
      </li>
    </ul>
  </template>
  <Button
    variant="secondary"
    size="sm"
    class="justify-self-start"
    :disabled="disabled"
    @click="write([...powers, null])"
    ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
      t("settings.control.sections.add")
    }}</Button
  >
</template>
<style scoped>
.sections {
  display: grid;
  gap: 8px;
}
.sections li {
  display: grid;
  grid-template-columns: minmax(84px, auto) minmax(0, 200px) auto;
  align-items: center;
  justify-content: start;
  gap: 10px;
}
.time {
  color: var(--on-surface-variant);
  font-size: 0.875rem;
}
/* The time takes a line of its own, so that the number has room. */
@media (width < 600px) {
  .sections li {
    grid-template-columns: minmax(0, 200px) auto;
  }
  .time {
    grid-column: 1 / -1;
  }
}
</style>
