<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  BatteryCharging01Icon,
  CarFrontIcon,
  HeaterIcon,
  WashingMachineIcon,
  EnergyIcon,
} from "@hugeicons/core-free-icons";
import type { DeviceKind } from "./model";
defineProps<{ kind: DeviceKind }>();
const icons = {
  battery: BatteryCharging01Icon,
  vehicle: CarFrontIcon,
  appliance: WashingMachineIcon,
  heat: HeaterIcon,
  inverter: EnergyIcon,
} as const;
</script>
<template>
  <span :class="['device-icon', kind]" aria-hidden="true"
    ><HugeiconsIcon :icon="icons[kind]" :stroke-width="2" aria-hidden="true"
  /></span>
</template>
<style scoped>
.heat {
  --icon: var(--sun);
}
.inverter {
  --icon: var(--usage);
}
</style>
