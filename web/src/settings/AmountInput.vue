<script setup lang="ts">
/** A number that is not a setting by itself, with a visible label and its unit. */
import { useI18n } from "vue-i18n";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";

defineProps<{
  label: string;
  unit?: string;
  value: number | null;
  /** Only whole numbers. */
  whole?: boolean;
  min?: number;
  max?: number;
  problem?: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{ change: [value: number | null] }>();
const { locale } = useI18n();
</script>
<template>
  <Field class="amount" :disabled="disabled" :invalid="problem ? true : undefined">
    <FieldLabel class="hint">{{ label }}</FieldLabel>
    <NumberInput
      :value="value"
      :min="min"
      :max="max"
      :step="whole ? 1 : 1e-9"
      :format="{ maximumFractionDigits: whole ? 0 : 9, useGrouping: false }"
      :locale="locale"
      :disabled="disabled"
      @value-change="(next: number | null) => emit('change', next)"
    >
      <NumberInputGroup class="control group">
        <NumberInputControl class="input" />
        <span v-if="unit" class="unit" aria-hidden="true">{{ unit }}</span>
      </NumberInputGroup>
    </NumberInput>
    <p v-if="problem" class="problem">{{ problem }}</p>
  </Field>
</template>
<style scoped>
.amount {
  display: grid;
  align-content: start;
  gap: 5px;
  min-width: 0;
}
.group {
  max-width: 260px;
  gap: 8px;
}
.input {
  flex: 1;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
.unit {
  color: var(--quiet);
  font-size: 14px;
}
</style>
