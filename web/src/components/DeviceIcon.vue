<script setup lang="ts">
import { CarFront, WashingMachine, Utensils } from "@lucide/vue";
import type { Device } from "../plan";
defineProps<{ device: Device }>();
const icons = { ev: CarFront, washer: WashingMachine, dishwasher: Utensils };
</script>
<template>
  <span :class="['device-icon', device.id]"><component :is="icons[device.id]" /></span>
</template>
