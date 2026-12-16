<script setup lang="ts">
/** Show the slot as if the home were in another state. */
import { overrideHome, type HomeStore } from "@/state";

const { changes } = defineProps<{ changes: Partial<HomeStore> }>();
overrideHome(changes);
</script>

<template><slot /></template>
