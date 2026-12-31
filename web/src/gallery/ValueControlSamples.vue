<script setup lang="ts">
/** The controls for times, directions, tables, lists of values and own data, each on a setting. */
import { setAt } from "@/settings/draft";
import SettingRow from "@/settings/SettingRow.vue";
import SettingsPage from "./SettingsPage.vue";
import Specimen from "./Specimen.vue";
import { config } from "./sample";

interface Sample {
  component: string;
  title: string;
  path: string;
  value: unknown;
  disabled?: boolean;
  source?: string;
}
const window = (start_time: string, end_time: string, rest: object = {}) => ({
  start_time,
  duration: "PT0S",
  end_time,
  ...rest,
});
const price = "elecprice/elecpricefixed/elecprice_marketprice_amt_kwh/windows";
const plane = "pvforecast/planes/0";
const heatPump = "devices/heat_sources/heatpump/heat_pump/custom_profile";
const zone = "thermal/zones/living";
const allDay = window("00:00", "00:00");
const solar = Array.from({ length: 48 }, (_, hour) =>
  Math.round(Math.max(0, Math.sin(((hour % 24) - 6) / 3.8)) * 3200),
);
const heatPoints = [35, 45, 55].flatMap((flow, row) =>
  [-7, 2, 7, 12].map((outdoor, column) => ({
    outdoor_temperature_c: outdoor,
    delivery_temperature_c: flow,
    cop: Number(([2.85, 3.69, 4.52, 5.14][column]! - row * 0.6).toFixed(2)),
  })),
);
const operatingPoints = [
  [-25, 55, 4120, 2446.666667],
  [-7, 35, 5400, 1885],
  [7, 35, 5000, 1031],
].map(([outdoor, flow, heat, electricity], index) => ({
  outdoor_temperature_c: outdoor,
  delivery_temperature_c: flow,
  thermal_power_w: heat,
  electric_power_w: electricity,
  point_id: `p${index}`,
  source: "data sheet",
}));

const samples: readonly Sample[] = [
  {
    component: "TimeWindowsControl",
    title: "price with a night tariff",
    source: "windows price",
    path: price,
    value: [
      ...[0, 1, 2, 3, 4].map((day_of_week) =>
        window("22:00", "06:00", { day_of_week, value: 0.24 }),
      ),
      { ...allDay, value: 0.32 },
    ],
  },
  {
    component: "TimeWindowsControl",
    title: "one price",
    path: price,
    value: [{ ...allDay, value: 0.32 }],
  },
  {
    component: "TimeWindowsControl",
    title: "gap and overlap",
    source: "windows gap",
    path: price,
    value: [
      window("17:00", "21:00", { value: 0.4 }),
      window("06:00", "22:00", { value: 0.3, month: 7 }),
      window("08:00", "20:00", { value: 0.2 }),
    ],
  },
  {
    component: "TimeWindowsControl",
    title: "disabled",
    path: price,
    value: [window("06:00", "22:00", { value: 0.3 })],
    disabled: true,
  },
  {
    component: "TimeWindowsControl",
    title: "battery reserve",
    path: "devices/batteries/bat1/reserve_soc_time_windows",
    value: { windows: [window("17:00", "22:00", { value: 40 }), window("06:00", "09:00")] },
  },
  {
    component: "TimeWindowsControl",
    title: "one for each run",
    path: "devices/home_appliances/dishwasher/cycle_time_windows",
    value: { windows: [window("08:00", "12:00", { value: 0 }), window("18:00", "23:00")] },
  },
  {
    component: "TimeWindowsControl",
    title: "times only",
    path: "presence/zones/sample/ignore_windows",
    value: [["01:00", "03:00"]],
  },
  {
    component: "TimeWindowsControl",
    title: "nothing entered",
    path: "devices/home_appliances/dishwasher/time_windows",
    value: null,
  },
  {
    component: "MomentControl",
    title: "date and time",
    source: "moment",
    path: "devices/home_appliances/dishwasher/deadline_datetime",
    value: "2026-07-16T05:00:00Z",
  },
  {
    component: "CompassControl",
    title: "degrees",
    source: "compass",
    path: `${plane}/surface_azimuth`,
    value: 200,
  },
  { component: "CompassControl", title: "names", path: "eosdash/home/facing", value: "SW" },
  {
    component: "TiltControl",
    title: "roof",
    source: "tilt",
    path: `${plane}/surface_tilt`,
    value: 35,
  },
  {
    component: "HorizonControl",
    title: "shade",
    source: "horizon",
    path: `${plane}/userhorizon`,
    value: [0, 5, 12, 25, 18, 4, 0, 0],
  },
  { component: "HorizonControl", title: "free view", path: `${plane}/userhorizon`, value: null },
  {
    component: "CurveControl",
    title: "efficiency",
    source: "curve",
    path: "devices/inverters/inv1/profile_adjustment/dc_to_ac_efficiency_curve",
    value: [
      [0.05, 0.86],
      [0.1, 0.92],
      [0.3, 0.96],
      [1, 0.95],
    ],
  },
  {
    component: "CurveControl",
    title: "with a mistake",
    path: "devices/electric_vehicles/ev1/soc_value_steps",
    value: [
      [50, 0.1],
      [80, 0.2],
    ],
  },
  {
    component: "CurveControl",
    title: "heat pump by two temperatures",
    source: "curve lines",
    path: `${heatPump}/cop_points`,
    value: heatPoints,
  },
  {
    component: "CurveControl",
    title: "heat pump by heat and electricity",
    path: `${heatPump}/operating_points`,
    value: operatingPoints,
  },
  {
    component: "SectionsControl",
    title: "run of an appliance",
    source: "sections",
    path: "devices/home_appliances/dishwasher/load_profile_power_w",
    value: [2000, 200, 150, 1900, 80],
  },
  {
    component: "LevelsControl",
    title: "own levels",
    source: "levels",
    path: "devices/batteries/bat1/charge_rates",
    value: [0, 0.375, 0.5, 0.75, 1],
  },
  {
    component: "LevelsControl",
    title: "preset levels",
    path: "devices/batteries/bat1/charge_rates",
    value: null,
  },
  {
    component: "LevelsControl",
    title: "preset levels, disabled",
    path: "devices/batteries/bat1/charge_rates",
    value: null,
    disabled: true,
  },
  {
    component: "WeightsControl",
    title: "one changed, one unknown",
    source: "weights",
    path: "optimization/penalties",
    value: { ev_soc_miss: 20, custom: 3 },
  },
  {
    component: "LinesControl",
    title: "colors",
    source: "lines",
    path: "eosdash/plan/color",
    value: { battery1_soc_factor: "#2061e6", grid_power: "blue" },
  },
  {
    component: "LinesControl",
    title: "switches",
    path: "eosdash/plan/visible",
    value: { battery1_soc_factor: true, mode_SELF_CONSUMPTION: false },
  },
  {
    component: "UnionControl",
    title: "a kind with its settings",
    source: "union",
    path: `${zone}/distribution`,
    value: {
      kind: "air",
      air_capacity_j_per_k: 60_000,
      air_temperature_bounds: { min_temperature_c: 18, max_temperature_c: 50 },
      fan_levels: [
        { level_id: "low", conductance_w_per_k: 120, electric_power_w: 20 },
        { level_id: "high", conductance_w_per_k: 260, electric_power_w: 60 },
      ],
      default_fan_level_id: "low",
    },
  },
  {
    component: "UnionControl",
    title: "values that do not fit together",
    path: `${zone}/distribution`,
    value: {
      kind: "water",
      emitter_type: "underfloor",
      water_capacity_j_per_k: 80_000,
      emitter_capacity_j_per_k: 4_000_000,
      water_to_emitter_conductance_w_per_k: 400,
      emitter_to_room_conductance_w_per_k: 300,
      water_temperature_bounds: { min_temperature_c: 18, max_temperature_c: 45 },
      emitter_temperature_bounds: { min_temperature_c: 18, max_temperature_c: 32 },
      source_mass_flow_kg_per_s: 0.2,
      buffer: {
        capacity_j_per_k: 838_000,
        temperature_bounds: { min_temperature_c: 20, max_temperature_c: 55 },
      },
    },
  },
  {
    component: "UnionControl",
    title: "nothing chosen",
    path: `${zone}/model_parameters`,
    value: null,
  },
  {
    component: "ImportControl",
    title: "readable",
    source: "import",
    path: "pvforecast/pvforecastimport/import_json",
    value: JSON.stringify({ pvforecast_ac_power: solar }),
  },
  {
    component: "ImportControl",
    title: "with a mistake",
    path: "elecprice/elecpriceimport/import_json",
    value: '{"price": [0.3]}',
  },
  {
    component: "ImportControl",
    title: "file",
    path: "load/loadimport/import_file_path",
    value: "/data/load.json",
  },
];
</script>

<template>
  <div class="grid grid-cols-1 items-start gap-6 lg:grid-cols-2">
    <Specimen
      v-for="sample in samples"
      :key="sample.component + sample.title"
      component="SettingRow"
      :title="`${sample.component}: ${sample.title}`"
      :source="sample.source"
      panel
    >
      <SettingsPage
        :base="setAt(config, sample.path.split('/'), sample.value)"
        :target="sample.path"
        :disabled="sample.disabled"
        ><SettingRow :path="sample.path.split('/')"
      /></SettingsPage>
    </Specimen>
  </div>
</template>
