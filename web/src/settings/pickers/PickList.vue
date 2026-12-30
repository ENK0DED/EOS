<script lang="ts">
export interface Pick {
  value: string;
  label: string;
  /** Where it is and where it comes from. */
  help?: string;
  /** The present value, on the right. */
  detail?: string;
  /** Why the choice needs a look. */
  warning?: string;
  /** A good sign, such as a recommendation. */
  note?: string;
  /** The technical name. */
  code?: string;
}
</script>
<script setup lang="ts">
/** A list to choose from that stays in view, with the chosen entries on top. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Tick02Icon } from "@hugeicons/core-free-icons";
import { Listbox, ListboxItem } from "@ui-sdk/vue/listbox";
import { Button } from "@/components/ui/button";

const props = defineProps<{
  items: readonly Pick[];
  chosen: readonly string[];
  label: string;
  multiple?: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ choose: [values: string[]] }>();
const { t } = useI18n();

const few = 8;
const many = 60;
const limit = shallowRef(few);
watch(
  () => props.items.length,
  () => (limit.value = few),
);
const shown = computed(() => {
  const first = props.items.slice(0, limit.value);
  const rest = props.items.slice(limit.value).filter(({ value }) => props.chosen.includes(value));
  return [...first, ...rest];
});
const left = computed(() => props.items.length - shown.value.length);
const change = (next: string | string[] | null) =>
  emit("choose", next === null ? [] : Array.isArray(next) ? next : [next]);
</script>
<template>
  <Listbox
    v-if="items.length"
    class="picks"
    activation="manual"
    :multiple="multiple"
    :value="multiple ? [...chosen] : (chosen[0] ?? null)"
    :disabled="disabled"
    :aria-label="label"
    @value-change="change"
  >
    <ListboxItem
      v-for="item in shown"
      :key="item.value"
      :value="item.value"
      :label="item.label"
      class="pick"
    >
      <span class="mark" :data-round="!multiple || undefined"
        ><HugeiconsIcon
          v-if="chosen.includes(item.value)"
          :icon="Tick02Icon"
          :stroke-width="3"
          aria-hidden="true"
      /></span>
      <span class="name">{{ item.label }}</span>
      <span v-if="item.detail" class="detail">{{ item.detail }}</span>
      <span v-if="item.help || item.note || item.warning" class="hint">
        {{ item.help }}
        <span v-if="item.note" class="status">{{ item.note }}</span>
        <span v-if="item.warning" class="problem">{{ item.warning }}</span>
      </span>
      <span v-if="item.code" class="id">{{ item.code }}</span>
    </ListboxItem>
  </Listbox>
  <p v-if="left > 0 && limit >= many" class="hint">
    {{ t("settings.picker.tooMany", { n: left }) }}
  </p>
  <Button
    v-else-if="left > 0"
    variant="link"
    size="inline"
    class="justify-self-start"
    @click="limit = many"
    >{{ t("settings.picker.more", { n: Math.min(left, many - few) }) }}</Button
  >
</template>
<style scoped>
.picks {
  display: grid;
  gap: 2px;
  min-width: 0;
}
.pick {
  display: grid;
  grid-template-columns: 20px minmax(0, 1fr) auto;
  align-content: center;
  align-items: baseline;
  gap: 1px 10px;
  min-height: 44px;
  padding: 7px 10px;
  border: 1px solid transparent;
  border-radius: 10px;
  font-size: 15px;
  cursor: pointer;
}
.pick:hover,
.pick[data-highlighted] {
  background: var(--muted);
}
.pick:focus-visible {
  outline: 3px solid var(--ring);
}
.pick[aria-selected="true"] {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 6%, var(--card));
}
.pick[data-disabled] {
  cursor: not-allowed;
}
.mark {
  display: grid;
  place-items: center;
  align-self: start;
  width: 18px;
  height: 18px;
  margin-top: 2px;
  border: 1.5px solid var(--quiet);
  border-radius: 5px;
  background: var(--card);
  color: var(--primary-foreground);
}
.mark[data-round] {
  border-radius: 50%;
}
.pick[aria-selected="true"] .mark {
  border-color: var(--primary);
  background: var(--primary);
}
.mark svg {
  width: 12px;
  height: 12px;
}
.name {
  font-weight: 600;
  overflow-wrap: anywhere;
}
.detail {
  font-variant-numeric: tabular-nums;
  text-align: end;
}
.pick .hint,
.id {
  grid-column: 2 / -1;
}
.pick .hint {
  display: flex;
  flex-wrap: wrap;
  gap: 0 6px;
}
.id {
  color: var(--quiet);
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
  font-size: 12px;
  overflow-wrap: anywhere;
}
</style>
