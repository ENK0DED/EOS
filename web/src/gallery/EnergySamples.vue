<script setup lang="ts">
/** Energy flow and forecast. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { seasons, type Season } from "@/domain/daylight";
import {
  appearance,
  findChoice,
  batteryStates,
  paintColors,
  shapes,
  type BatteryState,
  type Shape,
} from "@/domain/appearance";
import EquipmentPin from "@/components/house/EquipmentPin.vue";
import HomeDrawing from "@/components/house/HomeDrawing.vue";
import { Select } from "@ui-sdk/vue/select";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import SelectOptions from "@/components/SelectOptions.vue";
import { conditions, weatherCodes } from "@/domain/weather";
import Flow from "@/components/Flow.vue";
import Forecast from "@/components/Forecast.vue";
import ForecastReview from "@/components/ForecastReview.vue";
import PriceOutlook from "@/components/PriceOutlook.vue";
import HomeInspector from "@/components/HomeInspector.vue";
import SolarHome from "@/components/SolarHome.vue";
import type { Home, Slot } from "@/domain/types";
import { useHome } from "@/state";
import HomeState from "./HomeState.vue";
import Specimen from "./Specimen.vue";
import { overview } from "./sample";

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
const forecastOptions = [
  ...Object.entries(weatherCodes).map(([code, label]) => ({ value: "wmo:" + code, label })),
  ...[
    "Very light rain",
    "Sleet",
    "Hail",
    "Frost",
    "Wind",
    "Mist",
    "Wind and rain",
    "Wind and snow",
  ].map((label) => ({
    value: label,
    label,
  })),
];
const { t, locale } = useI18n();
const shape = shallowRef<Shape>("house");
const shapeOptions = computed(() =>
  shapes.map((value) => ({ value, label: t("settings.appearance.shapes." + value) })),
);
const design = computed(() => ({
  ...appearance(),
  shape: shape.value,
  solar_layout: "both" as const,
}));
const batteryState = shallowRef<BatteryState>("charging");
const batteryOptions = computed(() =>
  batteryStates.map((value) => ({ value, label: t("ui.houseBattery_" + value) })),
);
const season = shallowRef<Season>("summer");
const seasonOptions = seasons.map((value) => ({
  value,
  label: value[0].toUpperCase() + value.slice(1),
}));
const forecast = shallowRef("wmo:2");
const night = shallowRef(false);
const sceneWeather = computed(() => conditions({ condition: forecast.value }));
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
      <HomeState :changes="changes"><Flow sample /></HomeState>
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
  <Specimen component="SolarHome" source="house weather" title="weather and lighting" panel>
    <div class="mx-auto grid max-w-2xl gap-3">
      <div class="flex flex-wrap items-center justify-between gap-3">
        <Select
          :value="shape"
          @value-change="
            (value) => {
              const chosen = findChoice(shapes, value);
              if (chosen) shape = chosen;
            }
          "
          ><SelectOptions :options="shapeOptions" :label="t('settings.field.shape')"
        /></Select>
        <Select v-model="forecast"
          ><SelectOptions :options="forecastOptions" label="House weather"
        /></Select>
        <Select
          :value="season"
          @value-change="
            (value) => {
              const chosen = findChoice(seasons, value);
              if (chosen) season = chosen;
            }
          "
        >
          <SelectOptions :options="seasonOptions" label="House season" />
        </Select>
        <label class="choice"
          ><Switch v-model:checked="night"><SwitchThumb /></Switch>Night lighting</label
        >
      </div>
      <SolarHome
        solar
        vehicle
        mode="animated"
        :design="design"
        :night="night"
        :weather="sceneWeather"
        :season="season"
      />
    </div>
  </Specimen>
  <Specimen component="EquipmentPin" title="Equipment number in the scene and key" panel>
    <EquipmentPin :number="1" />
  </Specimen>
  <Specimen
    component="HomeInspector"
    title="Inspect equipment, one connected vehicle and one exporting"
    panel
  >
    <div class="mx-auto max-w-xl">
      <!-- Select caches the last chosen label while its popup is closed. -->
      <Select
        :key="locale"
        :value="batteryState"
        @value-change="
          (value) => {
            const chosen = findChoice(batteryStates, value);
            if (chosen) batteryState = chosen;
          }
        "
      >
        <SelectOptions :options="batteryOptions" :label="t('ui.houseBatteryStatus')" />
      </Select>
      <HomeInspector
        mode="svg"
        :view="{
          design,
          night,
          season,
          weather: sceneWeather,
          solar: true,
          vehicle: true,
          inverter: true,
          producing: true,
          battery: true,
          batteryState,
          soc: 64,
          pump: true,
          fan: true,
          vehiclePower: { ev1: 0, ev2: -3.2 },
          cars: [
            {
              vehicle_id: 'ev1',
              body: 'estate',
              paint: paintColors[0],
              state: 'connected',
            },
            {
              vehicle_id: 'ev2',
              body: 'sedan',
              paint: paintColors[1],
              state: 'discharging',
            },
          ],
        }"
      />
    </div>
  </Specimen>
  <div class="grid gap-6 lg:grid-cols-2">
    <Specimen component="HomeDrawing" title="SVG, roof and balcony, current house preset" panel>
      <HomeDrawing
        :view="{
          design,
          night,
          season,
          weather: sceneWeather,
          solar: true,
          vehicle: true,
          inverter: true,
          battery: true,
          pump: true,
          radiator: true,
        }"
      />
    </Specimen>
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
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen component="PriceOutlook" title="with estimated prices" source="outlook">
      <PriceOutlook :price="overview.price!" />
    </Specimen>
    <Specimen component="PriceOutlook" title="only known prices">
      <PriceOutlook
        :price="{
          ...overview.price!,
          band: null,
          estimated_from: null,
          estimate_beyond_horizon: null,
        }"
      />
    </Specimen>
    <Specimen component="ForecastReview" source="review">
      <ForecastReview :overview="overview" />
    </Specimen>
    <Specimen component="ForecastReview" title="solar only">
      <ForecastReview :overview="{ ...overview, days: overview.days.slice(2) }" />
    </Specimen>
  </div>
</template>
