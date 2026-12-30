<script setup lang="ts">
/** Devices, rooms and areas as cards with their names. */
import { computed, defineAsyncComponent, nextTick, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting, useSettings } from "../context";
import { isObject } from "../draft";
import { kindOfGroup, namePath, nameValue, newEntry } from "../entries";
import NewEntry from "../NewEntry.vue";
import type { Path } from "../schema";
import JsonControl from "./JsonControl.vue";

// It contains this control again.
const EntryCard = defineAsyncComponent(() => import("../EntryCard.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { draft, update } = useSettings();
const { value, disabled, set } = useSetting(() => props.path);
const kind = computed(() => kindOfGroup(props.path));
const entries = computed(() => (isObject(value.value) ? value.value : {}));
const names = computed(() => Object.keys(entries.value));
const at = (name: string): Path => [...props.path, name];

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
  <!-- Every other map has a control of its own. -->
  <JsonControl v-else :path="path" />
</template>
<style scoped>
.cards {
  display: grid;
  gap: 12px;
  min-width: 0;
}
</style>
