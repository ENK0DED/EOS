<script setup lang="ts">
defineProps<{ number: number }>();
</script>
<template>
  <span
    class="inline-grid size-6 shrink-0 place-items-center rounded-full border border-surface bg-primary text-xs font-semibold text-on-primary"
    >{{ number }}</span
  >
</template>
