<script setup lang="ts">
/** One weekday, or every day while none is chosen. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting } from "../context";
import type { Path } from "../schema";
import ToggleRow from "./ToggleRow.vue";
import { dayOf } from "./windows";
import { useWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { names } = useWords();
const { value, label, disabled, set } = useSetting(() => props.path);
const options = computed(() => [
  { value: "every", label: t("settings.control.windows.everyDay") },
  ...names.value.longDay.map((name, index) => ({ value: String(index), label: name })),
]);
const chosen = computed(() => {
  const day = dayOf(value.value);
  return day === undefined ? [] : [day === null ? "every" : String(day)];
});
const choose = ([next]: readonly string[]) =>
  next !== undefined && set(next === "every" ? null : Number(next));
</script>
<template>
  <ToggleRow
    :label="label"
    :options="options"
    :chosen="chosen"
    single
    :disabled="disabled"
    @choose="choose"
  />
</template>
