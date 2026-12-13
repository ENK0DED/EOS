<script setup lang="ts">
import { ArrowUpRight, ChevronRight, CalendarDays, Zap } from "@lucide/vue";
import { devices, isSkipped, time, current, scheduled, type Device } from "../plan";
import { Button } from "./ui/button";
import Flow from "./Flow.vue";
import Forecast from "./Forecast.vue";
import DeviceIcon from "./DeviceIcon.vue";
defineEmits<{ inspect: [device: Device]; plan: []; price: [] }>();
</script>
<template>
  <div class="page-title line">
    <h1>Home overview</h1>
    <span><CalendarDays />Wednesday, 16 September</span>
  </div>
  <div class="overview">
    <Flow />
    <section class="panel agenda">
      <div class="line">
        <h2>Today's plan</h2>
        <Button variant="link" @click="$emit('plan')"
          >Edit plan<ArrowUpRight data-icon="inline-end"
        /></Button>
      </div>
      <p>{{ scheduled.length }} of {{ devices.length }} devices scheduled</p>
      <button
        v-for="device in devices"
        :key="device.id"
        @click="$emit('inspect', device)"
        class="device-row"
      >
        <DeviceIcon :device="device" />
        <span
          >{{ device.name
          }}<small>{{
            isSkipped(device) ? "Skipped today" : time(device.start) + " – " + time(device.end)
          }}</small></span
        >
        <ChevronRight />
      </button>
      <button class="tariff" @click="$emit('price')">
        <Zap />Grid price <b>{{ current.price }} ct/kWh</b><ChevronRight />
      </button>
    </section>
    <Forecast class="panel" />
  </div>
</template>
<style scoped>
.page-title span {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 14px;
  color: var(--quiet);
  font-weight: 500;
}
.page-title svg {
  width: 17px;
}
.overview {
  display: grid;
  grid-template-columns: 1.75fr 1fr;
  gap: 20px;
}
.agenda {
  display: flex;
  flex-direction: column;
}
.agenda p {
  color: var(--quiet);
  font-size: 14px;
  margin: 3px 0 11px;
}
.agenda .device-row {
  flex: 1;
  min-height: 77px;
  border-bottom: 1px solid var(--border);
}
.agenda .device-row:last-of-type {
  border: none;
}
.tariff {
  background: var(--muted);
  padding: 15px 13px;
  border-radius: 12px;
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 14px;
  margin-top: 18px;
}
.tariff b {
  margin-left: auto;
  font-size: 14px;
}
.tariff svg {
  width: 16px;
  height: 18px;
  color: var(--tariff);
}
.tariff svg:last-child {
  color: var(--quiet);
}
.tariff:hover {
  color: var(--primary);
}
.forecast {
  grid-column: 1/-1;
}
@media (max-width: 900px) {
  .overview {
    grid-template-columns: 1fr;
    gap: 14px;
  }
  .agenda .device-row {
    min-height: 65px;
  }
}
@media (max-width: 580px) {
  .page-title {
    align-items: flex-start;
    flex-direction: column;
    gap: 3px;
  }
  .page-title span {
    font-size: 12px;
  }
  .page-title svg {
    display: none;
  }
}
</style>
