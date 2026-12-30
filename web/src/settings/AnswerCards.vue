<script lang="ts">
export interface Answer {
  value: string;
  label: string;
  help?: string;
}
</script>
<script setup lang="ts">
/** A question in natural language with a few answers, each with its explanation. */
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { Radio, RadioGroup, RadioIndicator } from "@ui-sdk/vue/radio";

defineProps<{
  question: string;
  answers: readonly Answer[];
  /** Null while the question is open. */
  value: string | null;
  disabled: boolean;
}>();
const emit = defineEmits<{ choose: [value: string] }>();
</script>
<template>
  <Field class="question" :disabled="disabled">
    <FieldLabel class="title">{{ question }}</FieldLabel>
    <RadioGroup
      class="answers"
      :value="value"
      :disabled="disabled"
      @value-change="(next: string | null) => next !== null && emit('choose', next)"
    >
      <label v-for="answer in answers" :key="answer.value" class="answer">
        <Radio :value="answer.value"><RadioIndicator /></Radio>
        <span class="text"
          ><b>{{ answer.label }}</b
          ><span v-if="answer.help" class="hint">{{ answer.help }}</span></span
        >
      </label>
    </RadioGroup>
  </Field>
</template>
<style scoped>
.question {
  display: grid;
  gap: 10px;
  min-width: 0;
}
.title {
  font-size: 16px;
  font-weight: 600;
}
.answers {
  display: grid;
  gap: 8px;
  min-width: 0;
}
.answer {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 12px;
  align-items: start;
  min-height: 44px;
  padding: 11px 14px;
  border: 1px solid var(--border);
  border-radius: 12px;
  cursor: pointer;
}
.answer:has([data-checked]) {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 6%, var(--card));
}
.answer:has(:disabled, [data-disabled]) {
  cursor: not-allowed;
}
.text {
  display: grid;
  gap: 2px;
  font-size: 16px;
}
.text b {
  font-weight: 600;
}
</style>
