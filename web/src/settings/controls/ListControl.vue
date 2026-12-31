<script setup lang="ts">
/** A list of entries, each with the control or the settings of its kind. */
import { computed, defineAsyncComponent } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
import IconButton from "@/components/IconButton.vue";
import { Button } from "@/components/ui/button";
import { entryAt, useCatalog } from "../catalog";
import { useSetting } from "../context";
import { isObject } from "../draft";
import { withoutGuesses } from "../entries";
import { controlFor } from "./index";
import { rowsOf } from "../rows";
import { kindOf, nodeAt, resolve, template, type Path } from "../schema";

const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { node, value, disabled, set } = useSetting(() => props.path);
const items = computed(() => (Array.isArray(value.value) ? (value.value as unknown[]) : []));
const objects = computed(() => kindOf(node.value.items ?? {}) === "object");
const at = (index: number): Path => [...props.path, String(index)];
const control = (index: number) => controlFor(nodeAt(at(index)) ?? {}, entryAt(at(index)));
const full = computed(
  () => node.value.maxItems !== undefined && items.value.length >= node.value.maxItems,
);
const add = () =>
  set([
    ...items.value,
    node.value.items
      ? withoutGuesses(at(items.value.length), template(resolve(node.value.items)))
      : null,
  ]);
function remove(index: number) {
  const next = items.value.filter((_, position) => position !== index);
  set(next.length === 0 && node.value.nullable ? null : next);
}
/** The name of an entry: its own, else its number. */
const nameOf = (index: number) => {
  const item = items.value[index];
  const own = isObject(item) ? (item.label ?? item.name) : undefined;
  return typeof own === "string" && own.trim() ? own : `${labelOf(at(index))} ${index + 1}`;
};
</script>
<template>
  <p v-if="items.length === 0" class="muted">{{ t("settings.entry.empty") }}</p>
  <div v-for="(_, index) in items" :key="index" :class="objects ? 'entry' : 'item'">
    <template v-if="objects">
      <div class="entry-head">
        <h4>{{ nameOf(index) }}</h4>
        <Button
          variant="text"
          size="sm"
          :disabled="disabled"
          :aria-label="t('settings.entry.remove', { name: nameOf(index) })"
          @click="remove(index)"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.entry.removeShort")
          }}</Button
        >
      </div>
      <SettingRows :rows="rowsOf(at(index))" />
    </template>
    <template v-else>
      <component :is="control(index)" :path="at(index)" />
      <IconButton
        variant="ghost"
        size="icon"
        :disabled="disabled"
        :label="t('settings.entry.remove', { name: nameOf(index) })"
        @click="remove(index)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
      /></IconButton>
    </template>
  </div>
  <Button
    v-if="!full"
    variant="secondary"
    size="sm"
    class="justify-self-start"
    :disabled="disabled"
    @click="add"
    ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
      t("settings.entry.addItem")
    }}</Button
  >
</template>
<style scoped>
.entry {
  display: grid;
  gap: 10px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--outline-variant);
  border-radius: 12px;
}
.entry-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
h4 {
  font-size: 1rem;
  font-weight: 600;
}
.item {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
}
</style>
