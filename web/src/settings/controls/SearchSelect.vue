<script lang="ts">
export interface Choice {
  value: string;
  label: string;
  /** What the choice means, below its name. */
  help?: string;
  /** A short remark beside the name, such as a recommendation. */
  note?: string;
  /** A current reading or other detail on the right. */
  detail?: string;
}
</script>
<script setup lang="ts">
/** Search a long list of named choices by name and explanation. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon, Search01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import {
  Combobox,
  ComboboxContent,
  ComboboxEmpty,
  ComboboxInput,
  ComboboxItem,
  ComboboxItemIndicator,
  ComboboxList,
  ComboboxTrigger,
} from "@ui-sdk/vue/combobox";
import { useI18n } from "vue-i18n";

defineProps<{
  value: string | null;
  options: readonly Choice[];
  label: string;
  placeholder?: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{ choose: [value: string | null] }>();
const { t } = useI18n();
</script>
<template>
  <Combobox
    :value="value"
    :disabled="disabled"
    @value-change="(next: string | null) => emit('choose', next)"
  >
    <div class="control gap-2">
      <HugeiconsIcon
        :icon="Search01Icon"
        :stroke-width="2"
        aria-hidden="true"
        class="size-5 flex-none text-muted-foreground"
      />
      <ComboboxInput
        class="input"
        :aria-label="label"
        :placeholder="placeholder ?? t('settings.page.search')"
      />
      <ComboboxTrigger class="arrow" :aria-label="t('settings.page.showAll', { name: label })"
        ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true"
      /></ComboboxTrigger>
    </div>
    <ComboboxContent class="popup">
      <ComboboxEmpty class="muted none">{{ t("settings.page.noMatch") }}</ComboboxEmpty>
      <ComboboxList>
        <ComboboxItem
          v-for="item in options"
          :key="item.value"
          :value="item.value"
          :label="item.label"
          :keywords="[item.help ?? '', item.value]"
          class="option"
        >
          <span class="name"
            >{{ item.label }}<small v-if="item.note" class="status">{{ item.note }}</small></span
          >
          <span class="detail">{{ item.detail }}</span>
          <ComboboxItemIndicator class="check"
            ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true"
          /></ComboboxItemIndicator>
          <span v-if="item.help" class="hint">{{ item.help }}</span>
        </ComboboxItem>
      </ComboboxList>
    </ComboboxContent>
  </Combobox>
</template>
<style scoped>
.control {
  padding-inline-end: 4px;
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
  text-overflow: ellipsis;
}
.arrow {
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  color: var(--quiet);
}
.arrow svg {
  width: 20px;
}
@media (pointer: coarse) {
  .arrow {
    width: 44px;
    height: 44px;
  }
  .option {
    min-height: 44px;
  }
}
.popup {
  z-index: 50;
  width: max(var(--anchor-width), min(420px, 92vw));
  max-width: min(94vw, var(--available-width, 94vw));
  max-height: min(400px, var(--available-height, 400px));
  overflow-y: auto;
  padding: 4px;
  border: 1px solid var(--control-edge);
  border-radius: 12px;
  box-shadow: 0 8px 28px #0e1b3426;
  background: var(--card);
  color: var(--foreground);
}
.none {
  padding: 10px;
}
.option {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto 18px;
  gap: 1px 10px;
  align-items: center;
  padding: 8px 10px;
  border-radius: 8px;
  font-size: 0.875rem;
  cursor: default;
}
.option[data-highlighted] {
  outline: 2px solid var(--ring);
  outline-offset: -2px;
  background: var(--muted);
}
.name {
  font-weight: 600;
  overflow-wrap: anywhere;
}
.name .status {
  margin-inline-start: 8px;
}
.detail {
  font-weight: 600;
}
.check {
  color: var(--primary);
}
.check svg {
  width: 16px;
}
.option .hint {
  grid-column: 1 / 3;
}
</style>
