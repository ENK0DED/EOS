<script setup lang="ts">
/** Energy flow and forecast. */
import { computed, shallowRef } from "vue";
import Flow from "@/components/Flow.vue";
import Forecast from "@/components/Forecast.vue";
import SolarHome from "@/components/SolarHome.vue";
import type { Home, Slot } from "@/domain/types";
import { useHome } from "@/state";
import HomeState from "./HomeState.vue";
import Specimen from "./Specimen.vue";

const { model } = useHome();
const now = (change: Partial<Slot> | null, rest: Partial<Home> = {}) => ({
  model: computed(() => {
    const { current } = model.value;
    return { ...model.value, ...rest, current: change && current && { ...current, ...change } };
  }),
});
const planned = { grid: "planned", battery: "planned" } as const;
const flows = {
  "every device, surplus": now({ grid: -1.8 }),
  "night, importing": now({
    solar: 0,
    grid: 2.4,
    battery: -0.6,
    vehicle: 0,
    heat: 0,
    sources: planned,
  }),
  "balanced, battery idle": now({ grid: 0, battery: 0 }),
  "partial readings": now({
    sources: { grid: "partialMeasurement", battery: "partialMeasurement", solar: "measured" },
  }),
  "no readings": now(null),
  "no server": { ...now({}), offline: shallowRef(true) },
  "no devices, no solar": now({ grid: 0.5, load: 0.5 }, { devices: [], solarConfigured: false }),
};
const houses = [
  { solar: true, vehicle: true },
  { solar: true, vehicle: false },
  { solar: false, vehicle: true },
  { solar: false, vehicle: false },
];
const empty = { model: computed(() => ({ ...model.value, slots: [] })) };
</script>

<template>
  <div class="grid gap-6 lg:grid-cols-2">
    <Specimen
      v-for="(changes, title) in flows"
      :key="title"
      component="Flow"
      :title="title"
      :source="'flow ' + title"
    >
      <HomeState :changes="changes"><Flow /></HomeState>
    </Specimen>
  </div>
  <div class="grid grid-cols-2 gap-6 lg:grid-cols-4">
    <Specimen
      v-for="house in houses"
      :key="JSON.stringify(house)"
      component="SolarHome"
      :title="`solar ${house.solar}, vehicle ${house.vehicle}`"
      panel
    >
      <SolarHome v-bind="house" />
    </Specimen>
  </div>
  <div class="grid gap-6 lg:grid-cols-2">
    <Specimen component="Forecast" title="overview, power"><Forecast class="panel" /></Specimen>
    <Specimen component="Forecast" title="overview, prices">
      <Forecast class="panel" initial="prices" />
    </Specimen>
    <Specimen component="Forecast" title="no data" source="forecast empty">
      <HomeState :changes="empty"><Forecast class="panel" /></HomeState>
    </Specimen>
  </div>
  <Specimen
    component="Forecast"
    title="large, with ForecastPlot, ForecastTracks and ForecastTable"
    source="forecast"
  >
    <Forecast class="panel" large />
  </Specimen>
</template>
