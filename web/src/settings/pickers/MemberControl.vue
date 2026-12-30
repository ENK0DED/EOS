<script setup lang="ts">
/** Choose devices, rooms or presence areas of this home by name. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting, useSettings } from "../context";
import TextControl from "../controls/TextControl.vue";
import type { Path } from "../schema";
import MemberNone from "./MemberNone.vue";
import { groupOf, membersOf } from "./members";
import PickList, { type Pick } from "./PickList.vue";
import { usePickerWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { node, kind, value, label, disabled, set } = useSetting(() => props.path);
const { draft } = useSettings();
const words = usePickerWords();
/** Stands for "nothing chosen". No entry has this name. */
const nobody = " none";
const several = computed(() => kind.value === "list");
const group = computed(() => groupOf(props.path));
const members = computed(() =>
  group.value ? membersOf(draft.value, group.value, words.entryName) : [],
);
const stored = computed(() => {
  const values = Array.isArray(value.value) ? value.value : [value.value];
  return values.filter((id): id is string => typeof id === "string" && id !== "");
});
const items = computed<Pick[]>(() => {
  const known = members.value.map(({ id, name, kind, value: member }) => ({
    value: id,
    label: name,
    help: words.kind(kind, member),
    code: name === id ? undefined : id,
  }));
  const gone = stored.value
    .filter((id) => !members.value.some((member) => member.id === id))
    .map((id) => ({ value: id, label: id, warning: t("settings.picker.noLonger") }));
  const all = [...known, ...gone];
  if (several.value || !node.value.nullable || all.length === 0) return all;
  return [{ value: nobody, label: t("settings.picker.noneOfThem") }, ...all];
});
const chosen = computed(() =>
  several.value || stored.value.length ? stored.value : node.value.nullable ? [nobody] : [],
);
function choose(ids: readonly string[]) {
  if (several.value) {
    const kept = stored.value.filter((id) => ids.includes(id));
    const next = [...kept, ...ids.filter((id) => !kept.includes(id))];
    return set(next.length === 0 && node.value.nullable ? null : next);
  }
  const [id] = ids;
  if (id !== undefined) set(id === nobody ? null : id);
}
</script>
<template>
  <TextControl v-if="!group" :path="path" />
  <template v-else>
    <MemberNone v-if="members.length === 0" :group="group" />
    <PickList
      :items="items"
      :chosen="chosen"
      :label="label"
      :multiple="several"
      :disabled="disabled"
      @choose="choose"
    />
  </template>
</template>
