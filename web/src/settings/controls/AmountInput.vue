<script setup lang="ts">
/** A stored number in the unit of daily life, for controls that edit several values at once. */
import { toShown, toStored, type Unit } from "../units";
import NumberBox from "./NumberBox.vue";

const props = defineProps<{
  value: unknown;
  unit: Unit;
  label: string;
  placeholder?: string;
  whole?: boolean;
  invalid?: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ change: [value: number | null] }>();
const shown = () => (typeof props.value === "number" ? toShown(props.value, props.unit) : null);
function change(next: number | null) {
  // The way through the shown unit must not turn an untouched value into an edit.
  if (next !== shown()) emit("change", next === null ? null : toStored(next, props.unit));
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
