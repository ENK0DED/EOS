<script setup lang="ts">
/** A color to pick, with its code for an exact one. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Input } from "@ui-sdk/vue/input";
import { useSetting } from "../context";
import type { Path } from "../schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { value, label, error, disabled, set, id } = useSetting(() => props.path);
const text = computed(() => (typeof value.value === "string" ? value.value : ""));
const known = computed(() => /^#[0-9a-f]{6}$/i.test(text.value));
</script>
<template>
  <div class="color">
    <input
      type="color"
      class="swatch"
      :value="known ? text : '#000000'"
      :aria-label="t('settings.control.color.pick', { name: label })"
      :disabled="disabled"
      @change="(event) => set((event.target as HTMLInputElement).value)"
    />
    <Input
      class="control"
      :value="text"
      placeholder="#2061e6"
      maxlength="7"
      spellcheck="false"
      autocomplete="off"
      :aria-label="t('settings.control.color.code', { name: label })"
      :aria-invalid="error || !known ? true : undefined"
      :aria-describedby="`help-${id} error-${id}`"
      :disabled="disabled"
      @value-change="(next: string) => set(next)"
    />
  </div>
</template>
<style scoped>
.color {
  display: grid;
  grid-template-columns: 52px minmax(0, 140px);
  gap: 8px;
}
.swatch {
  width: 52px;
  height: 40px;
  padding: 4px;
  border: 1px solid var(--control-edge);
  border-radius: 8px;
  background: var(--card);
  cursor: pointer;
}
@media (pointer: coarse) {
  .swatch {
    height: 44px;
  }
}
</style>
