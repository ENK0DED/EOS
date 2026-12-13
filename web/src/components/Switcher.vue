<script setup lang="ts">
import { useShortcut } from "@ui-sdk/vue/shortcuts";
import { ChevronLeft, ChevronRight } from "@lucide/vue";
import { Button } from "./ui/button";
import { designs, type Variant } from "../plan";
const props = defineProps<{ variant: Variant; blocked: boolean }>();
const emit = defineEmits<{ select: [value: Variant] }>();
const keys = Object.keys(designs) as Variant[];
function cycle(by: number) {
  emit("select", keys[(keys.indexOf(props.variant) + by + keys.length) % keys.length]);
}
const when = () =>
  !props.blocked &&
  !document.activeElement?.closest(
    'input, textarea, select, [contenteditable], [role="radiogroup"], [role="dialog"]',
  );
useShortcut("ArrowLeft", () => cycle(-1), { when });
useShortcut("ArrowRight", () => cycle(1), { when });
</script>
<template>
  <aside class="switcher" aria-label="Compare prototypes">
    <Button variant="ghost" size="icon-lg" aria-label="Previous design" @click="cycle(-1)"
      ><ChevronLeft
    /></Button>
    <span aria-live="polite"><b>{{ variant }}</b> {{ designs[variant] }}</span>
    <Button variant="ghost" size="icon-lg" aria-label="Next design" @click="cycle(1)"
      ><ChevronRight
    /></Button>
  </aside>
</template>
