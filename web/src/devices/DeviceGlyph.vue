<script setup lang="ts">
import { BatteryCharging, CarFront, Heater, WashingMachine, Zap } from "@lucide/vue";
import type { DeviceKind } from "./model";
defineProps<{ kind: DeviceKind }>();
const icons = {
  battery: BatteryCharging,
  vehicle: CarFront,
  appliance: WashingMachine,
  heat: Heater,
  inverter: Zap,
} as const;
</script>
<template>
  <span :class="['device-icon', kind]" aria-hidden="true"><component :is="icons[kind]" /></span>
</template>
<style scoped>
.heat {
  --icon: var(--sun);
}
.inverter {
  --icon: var(--usage);
}
</style>
