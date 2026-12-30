<script setup lang="ts">
/** Sources, the electricity contract, the roof and the devices of the settings pages. */
import { onMounted, useTemplateRef } from "vue";
import NumberField from "@/settings/NumberField.vue";
import AnswerCards from "@/settings/AnswerCards.vue";
import SettingField from "@/settings/SettingField.vue";
import SettingsBlock from "@/settings/SettingsBlock.vue";
import SourceCard from "@/settings/SourceCard.vue";
import { panels, type Block } from "@/settings/sections";
import { sourcesOf } from "@/settings/sources";
import SettingsPage from "./SettingsPage.vue";
import Specimen from "./Specimen.vue";
import { clickAll, fill } from "./act";
import { config } from "./sample";

type Edits = readonly (readonly [path: string, value: unknown])[];
const provider = (area: string): Block => ({ kind: "provider", path: [area] });
const entries = (path: string): Block => ({ kind: "entries", path: path.split("/") });
const roof: Block = { kind: "planes", path: ["pvforecast", "planes"] };
const windows = (value: number) => [{ start_time: "00:00", end_time: "00:00", value }];
const dayAndNight = [
  { start_time: "06:00", end_time: "22:00", value: 0.34 },
  { start_time: "22:00", end_time: "06:00", value: 0.26 },
];
const sensors = "adapter/homeassistant/device_measurement_entity_ids";
const price = "elecprice/elecpricefixed/elecprice_marketprice_amt_kwh/windows";
const fees = "elecfee/elecfeefixed/consumption_amt_kwh/windows";
const percent = "elecfee/elecfeefixed/consumption_percent_amt/windows";
const noPanels = (hours: number): Edits => [
  ["pvforecast/provider", "PVForecastImport"],
  [
    "pvforecast/pvforecastimport/import_json",
    JSON.stringify({ pvforecast_ac_power: Array.from({ length: hours }, () => 0) }),
  ],
];
const sides = [
  {
    name: "South roof",
    surface_azimuth: 180,
    surface_tilt: 30,
    peakpower: 5.4,
    inverter_paco: 5000,
  },
  { name: null, surface_azimuth: 90, surface_tilt: 35, peakpower: 3.6, inverter_paco: null },
];

const samples: readonly {
  title: string;
  block: Block;
  edits?: Edits;
  target?: string;
  errors?: Record<string, string>;
  disabled?: boolean;
}[] = [
  {
    title: "fixed price",
    block: provider("elecprice"),
    edits: [
      ["elecprice/provider", "ElecPriceFixed"],
      [price, windows(0.32)],
    ],
    target: price,
  },
  {
    title: "day and night price",
    block: provider("elecprice"),
    edits: [
      ["elecprice/provider", "ElecPriceFixed"],
      [price, dayAndNight],
    ],
    target: price,
  },
  {
    title: "Tibber, fees count twice",
    block: provider("elecprice"),
    edits: [
      ["elecprice/provider", "ElecPriceTibber"],
      ["elecfee/provider", "ElecFeeFixed"],
      [fees, windows(0.15)],
    ],
  },
  {
    title: "fees of a dynamic tariff",
    block: provider("elecfee"),
    edits: [
      ["elecprice/provider", "ElecPriceEnergyCharts"],
      ["elecfee/provider", "ElecFeeFixed"],
      [fees, dayAndNight],
      [percent, windows(19)],
    ],
  },
  { title: "own data", block: provider("elecprice") },
  { title: "feed-in payment", block: provider("feedintariff") },
  { title: "several connections", block: provider("adapter"), disabled: true },
  { title: "source refused", block: provider("load"), errors: { "load/provider": "Not known." } },
  { title: "solar panels, no answer yet", block: panels, edits: [["pvforecast/provider", null]] },
  { title: "no solar panels", block: panels, edits: noPanels(48) },
  { title: "zeros end too early", block: panels, edits: noPanels(24) },
  {
    title: "roof with two sides",
    block: roof,
    edits: [
      ["pvforecast/provider", "PVForecastAkkudoktor"],
      ["pvforecast/planes", sides],
    ],
    target: "pvforecast/planes/0/peakpower",
  },
  {
    title: "roof not used, a new side",
    block: roof,
    edits: [
      ["pvforecast/provider", "PVForecastVrm"],
      ["pvforecast/planes", [{ surface_azimuth: null, surface_tilt: null, peakpower: null }]],
    ],
  },
  {
    title: "new battery without an inverter",
    block: entries("devices/batteries"),
    edits: [
      ["devices/batteries", { basement: { device_id: "basement" } }],
      ["eosdash/plan/device_alias/basement", "Basement battery"],
    ],
  },
  {
    title: "battery, fine tuning open",
    block: entries("devices/batteries"),
    target: "devices/batteries/bat1/profile_adjustment/full_charge_interval_days",
  },
  { title: "no area yet", block: entries("presence/zones") },
];

const chooser = useTemplateRef("chooser");
const naming = useTemplateRef("naming");
const modules = useTemplateRef("modules");
onMounted(() => {
  void clickAll(chooser.value, "[aria-controls]");
  void clickAll(naming.value, "[aria-expanded]", ".block > div:last-child button").then(() =>
    fill(naming.value, "form input", "Garage"),
  );
  void clickAll(modules.value, '[role="radio"]:last-child');
});
</script>

<template>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen
      v-for="{ title, block, edits, target, errors, disabled } in samples"
      :key="title"
      component="SettingsBlock"
      :title="title"
      :source="'part ' + title"
      panel
    >
      <SettingsPage :edits="edits" :target="target" :errors="errors" :disabled="disabled"
        ><SettingsBlock :block="block"
      /></SettingsPage>
    </Specimen>
    <Specimen component="SettingsBlock" title="choosing a source" source="part chooser" panel>
      <div ref="chooser">
        <SettingsPage :edits="[['pvforecast/provider', 'PVForecastFuture']]"
          ><SettingsBlock :block="provider('pvforecast')"
        /></SettingsPage>
      </div>
    </Specimen>
    <Specimen component="SettingsBlock" title="renaming and adding" source="part naming" panel>
      <div ref="naming">
        <SettingsPage><SettingsBlock :block="entries('devices/inverters')" /></SettingsPage>
      </div>
    </Specimen>
    <Specimen component="SourceCard" title="recommended" source="source card">
      <SourceCard :source="sourcesOf(config, 'weather')[0]!" />
    </Specimen>
    <Specimen component="SettingField" title="power by the number of panels" panel>
      <div ref="modules">
        <SettingsPage :edits="[['pvforecast/planes', sides]]"
          ><SettingField :path="['pvforecast', 'planes', '0', 'peakpower']"
        /></SettingsPage>
      </div>
    </Specimen>
    <Specimen component="SettingField" title="plain values by key" source="plain map" panel>
      <SettingsPage :edits="[[sensors, { 'bat1-soc-factor': 'sensor.battery_charge' }]]"
        ><SettingField :path="sensors.split('/')"
      /></SettingsPage>
    </Specimen>
    <Specimen component="AnswerCards" title="open, disabled" panel>
      <AnswerCards
        question="Do you have a car?"
        :answers="[
          { value: 'yes', label: 'Yes', help: 'One that charges at home.' },
          { value: 'no', label: 'No' },
        ]"
        :value="null"
        disabled
      />
    </Specimen>
    <Specimen component="NumberField" title="with a problem" panel>
      <NumberField label="Power of one panel" unit="Wp" :value="3000" problem="At most 2000." />
    </Specimen>
  </div>
</template>
