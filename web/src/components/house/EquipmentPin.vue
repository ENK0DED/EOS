<script setup lang="ts">
defineProps<{ number: number }>();
</script>
<template>
  <span
    class="inline-grid size-6 shrink-0 place-items-center rounded-full border border-background bg-primary text-caption font-semibold text-primary-foreground"
    >{{ number }}</span
  >
</template>
