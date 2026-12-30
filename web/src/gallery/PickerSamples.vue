<script setup lang="ts">
/** Pickers for sensors of Home Assistant, devices, rooms and types of device. */
import SensorDoubt from "@/settings/pickers/SensorDoubt.vue";
import SettingRow from "@/settings/SettingRow.vue";
import SettingsBlock from "@/settings/SettingsBlock.vue";
import type { HomeState } from "@/settings/home";
import SettingsPage from "./SettingsPage.vue";
import Specimen from "./Specimen.vue";
import { homeAssistant } from "./sample";

type Edits = readonly (readonly [path: string, value: unknown])[];
const adapter = "adapter/homeassistant";
/** A home in which some sensors are chosen. */
const chosen: Edits = [
  [
    `${adapter}/device_measurement_entity_ids`,
    {
      "bat1-soc-factor": "sensor.battery_soc",
      "ev1-soc-factor": "sensor.car_battery_level",
      "living-temperature": "sensor.living_room_temperature",
      "roof-pv-power-w": "sensor.inverter_pv_power",
    },
  ],
  [`${adapter}/load_emr_entity_ids`, ["sensor.house_consumption", "sensor.old_meter"]],
  ["measurement/load_emr_keys", ["sensor.house_consumption", "node-red-garage"]],
  [`${adapter}/device_instruction_entity_ids`, ["sensor.eos_bat1", "sensor.eos_wallbox"]],
  [
    `${adapter}/solution_entity_ids`,
    ["sensor.eos_load_energy_wh", "sensor.eos_costs_amt", "sensor.eos_bat1_soc_factor"],
  ],
  [
    `${adapter}/config_entity_ids`,
    { "devices/batteries/bat1/min_soc_percentage": "number.battery_reserve" },
  ],
  [
    "measurement/channels",
    {
      "roof-pv-power-w": {
        quantity: "power",
        unit: "W",
        integration_method: "hold",
        max_gap_seconds: 900,
      },
    },
  ],
  ["pvforecast/adaptive/total_measurement_key", "roof-pv-power-w"],
  ["pvforecast/adaptive/total_learning_guard_key", "bat1-soc-factor"],
  ["pvforecast/adaptive/total_learning_guard_max", 0.95],
];

const sampleOf = (id: string) => homeAssistant.entities.find((item) => item.entity_id === id)!;
const doubts = {
  "a word where yes or no is needed": {
    entity: sampleOf("person.sample"),
    slot: { key: null, purpose: "presence" },
  },
  "readings that are not converted": {
    entity: { ...sampleOf("sensor.battery_power"), unit: "kW" },
    slot: { key: "battery", purpose: "power" },
  },
} as const;

const rows: Readonly<Record<string, { path: string; edits?: Edits; home?: HomeState }>> = {
  "sensor, also used elsewhere": { path: "pvforecast/adaptive/total_learning_guard_key" },
  "sensor with a word instead of a number": {
    path: "thermal/zones/living/presence_measurement_key",
  },
  "value of another program": {
    path: "devices/heat_sources/heatpump/electric_power_measurement_key",
  },
  "sensor, readings not converted": {
    path: "thermal/zones/living/room_temperature_measurement_key",
    edits: [
      [
        `${adapter}/device_measurement_entity_ids`,
        { "living-temperature": "sensor.battery_power" },
      ],
    ],
  },
  "Home Assistant does not answer": { path: "pvforecast/homeassistant/entity_id", home: "failed" },
  "no connection yet": { path: `${adapter}/load_emr_entity_ids`, home: "none" },
  meters: { path: `${adapter}/load_emr_entity_ids` },
  "all measured values": { path: `${adapter}/device_measurement_entity_ids` },
  "described readings": { path: "measurement/channels" },
  "instructions for devices": { path: `${adapter}/device_instruction_entity_ids` },
  "results of the plan": { path: `${adapter}/solution_entity_ids` },
  "all results sent": { path: "adapter/mqtt/solution_keys" },
  "chosen devices sent": {
    path: "adapter/mqtt/device_ids",
    edits: [["adapter/mqtt/device_ids", []]],
  },
  "settings from Home Assistant": { path: `${adapter}/config_entity_ids` },
  rooms: { path: "devices/heat_sources/heatpump/zone_ids" },
  "a battery": { path: "devices/inverters/inv1/battery_id" },
  "nothing to choose yet": { path: "thermal/zones/living/presence_area_id" },
  "type of device": { path: "devices/batteries/bat1/battery_profile" },
};
</script>

<template>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen
      v-for="({ path, edits, home }, title) in rows"
      :key="title"
      component="SettingRow"
      :title="title"
      :source="'picker ' + title"
      panel
    >
      <SettingsPage :edits="[...chosen, ...(edits ?? [])]" :target="path" :home="home"
        ><SettingRow :path="path.split('/')"
      /></SettingsPage>
    </Specimen>
    <Specimen
      v-for="(doubt, title) in doubts"
      :key="title"
      component="SensorDoubt"
      :title="title"
      panel
    >
      <SettingsPage><SensorDoubt v-bind="doubt" renewable /></SettingsPage>
    </Specimen>
    <Specimen component="SettingsBlock" title="sensors of a battery" source="picker device" panel>
      <SettingsPage
        :edits="chosen"
        target="adapter/homeassistant/device_measurement_entity_ids/bat1-soc-factor"
        ><SettingsBlock :block="{ kind: 'entries', path: ['devices', 'batteries'] }"
      /></SettingsPage>
    </Specimen>
  </div>
</template>
