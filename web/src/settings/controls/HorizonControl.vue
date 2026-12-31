<script setup lang="ts">
/** How high the surroundings rise in every direction, from north clockwise. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon, PencilEdit02Icon } from "@hugeicons/core-free-icons";
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Button } from "@/components/ui/button";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { useSetting } from "../context";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import LineChart from "./LineChart.vue";
import { resample } from "./levels";
import { useWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { direction, number, unitAt } = useWords();
const { value, disabled, set } = useSetting(() => props.path);
const heights = computed(() => (Array.isArray(value.value) ? (value.value as unknown[]) : []));
const count = computed(() => heights.value.length);
const unit = unitAt([...props.path, "0"]);
const degrees = (index: number) => (index / count.value) * 360;
const numbers = computed(() => heights.value.map((height) => Number(height ?? 0)));
const wrong = (height: unknown) => typeof height !== "number" || height < 0 || height > 90;
const counts = computed(() =>
  [...new Set([4, 8, 12, 16, 36, count.value])]
    .filter(Boolean)
    .toSorted((a, b) => a - b)
    .map((n) => ({ value: String(n), label: t("settings.control.horizon.countOf", { n }) })),
);
const change = (index: number, next: number | null) =>
  set(heights.value.map((height, at) => (at === index ? next : height)));
const top = computed(() => Math.max(20, ...numbers.value));
const name = (index: number) => `${direction(degrees(index))}, ${number(degrees(index), 0)}°`;
</script>
<template>
  <p class="hint">{{ t("settings.control.horizon.how") }}</p>
  <Button
    v-if="count === 0"
    variant="secondary"
    class="justify-self-start"
    :disabled="disabled"
    @click="set(resample([], 8))"
    ><HugeiconsIcon :icon="PencilEdit02Icon" :stroke-width="2" aria-hidden="true" />{{
      t("settings.control.horizon.enter")
    }}</Button
  >
  <template v-else>
    <LineChart
      :label="t('settings.control.horizon.chart')"
      :lines="[
        {
          points: [...numbers, numbers[0]!].map((y, index) => ({ x: degrees(index), y })),
        },
      ]"
      :ticks="[0, 90, 180, 270, 360].map((x) => ({ x, label: direction(x) }))"
      low="0°"
      :high="`${number(top)}°`"
      :range="[0, top]"
      filled
    />
    <ul class="directions">
      <li v-for="(height, index) in heights" :key="index">
        <span>{{ name(index) }}</span>
        <AmountInput
          :value="height"
          :unit="unit"
          :label="name(index)"
          :invalid="wrong(height)"
          :disabled="disabled"
          @change="(next) => change(index, next)"
        />
      </li>
    </ul>
    <p v-if="heights.some(wrong)" class="problem" role="alert">
      {{ t("settings.control.horizon.range") }}
    </p>
    <div class="more">
      <div class="count">
        <Select
          :value="String(count)"
          :disabled="disabled"
          @value-change="(next: unknown) => set(resample(numbers, Number(next)))"
          ><SelectOptions :options="counts" :label="t('settings.control.horizon.count')"
        /></Select>
      </div>
      <Button variant="text" size="sm" :disabled="disabled" @click="set(null)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.control.horizon.clear")
        }}</Button
      >
    </div>
    <p class="hint">{{ t("settings.control.horizon.countHint") }}</p>
  </template>
</template>
<style scoped>
.directions {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 210px), 1fr));
  gap: 10px 16px;
  font-size: 0.875rem;
}
.directions li {
  display: grid;
  gap: 4px;
}
.more {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
}
.count {
  width: 180px;
}
</style>
