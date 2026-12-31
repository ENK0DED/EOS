<script setup lang="ts">
/** A stored number in the unit of daily life, for controls that edit several values at once. */
import { shallowRef } from "vue";
import { shortened, toShown, toStored, type Unit } from "../units";
import NumberBox from "./NumberBox.vue";

const props = defineProps<{
  value: unknown;
  unit: Unit;
  label: string;
  placeholder?: string;
  whole?: boolean;
  /** Show a computed number with few decimals. The stored one stays exact. */
  short?: boolean;
  invalid?: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ change: [value: number | null] }>();
/** What somebody entered here. It stays in full, so that each further key counts. */
const entered = shallowRef<number>();
const shown = () => {
  if (typeof props.value !== "number") return null;
  const amount = toShown(props.value, props.unit);
  return props.short && props.value !== entered.value ? shortened(amount) : amount;
};
function change(next: number | null) {
  // The way through the shown unit must not turn an untouched value into an edit.
  if (next === shown()) return;
  const stored = next === null ? null : toStored(next, props.unit);
  entered.value = stored ?? undefined;
  emit("change", stored);
}
</script>
<template>
  <NumberBox
    :value="shown()"
    :unit="unit.unit"
    :label="label"
    :placeholder="placeholder"
    :whole="whole"
    :invalid="invalid"
    :disabled="disabled"
    @change="change"
  />
</template>
