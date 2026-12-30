<script setup lang="ts">
/** The sensors that Wattwerk creates in Home Assistant: instructions for devices and results. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { entryAt } from "../catalog";
import { useSetting, useSettings } from "../context";
import { listAt } from "../measurements";
import type { Path } from "../schema";
import MemberNone from "./MemberNone.vue";
import { membersOf, ownPrefix } from "./members";
import PickList, { type Pick } from "./PickList.vue";
import { usePickerWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { label, disabled, set } = useSetting(() => props.path);
const { draft } = useSettings();
const { created, entryName, kind } = usePickerWords();
const instructions = computed(() => props.path.at(-1) === "device_instruction_entity_ids");
const chosen = computed(() => listAt(draft.value, props.path));
const devices = computed(() => membersOf(draft.value, "devices", entryName));
/** What the last plan has, from the server. */
const planned = computed(() => {
  const field = instructions.value
    ? "eos_device_instruction_entity_ids"
    : "eos_solution_entity_ids";
  return listAt(draft.value, [...props.path.slice(0, -1), field]);
});
const items = computed<Pick[]>(() => {
  const listed: Pick[] = instructions.value
    ? devices.value.map((device) => ({
        value: ownPrefix + device.id,
        label: device.name,
        help: kind(device.kind, device.value),
        code: ownPrefix + device.id,
      }))
    : Object.keys(entryAt(props.path).options ?? {})
        .filter((id) => !id.includes("<"))
        .map((id) => ({ value: id, code: id, ...created(id) }));
  const known = new Set(listed.map(({ value }) => value));
  const others = [...new Set([...chosen.value, ...planned.value])].filter((id) => !known.has(id));
  return [
    ...listed,
    ...others.map((id) => ({
      value: id,
      code: id,
      ...created(id),
      warning:
        instructions.value && !planned.value.includes(id)
          ? t("settings.picker.own.notPlanned")
          : undefined,
    })),
  ];
});
const choose = (ids: readonly string[]) => {
  const kept = chosen.value.filter((id) => ids.includes(id));
  const next = [...kept, ...ids.filter((id) => !kept.includes(id))];
  set(next.length ? next : null);
};
</script>
<template>
  <p class="hint">
    {{ t(`settings.picker.own.${instructions ? "instructions" : "results"}`) }}
    <template v-if="!instructions && planned.length === 0">{{
      t("settings.picker.own.everyPlan")
    }}</template>
  </p>
  <MemberNone v-if="instructions && devices.length === 0" group="devices" />
  <PickList
    :items="items"
    :chosen="chosen"
    :label="label"
    :disabled="disabled"
    multiple
    @choose="choose"
  />
</template>
