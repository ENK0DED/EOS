<script setup lang="ts">
import {
  SegmentedControl,
  SegmentedControlItem,
  SegmentedControlIndicator,
} from "@ui-sdk/vue/segmented-control";
defineProps<{ label: string; options: readonly string[] }>();
const value = defineModel<string>({ required: true });
</script>
<template>
  <SegmentedControl
    :value="value"
    :aria-label="label"
    @value-change="
      (next) => {
        if (next) value = next;
      }
    "
  >
    <SegmentedControlIndicator />
    <SegmentedControlItem v-for="option in options" :key="option" :value="option">{{
      option
    }}</SegmentedControlItem>
  </SegmentedControl>
</template>
