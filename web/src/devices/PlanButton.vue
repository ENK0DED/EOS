<script setup lang="ts">
/**
 * Opens the dialog for a new plan. While the server calculates one it does nothing, but it keeps
 * the keyboard focus that the closed dialog gives back.
 */
import { computed } from "vue";
import { Button } from "@/components/ui/button";
import { useHome } from "@/state";

defineProps<{ disabled?: boolean }>();
const emit = defineEmits<{ plan: [] }>();
const { busy } = useHome();
const planning = computed(() => busy.value === "run");
function press() {
  if (!planning.value) emit("plan");
}
</script>
<template>
  <Button :disabled="disabled && !planning" :aria-disabled="planning || undefined" @click="press"
    ><slot
  /></Button>
</template>
