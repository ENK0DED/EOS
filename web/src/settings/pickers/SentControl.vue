<script setup lang="ts">
/** What is sent to other programs: everything, also what is added later, or a choice of it. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Message } from "@/components/ui/message";
import { entryAt } from "../catalog";
import { useSetting, useSettings } from "../context";
import ChoiceCards from "../controls/ChoiceCards.vue";
import type { Path } from "../schema";
import { membersOf, ownPrefix, resultsOf } from "./members";
import PickList, { type Pick } from "./PickList.vue";
import { usePickerWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { value, label, disabled, set } = useSetting(() => props.path);
const { draft } = useSettings();
const words = usePickerWords();
const chosen = computed(() =>
  Array.isArray(value.value)
    ? value.value.filter((item): item is string => typeof item === "string")
    : null,
);
const items = computed<Pick[]>(() => {
  const devices = membersOf(draft.value, "devices", words.entryName);
  const known: Pick[] =
    props.path.at(-1) === "device_ids"
      ? devices.map(({ id, name, kind, value: member }) => ({
          value: id,
          label: name,
          help: words.kind(kind, member),
          code: name === id ? undefined : id,
        }))
      : resultsOf(devices, Object.keys(entryAt(props.path).options ?? {})).map((id) => ({
          value: id,
          ...words.created(ownPrefix + id),
        }));
  const gone = (chosen.value ?? [])
    .filter((id) => !known.some((item) => item.value === id))
    .map((id) => ({ value: id, label: id, warning: t("settings.picker.noLonger") }));
  return [...gone, ...known];
});
const options = computed(() =>
  (["all", "some"] as const).map((id) => ({
    value: id,
    label: t(`settings.picker.sent.${id}`),
    help: t(`settings.picker.sent.${id}Help`),
  })),
);
function change(next: string) {
  // An empty list sends nothing. Without a list everything is sent.
  if ((next === "all") !== (chosen.value === null)) set(next === "all" ? null : []);
}
function choose(ids: readonly string[]) {
  const kept = (chosen.value ?? []).filter((id) => ids.includes(id));
  set([...kept, ...ids.filter((id) => !kept.includes(id))]);
}
</script>
<template>
  <ChoiceCards
    :value="chosen ? 'some' : 'all'"
    :options="options"
    :label="label"
    :disabled="disabled"
    @choose="change"
  />
  <template v-if="chosen">
    <Message v-if="chosen.length === 0" tone="warning">{{
      t("settings.picker.sent.nothing")
    }}</Message>
    <PickList
      :items="items"
      :chosen="chosen"
      :label="label"
      multiple
      :disabled="disabled"
      @choose="choose"
    />
  </template>
</template>
