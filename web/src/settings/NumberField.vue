<script setup lang="ts">
/** A number that is not a setting by itself, with a visible label and its unit. */
import { Field, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import NumberBox from "./controls/NumberBox.vue";

defineProps<{
  label: string;
  unit?: string;
  value: number | null;
  /** Only whole numbers. */
  whole?: boolean;
  /** Phones may show keys without a minus sign. */
  positive?: boolean;
  problem?: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{ change: [value: number | null] }>();
</script>
<template>
  <Field class="amount" :disabled="disabled" :invalid="problem ? true : undefined">
    <FieldLabel class="hint">{{ label }}</FieldLabel>
    <NumberBox
      :value="value"
      :unit="unit"
      :whole="whole"
      :positive="positive"
      :disabled="disabled"
      @change="(next) => emit('change', next)"
    />
    <FieldError v-if="problem" match>{{ problem }}</FieldError>
  </Field>
</template>
<style scoped>
.amount {
  display: grid;
  align-content: start;
  gap: 4px;
  min-width: 0;
}
</style>
