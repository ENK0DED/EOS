<script setup lang="ts">
/** Short names to switch on and off, such as weekdays or months. */
import { Toggle, ToggleGroup } from "@ui-sdk/vue/toggle";

defineProps<{
  label: string;
  options: readonly { value: string; label: string; name?: string }[];
  chosen: readonly string[];
  /** Only one can be on, and it stays on. */
  single?: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ choose: [values: readonly string[]] }>();
</script>
<template>
  <ToggleGroup
    :multiple="!single"
    :deselectable="!single"
    :value="[...chosen]"
    :disabled="disabled"
    :aria-label="label"
    class="toggles"
    @value-change="(next: readonly string[]) => emit('choose', next)"
  >
    <Toggle
      v-for="option in options"
      :key="option.value"
      :value="option.value"
      :aria-label="option.name ?? option.label"
      class="toggle"
      >{{ option.label }}</Toggle
    >
  </ToggleGroup>
</template>
<style scoped>
.toggles {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.toggle {
  min-width: 42px;
  min-height: 40px;
  padding-inline: 12px;
  border-radius: 24px;
  background: var(--secondary-container);
  color: var(--on-secondary-container);
  font-size: 0.875rem;
  font-weight: 500;
}
.toggle:hover:enabled {
  background: color-mix(in oklab, var(--on-secondary-container) 8%, var(--secondary-container));
}
.toggle:active:enabled {
  background: color-mix(in oklab, var(--on-secondary-container) 16%, var(--secondary-container));
}
.toggle[aria-pressed="true"],
.toggle[aria-pressed="true"]:is(:hover, :active) {
  background: var(--primary);
  color: var(--on-primary);
}
.toggle:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}
@media (pointer: coarse) {
  .toggle {
    min-width: 44px;
    min-height: 44px;
  }
}
</style>
