<script setup lang="ts">
/** Entries by name: devices, rooms and areas as cards, or plain values by key. */
import { computed, defineAsyncComponent, nextTick, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { entryAt } from "../catalog";
import { useSetting, useSettings } from "../context";
import { isObject } from "../draft";
import { kindOfGroup, namePath, nameValue, newEntry } from "../entries";
import NewEntry from "../NewEntry.vue";
import { controlFor } from "./index";
import { rowsOf } from "../rows";
import { entryFor, keyField, kindOf, nodeAt, type Path } from "../schema";
import SettingsEntryForm from "../SettingsEntryForm.vue";

// Both contain this control again.
const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const EntryCard = defineAsyncComponent(() => import("../EntryCard.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { draft, update } = useSettings();
const { node, value, disabled, set } = useSetting(() => props.path);
const kind = computed(() => kindOfGroup(props.path));
const entries = computed(() => (isObject(value.value) ? value.value : {}));
const names = computed(() => Object.keys(entries.value));
const objects = computed(() => kindOf(node.value.map ?? {}) === "object");
const at = (name: string): Path => [...props.path, name];
const key = computed(() => keyField(node.value));
/** The rows of an entry without the field that only repeats its key. */
const rows = (name: string) =>
  rowsOf(at(name), (path) => path.length === at(name).length + 1 && path.at(-1) === key.value);
const control = (name: string) => controlFor(nodeAt(at(name)) ?? {}, entryAt(at(name)));
const add = (name: string) => set({ ...entries.value, [name]: entryFor(node.value, name) });
function remove(name: string) {
  const { [name]: _removed, ...remaining } = entries.value;
  set(remaining);
}

const list = useTemplateRef("list");
async function create(id: string, name: string) {
  set({ ...entries.value, [id]: newEntry(props.path, id) });
  const stored = namePath(draft.value, at(id));
  if (stored) update(stored, nameValue(name));
  await nextTick();
  // The first question, past the buttons in the head.
  const card = list.value?.lastElementChild;
  (card?.querySelector<HTMLElement>("input") ?? card?.querySelector("button"))?.focus();
}
</script>
<template>
  <template v-if="kind">
    <p v-if="names.length === 0" class="muted">{{ t(`settings.source.kinds.${kind}.none`) }}</p>
    <div v-else ref="list" class="cards">
      <EntryCard v-for="name in names" :key="name" :path="at(name)" />
    </div>
    <NewEntry :kind="kind" :disabled="disabled" @create="create" />
  </template>
  <template v-else>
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
      <SettingRows v-if="objects" :rows="rows(name)" />
      <component v-else :is="control(name)" :path="at(name)" />
    </div>
    <SettingsEntryForm :entries="names" :ids="key !== null" :disabled="disabled" @add="add" />
  </template>
</template>
<style scoped>
.cards {
  display: grid;
  gap: 12px;
  min-width: 0;
}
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
