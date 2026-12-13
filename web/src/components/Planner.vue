<script setup lang="ts">
import { shallowRef } from "vue";
import { BatteryCharging, Clock3, Sun, House, Zap } from "@lucide/vue";
import { devices, hours, now, time, today, isSkipped, battery, type Device } from "../plan";
import Forecast from "./Forecast.vue";
import DeviceIcon from "./DeviceIcon.vue";
import { Button } from "./ui/button";
defineEmits<{ inspect: [device: Device] }>();
const hour = shallowRef(now);
</script>
<template>
  <div class="line page-title">
    <h1>Wednesday, 16 Sep</h1>
    <Button variant="outline" size="lg" @click="hour = now"
      ><Clock3 data-icon="inline-start" />Now</Button
    >
  </div>
  <div class="ledger">
    <div>
      <Sun />Solar forecast<b>{{ today.solar.toFixed(1) }} <small>kWh</small></b>
    </div>
    <div>
      <House />Consumption<b>{{ today.usage.toFixed(1) }} <small>kWh</small></b>
    </div>
    <div>
      <BatteryCharging />Battery now<b>{{ battery.percent }}<small>%</small></b>
    </div>
    <div>
      <Zap />Price at {{ time(hour) }}<b>{{ hours[hour].price }} <small>ct/kWh</small></b>
    </div>
  </div>
  <Forecast v-model="hour" large />
  <section class="tracks">
    <div class="line">
      <h2>Device schedule</h2>
      <span>{{ today.flexible.toFixed(1) }} kWh planned</span>
    </div>
    <button v-for="d in devices" :key="d.id" class="track" @click="$emit('inspect', d)">
      <DeviceIcon :device="d" />
      <div :class="{ skipped: isSkipped(d) }">
        <b
          :style="{ left: (d.start * 100) / 24 + '%', width: ((d.end - d.start) * 100) / 24 + '%' }"
        />
        <i :style="{ left: (hour * 100) / 24 + '%' }" />
        <small
          ><strong>{{ d.name }}</strong>
          {{ isSkipped(d) ? "Skipped" : time(d.start) + " – " + time(d.end) }}</small
        >
      </div>
    </button>
  </section>
</template>
<style scoped>
.ledger {
  display: grid;
  grid-template-columns: repeat(4, 1fr);
  margin: 26px 0 30px;
}
.ledger div {
  display: grid;
  grid-template-columns: auto 1fr;
  gap: 5px 8px;
  align-items: center;
  border-inline-start: 1px solid var(--border);
  padding-inline-start: clamp(16px, 3vw, 44px);
  color: var(--quiet);
  font-size: 14px;
}
.ledger div:first-child {
  padding: 0;
  border: none;
}
.ledger svg {
  width: 17px;
  color: var(--usage);
}
.ledger div:first-child svg {
  color: var(--sun);
}
.ledger div:nth-child(3) svg {
  color: var(--charge);
}
.ledger div:last-child svg {
  color: var(--tariff);
}
.ledger b {
  grid-column: 1/-1;
  font-size: 36px;
  font-weight: 550;
  letter-spacing: -0.04em;
  color: var(--foreground);
}
.ledger small {
  font-size: 17px;
  color: var(--quiet);
  letter-spacing: 0;
}
.forecast {
  padding-block: 24px 12px;
  border-block: 1px solid var(--border);
}
.tracks {
  padding-top: 24px;
  font-size: 14px;
}
.tracks .line > span {
  color: var(--quiet);
}
.track {
  display: grid;
  grid-template-columns: 31px auto;
  padding-right: 20px;
  align-items: center;
  text-align: left;
  width: 100%;
  margin-top: 9px;
}
.track :deep(.device-icon) {
  width: 25px;
  height: 25px;
  background: var(--muted);
  color: var(--primary);
}
.track :deep(svg) {
  width: 17px;
}
.track div {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12px;
  color: var(--quiet);
}
button.track div {
  height: 30px;
  background: repeating-linear-gradient(90deg, var(--border) 0 1px, var(--muted) 1px 4.16667%);
  border-radius: 7px;
}
.track b {
  position: absolute;
  height: 22px;
  border-radius: 5px;
  background: var(--usage);
}
.track:hover b {
  background: var(--sun);
}
.track i {
  position: absolute;
  height: 100%;
  border-inline-start: 1px dashed var(--foreground);
}
.track strong {
  margin-right: 12px;
  font-size: 13px;
}
.track small {
  padding-left: 12px;
  font-size: 12px;
  color: var(--foreground);
}
.skipped b {
  opacity: 0.3;
}
@media (max-width: 680px) {
  .track small {
    padding-left: 6px;
    display: grid;
    line-height: 1.2;
  }
  .track strong {
    font-size: 11px;
    margin: 0;
  }
  button.track div {
    height: 36px;
  }
  .ledger {
    grid-template-columns: 1fr 1fr;
    row-gap: 14px;
    margin-block: 16px;
  }
  .ledger div {
    font-size: 12px;
  }
  .ledger div:nth-child(odd) {
    padding: 0;
    border: 0;
  }
  .ledger b {
    font-size: 26px;
  }
  .ledger small {
    font-size: 14px;
  }
  .tracks .line > span,
  .track small {
    font-size: 11px;
  }
}
</style>
