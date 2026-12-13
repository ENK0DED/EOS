<script setup lang="ts">
import { shallowRef } from "vue";
import {
  ChevronRight,
  CalendarClock,
  Sun,
  House,
  BatteryCharging,
  CircleCheck,
  Undo2,
  CircleMinus,
} from "@lucide/vue";
import { devices, current, battery, time, isSkipped, toggle, scheduled } from "../plan";
import DeviceIcon from "./DeviceIcon.vue";
import { Button } from "./ui/button";
import { Badge } from "./ui/badge";
const selected = shallowRef(devices[1]);
defineEmits<{ forecast: [] }>();
</script>
<template>
  <h1 class="page-title">My devices</h1>
  <button class="snapshot" @click="$emit('forecast')">
    <span><Sun />Solar <b>{{ current.pv }} kW</b></span>
    <span><House />Home <b>{{ current.load }} kW</b></span>
    <span><BatteryCharging />Battery <b>{{ battery.percent }}%</b></span>
    <ChevronRight />
  </button>
  <div class="equipment">
    <section>
      <h2>Today’s schedule</h2>
      <p>{{ scheduled.length }} of {{ devices.length }} devices scheduled</p>
      <button
        v-for="device in devices"
        :key="device.id"
        @click="selected = device"
        class="device-row"
        :aria-pressed="selected.id === device.id"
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
    </section>
    <article aria-live="polite">
      <div class="line">
        <h2>{{ selected.name }}</h2>
        <Badge variant="secondary">{{ isSkipped(selected) ? "Skipped" : "Scheduled" }}</Badge>
      </div>
      <div class="window">
        <CalendarClock />{{ isSkipped(selected) ? "Original window" : "Scheduled window" }}
        <strong>{{ time(selected.start) }} – {{ time(selected.end) }}</strong>
      </div>
      <div class="bands" :class="{ off: isSkipped(selected) }">
        <i v-for="h in 24" :key="h" :class="{ on: h > selected.start && h <= selected.end }" />
      </div>
      <div class="line ticks"><span>00:00</span><span>12:00</span><span>24:00</span></div>
      <p>
        {{
          isSkipped(selected)
            ? "Excluded from today’s forecast. Restore the original window to include it again."
            : selected.reason
        }}
      </p>
      <div class="line detail">
        <span>Planned energy</span
        ><strong
          >{{
            isSkipped(selected) ? "0.0" : (selected.kw * (selected.end - selected.start)).toFixed(1)
          }}
          kWh</strong
        >
      </div>
      <div class="line detail">
        <span>Power when running</span><strong>{{ selected.kw }} kW</strong>
      </div>
      <Button size="lg" @click="toggle(selected)">
        <template v-if="isSkipped(selected)"
          ><Undo2 data-icon="inline-start" />Restore schedule</template
        >
        <template v-else><CircleMinus data-icon="inline-start" />Skip today</template>
      </Button>
      <span class="demo"><CircleCheck />Simulation only</span>
    </article>
  </div>
</template>
<style scoped>
.snapshot,
.snapshot span,
.window,
.demo {
  display: flex;
  align-items: center;
  gap: 8px;
}
.snapshot {
  width: 100%;
  justify-content: space-between;
  background: var(--card);
  border-radius: 18px;
  padding: 22px 26px;
  color: var(--quiet);
  font-size: 14px;
}
.snapshot b {
  color: var(--foreground);
}
.snapshot svg {
  width: 20px;
  color: var(--good);
}
.snapshot:hover b {
  color: var(--good);
}
.equipment {
  display: grid;
  grid-template-columns: minmax(270px, 0.87fr) 1.3fr;
  gap: 32px;
  margin-top: 28px;
}
section {
  padding: 14px 0;
}
p {
  color: var(--quiet);
  font-size: 14px;
  margin: 6px 0 22px;
  line-height: 1.55;
}
.device-row {
  padding: 16px 14px;
  border-radius: 16px;
  margin-bottom: 5px;
}
.device-row[aria-pressed="true"] {
  background: var(--card);
  box-shadow: 0 3px 12px #16372b09;
}
article {
  border-radius: 24px;
  padding: 30px;
  background: var(--feature);
  color: var(--on-feature);
  --secondary: #d9ee95;
  --secondary-foreground: #204425;
  --primary: #d9ee95;
  --primary-foreground: #14362f;
  --quiet: #d0e4db;
}
article h2 {
  font-size: 23px;
}
.window {
  margin-top: 28px;
  font-size: 14px;
  color: var(--quiet);
  flex-wrap: wrap;
}
.window svg,
.demo svg {
  width: 17px;
}
.window strong {
  display: block;
  width: 100%;
  font-size: clamp(30px, 3.8vw, 52px);
  font-weight: 500;
  line-height: 1.15;
  letter-spacing: -0.045em;
  color: var(--on-feature);
}
.bands {
  display: flex;
  gap: 4px;
  margin-top: 24px;
}
.bands i {
  flex: 1;
  height: 42px;
  border-radius: 5px;
  background: #ffffff31;
}
.bands i.on {
  background: #d9ee95;
}
.bands.off {
  opacity: 0.42;
}
.ticks,
.demo {
  font-size: 12px;
  color: var(--quiet);
  margin-top: 6px;
}
article p {
  margin-block: 20px;
}
.detail {
  font-size: 14px;
  border-top: 1px solid #ffffff30;
  padding: 13px 0;
}
article button {
  margin-top: 13px;
  padding: 0 20px;
  height: 42px;
  border-radius: 24px;
}
.demo {
  display: inline-flex;
  margin-left: 12px;
  vertical-align: middle;
  gap: 4px;
}
@media (max-width: 790px) {
  .equipment {
    grid-template-columns: 1fr;
    gap: 6px;
    margin-top: 12px;
  }
  .snapshot {
    padding: 14px 12px;
    font-size: 12px;
    gap: 6px;
  }
  .snapshot span {
    flex-direction: column;
    gap: 2px;
  }
  .snapshot > svg {
    display: none;
  }
  .device-row {
    padding: 9px 10px;
    margin-bottom: 0;
  }
  article {
    padding: 20px;
  }
  .demo {
    display: flex;
    margin: 12px 0 0;
  }
  .window {
    margin-top: 14px;
  }
  section p {
    margin: 3px 0 12px;
  }
}
</style>
