<script setup lang="ts">
import type { HTMLAttributes } from "vue";
import { cn } from "@/lib/utils";
import { dialogLooks } from "./looks";

const props = defineProps<{
  class?: HTMLAttributes["class"];
}>();
</script>

<template>
  <div data-slot="dialog-header" :class="cn(dialogLooks.header, props.class)">
    <slot />
  </div>
</template>
