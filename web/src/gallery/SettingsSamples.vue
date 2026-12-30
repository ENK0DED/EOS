<script setup lang="ts">
/** Settings rows, controls, parts and bars. */
import { onMounted, shallowRef, useTemplateRef } from "vue";
import type { Config } from "@/api";
import AppearancePanel from "@/settings/AppearancePanel.vue";
import BackupsPanel from "@/settings/BackupsPanel.vue";
import AllSettings from "@/settings/AllSettings.vue";
import SettingRow from "@/settings/SettingRow.vue";
import SettingsBlock from "@/settings/SettingsBlock.vue";
import SettingsNavigation from "@/settings/SettingsNavigation.vue";
import SettingsSaveBar from "@/settings/SettingsSaveBar.vue";
import LocationFinder from "@/settings/LocationFinder.vue";
import SetupTodo from "@/settings/SetupTodo.vue";
import SetupWizard from "@/settings/SetupWizard.vue";
import { setAt } from "@/settings/draft";
import defaults from "@/settings/fixtures/config-default.json";
import type { Path } from "@/settings/schema";
import { sections, type SectionId } from "@/settings/sections";
import type { HomeStore } from "@/state";
import HomeState from "./HomeState.vue";
import SettingsPage from "./SettingsPage.vue";
import Specimen from "./Specimen.vue";
import { clickAll, fill } from "./act";
import { config, homeAssistant, readiness } from "./sample";

const household = shallowRef(
  setAt(config, ["devices", "electric_vehicles", "ev2"], { device_id: "ev2", name: "Second car" }),
);
const updateHome = (path: Path, value: unknown) => {
  household.value = setAt(household.value, path, value);
};

const pump = "devices/heat_sources/heatpump/heat_pump";
const run = "devices/home_appliances/dishwasher";
/** One setting for every control, with an edit. */
const controls: Readonly<Record<string, readonly [path: string, edit: unknown]>> = {
  switch: ["prediction/keep_price_history", false],
  choice: ["general/config_save_mode", "MANUAL"],
  "several choices": ["adapter/provider", ["HomeAssistant", "NodeRED"]],
  "long choice": ["elecprice/provider", "ElecPriceTibber"],
  duration: ["ems/interval", 900],
  number: ["general/latitude", 48.1],
  power: ["devices/grid_connection/export_limit_w", 7000],
  text: ["general/timezone_override", "Europe/Vienna"],
  secret: ["load/vrm/token", "new-token"],
  ranking: ["prediction/weather_fallback_providers", ["BrightSky", "ClearOutside"]],
  "plain list": ["measurement/load_emr_keys", ["house", "garage"]],
  table: [
    "devices/inverters/inv1/profile_adjustment/dc_to_ac_efficiency_curve",
    [
      [0.1, 0.9],
      [1, 0.96],
    ],
  ],
};
const blocks = (id: SectionId) => sections.find((section) => section.id === id)!.blocks;
const groups = [
  { title: "source with its settings", blocks: blocks("prices").slice(0, 1) },
  {
    title: "devices by name",
    blocks: blocks("battery").slice(0, 1),
    // Opens the settings for experts.
    target: "devices/batteries/bat1/profile_adjustment/charge_efficiency",
  },
  { title: "sides of the roof", blocks: blocks("solar").slice(0, 1) },
  { title: "settings by level", blocks: blocks("planning").slice(0, 1) },
];
const bars = {
  "open changes": { pending: 3, problems: 0, refused: null },
  "problems to fix": {
    pending: 3,
    problems: 2,
    refused: null,
    first: { label: "Roof side 1: Tilt", to: "/gallery" },
  },
  "refused by the server": {
    pending: 1,
    problems: 0,
    refused: { path: "Interval", message: "must be at least 60" },
  },
  "saves by itself": { pending: 0, problems: 0, refused: null, automatic: true },
  "automatic save overdue": {
    pending: 0,
    problems: 0,
    refused: null,
    automatic: true,
    overdue: true,
  },
  "not saved": { pending: 0, problems: 0, refused: null },
};
const fresh = defaults as unknown as Config;
const planning = {
  ...config,
  ems: { ...config.ems, mode: "OPTIMIZATION" },
  weather: { ...config.weather, provider: "OpenMeteo" },
};
const edits = [
  { path: ["general", "latitude"], value: 51.2 },
  { path: ["elecprice", "provider"], value: "ElecPriceTibber" },
  { path: ["elecprice", "tibber", "access_token"], value: "new-token" },
];
const finder = useTemplateRef("finder");
onMounted(() => {
  void fill(finder.value, "input", "Muster").then(() => clickAll(finder.value, '[type="submit"]'));
});

const backups: Record<string, Partial<HomeStore>> = {
  "no backups": { read: async () => ({}) as never, saved: shallowRef(null) },
  "list not loaded, not saved": {
    read: () => Promise.reject(new Error("The server did not answer.")),
    saved: shallowRef(false),
  },
};
</script>

<template>
  <Specimen component="AppearancePanel" source="house preferences" title="home appearance" panel
    ><SettingsPage><AppearancePanel :draft="household" sample @update="updateHome" /></SettingsPage
  ></Specimen>
  <Specimen
    component="SettingRow"
    title="closed: saved, changed, refused, disabled"
    source="rows"
    panel
  >
    <div class="grid grid-cols-1 gap-x-8 md:grid-cols-2">
      <SettingsPage v-for="[path] in controls" :key="path"
        ><SettingRow :path="path.split('/')"
      /></SettingsPage>
    </div>
  </Specimen>
  <Specimen
    component="SettingRow"
    title="something missing inside, and decided by another setting"
    source="rows decided"
    panel
  >
    <div class="grid grid-cols-1 items-start gap-8 md:grid-cols-2">
      <SettingsPage :edits="[[pump, { preset: 'aira_12' }]]" :target="pump"
        ><SettingRow :path="pump.split('/')"
      /></SettingsPage>
      <SettingsPage
        :edits="[
          [`${run}/consumption_wh`, null],
          [`${run}/load_profile_power_w`, [2000, 200]],
        ]"
        :target="`${run}/consumption_wh`"
        ><SettingRow :path="`${run}/consumption_wh`.split('/')"
      /></SettingsPage>
    </div>
  </Specimen>
  <Specimen component="SettingRow" title="every control: saved, changed, refused, disabled" panel>
    <div class="grid grid-cols-1 gap-8">
      <div
        v-for="([path, edit], kind) in controls"
        :key="kind"
        class="grid grid-cols-1 items-start gap-5 md:grid-cols-2 xl:grid-cols-4"
        :data-source="'control ' + kind"
      >
        <SettingsPage :target="path"><SettingRow :path="path.split('/')" /></SettingsPage>
        <SettingsPage :target="path" :edits="[[path, edit]]"
          ><SettingRow :path="path.split('/')"
        /></SettingsPage>
        <SettingsPage :errors="{ [path]: 'Refused by the server.' }"
          ><SettingRow :path="path.split('/')"
        /></SettingsPage>
        <SettingsPage :target="path" disabled><SettingRow :path="path.split('/')" /></SettingsPage>
      </div>
    </div>
  </Specimen>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen
      v-for="group in groups"
      :key="group.title"
      component="SettingsBlock"
      :title="group.title"
      :source="'block ' + group.title.split(' ')[0]"
      panel
    >
      <SettingsPage :target="group.target"
        ><SettingsBlock v-for="block in group.blocks" :key="block.path.join('/')" :block="block"
      /></SettingsPage>
    </Specimen>
    <Specimen component="SettingsBlock" title="no devices yet" source="block empty" panel>
      <SettingsPage :base="setAt(config, ['devices', 'batteries'], {})"
        ><SettingsBlock :block="blocks('battery')[0]!"
      /></SettingsPage>
    </Specimen>
    <Specimen component="SettingsBlock" title="more devices than allowed" panel>
      <SettingsPage :base="setAt(config, ['devices', 'max_batteries'], 0)"
        ><SettingsBlock :block="blocks('battery')[0]!"
      /></SettingsPage>
    </Specimen>
    <Specimen component="AllSettings" source="all settings" panel>
      <SettingsPage
        ><div class="grid gap-4"><AllSettings :pending="[]" part="ems" /></div
      ></SettingsPage>
    </Specimen>
    <Specimen component="BackupsPanel" source="backups" panel
      ><BackupsPanel :pending="0"
    /></Specimen>
    <Specimen component="BackupsPanel" title="with open changes" panel>
      <BackupsPanel :pending="2" />
    </Specimen>
    <Specimen
      v-for="(changes, title) in backups"
      :key="title"
      component="BackupsPanel"
      :title="title"
      panel
    >
      <HomeState :changes="changes"><BackupsPanel :pending="0" /></HomeState>
    </Specimen>
    <Specimen component="SettingsNavigation" title="with open changes" source="navigation">
      <SettingsNavigation
        section="solar"
        :missing="new Set(['setup', 'battery'])"
        :counts="{ solar: 2, prices: 1 }"
      />
    </Specimen>
  </div>
  <Specimen
    v-for="(bar, title) in bars"
    :key="title"
    component="SettingsSaveBar"
    :title="title"
    :source="'bar ' + title"
  >
    <!-- Keeps the fixed bar inside its sample. -->
    <div class="relative h-32 overflow-hidden contain-layout sm:h-20">
      <SettingsSaveBar :automatic="false" :save-interval="60" :disabled="false" v-bind="bar" />
    </div>
  </Specimen>
  <Specimen component="SetupWizard" title="suggestions of Home Assistant" source="wizard" panel>
    <SettingsPage :base="fresh"
      ><SetupWizard :config="fresh" :home="homeAssistant" home-state="ready"
    /></SettingsPage>
  </Specimen>
  <Specimen component="SetupWizard" title="asking Home Assistant" panel>
    <SettingsPage :base="fresh"><SetupWizard :config="fresh" home-state="loading" /></SettingsPage>
  </Specimen>
  <Specimen component="SetupWizard" title="Home Assistant does not answer" panel>
    <SettingsPage :base="fresh"><SetupWizard :config="fresh" home-state="failed" /></SettingsPage>
  </Specimen>
  <Specimen component="SetupWizard" title="a step with the readiness of the server" panel>
    <SettingsPage :base="fresh"
      ><SetupWizard :config="fresh" :readiness="readiness" start="location"
    /></SettingsPage>
  </Specimen>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen component="LocationFinder" source="finder" panel>
      <div ref="finder"><LocationFinder home-assistant /></div>
    </Specimen>
    <Specimen component="LocationFinder" title="without Home Assistant, disabled" panel>
      <LocationFinder disabled />
    </Specimen>
    <Specimen component="SetupTodo" title="every area, with links" source="todo" panel>
      <SettingsPage
        ><div class="grid gap-3">
          <SetupTodo :readiness="readiness" :areas="Object.keys(readiness.areas)" linked /></div
      ></SettingsPage>
    </Specimen>
  </div>
  <Specimen component="SetupWizard" title="last step, edits to save" panel>
    <SettingsPage :base="fresh"
      ><SetupWizard :config="fresh" :pending="edits" start="finish"
    /></SettingsPage>
  </Specimen>
  <Specimen component="SetupWizard" title="last step after a failed check" panel>
    <SettingsPage :base="config"
      ><SetupWizard :config="config" readiness="failed" saved start="finish"
    /></SettingsPage>
  </Specimen>
  <Specimen component="SetupWizard" title="last step, all saved" panel>
    <SettingsPage :base="planning"
      ><SetupWizard :config="planning" saved start="finish"
    /></SettingsPage>
  </Specimen>
</template>
