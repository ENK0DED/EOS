<script setup lang="ts">
/** A few choices, each with its explanation. */
import { Radio, RadioGroup, RadioIndicator } from "@ui-sdk/vue/radio";
import type { Choice } from "./SearchSelect.vue";

defineProps<{
  value: string | null;
  options: readonly Choice[];
  label: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{ choose: [value: string] }>();
</script>
<template>
  <RadioGroup
    class="choices"
    :value="value"
    :disabled="disabled"
    :aria-label="label"
    @value-change="(next: string | null) => next !== null && emit('choose', next)"
  >
    <label v-for="item in options" :key="item.value" class="choice-card">
      <Radio :value="item.value"><RadioIndicator /></Radio>
      <span class="text"
        ><b>{{ item.label }}</b><small v-if="item.note" class="status">{{ item.note }}</small
        ><span v-if="item.help" class="hint">{{ item.help }}</span></span
      >
    </label>
  </RadioGroup>
</template>
<style scoped>
.choices {
  display: grid;
  gap: 8px;
  min-width: 0;
}
.text {
  display: flex;
  flex-wrap: wrap;
  gap: 1px 8px;
  align-items: baseline;
  font-size: 1rem;
}
.text b {
  font-weight: 600;
}
.text .hint {
  flex-basis: 100%;
}
</style>
