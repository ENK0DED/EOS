<script setup lang="ts">
/** A stored number in the unit of daily life, for controls that edit several values at once. */
import { useI18n } from "vue-i18n";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import { toShown, toStored, type Unit } from "../units";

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
const { locale } = useI18n();
const shown = () => (typeof props.value === "number" ? toShown(props.value, props.unit) : null);
function change(next: number | null) {
  // The way through the shown unit must not turn an untouched value into an edit.
  if (next !== shown()) emit("change", next === null ? null : toStored(next, props.unit));
}
</script>
<template>
  <NumberInput
    :value="shown()"
    :step="whole ? 1 : 1e-9"
    :format="{ maximumFractionDigits: whole ? 0 : 9, useGrouping: false }"
    :locale="locale"
    :disabled="disabled"
    @value-change="change"
  >
    <NumberInputGroup class="control amount">
      <NumberInputControl
        class="input"
        :aria-label="unit.unit ? `${label} (${unit.unit})` : label"
        :aria-invalid="invalid || undefined"
        :placeholder="placeholder"
      />
      <span v-if="unit.unit" class="unit" aria-hidden="true">{{ unit.unit }}</span>
    </NumberInputGroup>
  </NumberInput>
</template>
<style scoped>
.amount {
  max-width: 220px;
  gap: 6px;
}
.input {
  flex: 1;
  width: 100%;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
.unit {
  flex: none;
  color: var(--quiet);
  font-size: 14px;
}
@media (pointer: coarse) {
  .amount {
    min-height: 44px;
  }
}
</style>
