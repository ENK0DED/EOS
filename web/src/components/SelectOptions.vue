<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import {
  SelectContent,
  SelectItem,
  SelectItemIndicator,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/vue/select";
import { useI18n } from "vue-i18n";
import { Badge } from "@/components/ui/badge";

const { t } = useI18n();
defineProps<{
  options: readonly { value: string; label: string; help?: string; changed?: boolean }[];
  label?: string;
}>();
</script>
<template>
  <SelectTrigger class="control select" :aria-label="label"
    ><SelectValue v-slot="{ state }">{{
      // The labels by themselves would stay in the language they were first shown in.
      options.find(({ value }) => value === state.value)?.label ?? state.label
    }}</SelectValue><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true"
  /></SelectTrigger>
  <SelectContent class="popup"
    ><SelectItem
      v-for="choice in options"
      :key="choice.value"
      :value="choice.value"
      class="option"
      :aria-label="choice.help && choice.label"
      :aria-description="choice.help"
      ><span
        >{{ choice.label
        }}<small v-if="choice.help" class="hint block">{{ choice.help }}</small></span
      ><Badge v-if="choice.changed" variant="secondary">{{ t("settings.changed") }}</Badge
      ><SelectItemIndicator class="check"
        ><HugeiconsIcon
          :icon="Tick02Icon"
          :stroke-width="2"
          aria-hidden="true" /></SelectItemIndicator></SelectItem
  ></SelectContent>
</template>
<style scoped>
.select {
  overflow-wrap: anywhere;
  white-space: normal;
  justify-content: space-between;
  text-align: left;
}
/* In the middle of the field, also when a label moves the text down. */
.select svg {
  margin-block: calc(-1 * var(--field-top, 15px)) calc(-1 * var(--field-bottom, 15px));
}
.popup {
  z-index: 50;
  width: max-content;
  min-width: min(var(--anchor-width), 94vw);
  max-width: min(94vw, var(--available-width, 94vw));
  overflow-wrap: anywhere;
  max-height: min(320px, var(--available-height, 320px));
  overflow-y: auto;
  background: var(--surface-container);
  border-radius: 12px;
  box-shadow: 0 8px 28px oklch(0.225 0.052 262 / 0.15);
  padding: 4px;
  color: var(--on-surface);
}
.option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 8px 10px;
  border-radius: 8px;
  font-size: 0.875rem;
  cursor: default;
}
@media (pointer: coarse) {
  .option {
    min-height: 44px;
  }
}
.option[data-highlighted] {
  background: color-mix(in oklab, var(--on-surface) 10%, var(--surface-container));
}
.check {
  margin-left: auto;
  display: inline-flex;
  color: var(--primary);
}
.check svg {
  width: 16px;
}
</style>
