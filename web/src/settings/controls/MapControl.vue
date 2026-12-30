<script setup lang="ts">
/** Entries by name. */
import { computed, defineAsyncComponent } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { entryAt } from "../catalog";
import { useSetting } from "../context";
import { controlFor } from "./index";
import { rowsOf } from "../rows";
import { entryFor, keyField, kindOf, nodeAt, type Path } from "../schema";
import DeviceSensors from "../pickers/DeviceSensors.vue";
import SettingsEntryForm from "../SettingsEntryForm.vue";

const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { node, value, disabled, set } = useSetting(() => props.path);
const entries = computed(() =>
  value.value !== null && typeof value.value === "object" && !Array.isArray(value.value)
    ? (value.value as Record<string, unknown>)
    : {},
);
const names = computed(() => Object.keys(entries.value));
const objects = computed(() => kindOf(node.value.map ?? {}) === "object");
const at = (name: string): Path => [...props.path, name];
/** The rows of an entry without the field that only repeats its name. */
const rows = (name: string) =>
  rowsOf(at(name), (path) => path.length === at(name).length + 1 && path.at(-1) === key.value);
const key = computed(() => keyField(node.value));
const control = (name: string) => controlFor(nodeAt(at(name)) ?? {}, entryAt(at(name)));
const add = (name: string) => set({ ...entries.value, [name]: entryFor(node.value, name) });
function remove(name: string) {
  const { [name]: _removed, ...remaining } = entries.value;
  set(remaining);
}
</script>
<template>
  <p v-if="names.length === 0" class="muted">{{ t("settings.entry.none") }}</p>
  <div v-for="name in names" :key="name" class="entry">
    <div class="entry-head">
      <h4>{{ name }}</h4>
      <Button
        variant="ghost"
        size="sm"
        :disabled="disabled"
        :aria-label="t('settings.entry.remove', { name })"
        @click="remove(name)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.entry.removeShort")
        }}</Button
      >
    </div>
    <template v-if="objects">
      <SettingRows :rows="rows(name)" />
      <DeviceSensors v-if="path[0] === 'devices'" :path="at(name)" />
    </template>
    <component v-else :is="control(name)" :path="at(name)" />
  </div>
  <SettingsEntryForm :entries="names" :ids="key !== null" :disabled="disabled" @add="add" />
</template>
<style scoped>
.entry {
  display: grid;
  gap: 10px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--border);
  border-radius: 14px;
}
.entry-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
h4 {
  font-size: 15px;
  font-weight: 650;
  overflow-wrap: anywhere;
}
</style>
