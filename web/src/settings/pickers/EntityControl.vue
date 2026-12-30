<script setup lang="ts">
/** The entity of Home Assistant for one setting, a measured value or a linked setting. */
import { computed } from "vue";
import { useSetting } from "../context";
import { linksPath } from "../measurements";
import type { Path } from "../schema";
import EntityPicker from "./EntityPicker.vue";
import SensorChoice from "./SensorChoice.vue";
import SettingLink from "./SettingLink.vue";
import { settingLinksPath } from "../measurements";
import { isIn } from "./words";

const props = defineProps<{ path: Path }>();
const { node, value, label, disabled, set } = useSetting(() => props.path);
const chosen = computed(() =>
  typeof value.value === "string" && value.value !== "" ? [value.value] : [],
);
</script>
<template>
  <SensorChoice v-if="isIn(path, linksPath)" :path="path" />
  <SettingLink v-else-if="isIn(path, settingLinksPath)" :path="path" />
  <EntityPicker
    v-else
    :chosen="chosen"
    :purpose="path[0] === 'pvforecast' ? 'forecast' : 'any'"
    :label="label"
    :disabled="disabled"
    :fixed="!node.nullable"
    @choose="([id]) => set(id ?? (node.nullable ? null : ''))"
  />
</template>
