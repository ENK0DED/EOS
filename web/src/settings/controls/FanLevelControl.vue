<script setup lang="ts">
/** One of the fan speeds that are set up beside this setting. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { useSetting, useSettings } from "../context";
import { getAt } from "../draft";
import type { Path } from "../schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { draft } = useSettings();
const { value, label, disabled, set } = useSetting(() => props.path);
const names = computed(() => {
  const levels = getAt(draft.value, [...props.path.slice(0, -1), "fan_levels"]);
  return (Array.isArray(levels) ? (levels as { level_id?: unknown }[]) : [])
    .map((level) => String(level?.level_id ?? ""))
    .filter(Boolean);
});
const chosen = computed(() => (typeof value.value === "string" ? value.value : ""));
const options = computed(() => [
  ...names.value.map((name) => ({ value: name, label: name })),
  ...(chosen.value && !names.value.includes(chosen.value)
    ? [{ value: chosen.value, label: t("settings.control.fan.unknown", { name: chosen.value }) }]
    : []),
]);
</script>
<template>
  <p v-if="options.length === 0" class="muted">{{ t("settings.control.fan.none") }}</p>
  <Select
    v-else
    :value="chosen || null"
    :disabled="disabled"
    @value-change="(next: unknown) => set(next)"
    ><SelectOptions :options="options" :label="label"
  /></Select>
</template>
