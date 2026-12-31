<script setup lang="ts">
/** A duration with its unit to choose. The configuration keeps its own unit. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { useSetting } from "../context";
import type { Path } from "../schema";
import { durationParts, durationUnit, durationValue, type DurationUnit } from "../units";
import NumberBox from "./NumberBox.vue";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { node, entry, value, label, error, disabled, fallback, set, id } = useSetting(
  () => props.path,
);
const stored = computed<DurationUnit>(() => durationUnit(entry.value) ?? "s");
const partsOf = (next: unknown) =>
  typeof next === "number" ? durationParts(next, stored.value) : null;

const unit = shallowRef<DurationUnit>(
  (partsOf(value.value) ?? partsOf(fallback.value))?.unit ?? stored.value,
);
// A value from elsewhere picks its unit. While somebody types, the unit stays.
let own: unknown;
watch(value, (next) => {
  if (next !== own) unit.value = partsOf(next)?.unit ?? unit.value;
});
const amount = computed(() =>
  typeof value.value === "number" ? durationValue(value.value, stored.value, unit.value) : null,
);
/** Units finer than the stored one could not be kept. */
const units = computed(() => {
  const all = ["s", "min", "h", "days"] as const;
  return all.slice(all.indexOf(stored.value)).map((value) => ({
    value,
    label: t(`settings.page.durationUnit.${value}`),
  }));
});
function change(next: number | null, by: DurationUnit = unit.value) {
  const seconds = next === null ? null : durationValue(next, by, stored.value);
  own = seconds !== null && node.value.type === "integer" ? Math.round(seconds) : seconds;
  set(own);
}
function changeUnit(next: unknown) {
  unit.value = next as DurationUnit;
}
const hint = computed(() => {
  const parts = partsOf(fallback.value);
  return parts
    ? String(durationValue(fallback.value as number, stored.value, unit.value))
    : t("settings.unset");
});
</script>
<template>
  <div class="duration">
    <NumberBox
      :value="amount"
      :label="`${label} (${t(`settings.page.durationUnit.${unit}`)})`"
      :placeholder="hint"
      :positive="(node.min ?? node.xmin ?? -1) >= 0"
      :invalid="Boolean(error)"
      :described="`help-${id} error-${id}`"
      :disabled="disabled"
      @change="(next) => change(next)"
    />
    <Select :value="unit" :disabled="disabled" @value-change="changeUnit">
      <SelectOptions :options="units" :label="t('settings.page.unitOf', { name: label })" />
    </Select>
  </div>
</template>
<style scoped>
.duration {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 8px;
  max-width: 320px;
}
</style>
