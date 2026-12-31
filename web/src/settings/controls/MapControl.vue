<script setup lang="ts">
/** Devices, rooms and areas as cards with their names. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { computed, defineAsyncComponent, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting, useSettings } from "../context";
import { getAt, isObject } from "../draft";
import { kindOfGroup, namePath, nameValue, newEntry } from "../entries";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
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
/** With more devices than the limit of the group, the server makes no plan. */
const limitPath = computed(() => [props.path[0]!, `max_${props.path.at(-1)}`]);
const limit = computed(() => getAt(draft.value, limitPath.value));
const overLimit = computed(
  () => typeof limit.value === "number" && names.value.length > limit.value,
);
const at = (name: string): Path => [...props.path, name];

const whole = useTemplateRef("whole");
function create(id: string, name: string) {
  set({ ...entries.value, [id]: newEntry(props.path, id) });
  const stored = namePath(draft.value, at(id));
  if (stored) update(stored, nameValue(name));
  // The first question, past the buttons in the head. The first card has to load.
  focusWhen(() => {
    const card = document.getElementById(`field-${at(id).join("/")}`);
    return card?.querySelector<HTMLElement>("input") ?? card?.querySelector("button");
  });
}
/** The button for a new entry takes over once the card and its question are gone. */
const focusAdd = (id: string) =>
  focusWhen(() =>
    document.getElementById(`field-${at(id).join("/")}`) ||
    document.querySelector("[role=alertdialog]")
      ? null
      : whole.value?.querySelector<HTMLElement>(":scope > :last-child button"),
  );
async function focusWhen(find: () => HTMLElement | null | undefined) {
  for (let frame = 0; frame < 60; frame++) {
    await new Promise(requestAnimationFrame);
    const found = find();
    if (found) return found.focus();
  }
}
</script>
<template>
  <div v-if="kind" ref="whole" class="entries">
    <p v-if="names.length === 0" class="muted">{{ t(`settings.source.kinds.${kind}.none`) }}</p>
    <div v-else class="cards">
      <EntryCard v-for="name in names" :key="name" :path="at(name)" @removed="focusAdd(name)" />
    </div>
    <Message v-if="overLimit" role="status" tone="warning">
      <p>{{ t("settings.source.entry.overLimit", { n: limit }) }}</p>
      <template #actions>
        <Button variant="secondary" size="sm" :disabled="disabled" @click="update(limitPath, null)"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.entry.dropLimit")
          }}</Button
        >
      </template></Message
    >
    <NewEntry :kind="kind" :disabled="disabled" @create="create" />
  </div>
  <!-- Every other map has a control of its own. -->
  <JsonControl v-else :path="path" />
</template>
<style scoped>
.entries,
.cards {
  display: grid;
  gap: 12px;
  min-width: 0;
}
</style>
