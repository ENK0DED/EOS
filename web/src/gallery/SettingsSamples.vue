<script setup lang="ts">
/** Settings fields, blocks and bars. */
import { computed, onMounted, provide, shallowRef, useTemplateRef } from "vue";
import AppearancePanel from "@/settings/AppearancePanel.vue";
import BackupsPanel from "@/settings/BackupsPanel.vue";
import SettingsBlock from "@/settings/SettingsBlock.vue";
import SettingsField from "@/settings/SettingsField.vue";
import SettingsNavigation from "@/settings/SettingsNavigation.vue";
import SettingsSaveBar from "@/settings/SettingsSaveBar.vue";
import LocationFinder from "@/settings/LocationFinder.vue";
import SetupTodo from "@/settings/SetupTodo.vue";
import WeatherFallbacks from "@/settings/WeatherFallbacks.vue";
import SetupWizard from "@/settings/SetupWizard.vue";
import { createJsonDrafts, jsonDraftKey } from "@/settings/editor";
import { getAt, setAt } from "@/settings/draft";
import { nodeAt, type Path } from "@/settings/schema";
import { sections, type SectionId } from "@/settings/sections";
import type { HomeStore } from "@/state";
import HomeState from "./HomeState.vue";
import Specimen from "./Specimen.vue";
import { clickAll, fill } from "./act";
import { config, readiness } from "./sample";

const windows = ["devices", "home_appliances", "dishwasher", "time_windows"];
const jsonDrafts = createJsonDrafts();
provide(jsonDraftKey, jsonDrafts);
provide(
  "weatherProvider",
  computed(() => "OpenMeteo"),
);

const draft = shallowRef(config);
const household = shallowRef(
  setAt(config, ["devices", "electric_vehicles", "ev2"], { device_id: "ev2", name: "Second car" }),
);
const updateHome = (path: Path, value: unknown) => {
  household.value = setAt(household.value, path, value);
};
const update = (path: Path, value: unknown) => (draft.value = setAt(draft.value, path, value));
const at = (path: Path) => ({
  path,
  node: nodeAt(path)!,
  value: getAt(draft.value, path),
  base: getAt(config, path),
});

interface Sample {
  path: Path;
  options?: readonly string[];
  changed: unknown;
}
/** One setting of every kind. */
const kinds: Record<string, Sample> = {
  boolean: { path: ["prediction", "keep_price_history"], changed: false },
  enum: { path: ["general", "config_save_mode"], changed: "MANUAL" },
  choices: {
    path: ["adapter", "provider"],
    options: ["HomeAssistant", "NodeRED"],
    changed: ["HomeAssistant", "NodeRED"],
  },
  integer: { path: ["prediction", "hours"], changed: 72 },
  number: { path: ["general", "latitude"], changed: 48.1 },
  string: { path: ["general", "timezone_override"], changed: "Europe/Vienna" },
  "date and time": {
    path: ["devices", "home_appliances", "dishwasher", "earliest_start_datetime"],
    changed: "2026-09-16T18:00:00+02:00",
  },
  secret: { path: ["load", "vrm", "token"], changed: "new-token" },
  json: { path: windows, changed: { windows: [] } },
};

const blocks = (id: SectionId) => sections.find((section) => section.id === id)!.blocks;
const battery = ["devices", "batteries"];
const groups = [
  { title: "provider with its settings, list of entries", blocks: blocks("solar") },
  { title: "fields with a ranked list", blocks: blocks("weather").slice(1) },
  { title: "entries by name", blocks: blocks("devices").slice(0, 1) },
];
const bars = {
  "open changes": { pending: 3, problems: 0, refused: null },
  "problems to fix": { pending: 3, problems: 2, refused: null },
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
const fresh = { ...config, pvforecast: {}, load: {}, elecprice: {} };
const accept = async () => true;
const short = { ...config, prediction: { ...config.prediction, hours: 12 } };
const lastStep = useTemplateRef("lastStep");
const result = useTemplateRef("result");
const peakPower = ["pvforecast", "planes", "0", "peakpower"];
const finder = useTemplateRef("finder");
const modules = useTemplateRef("modules");
onMounted(() => {
  void clickAll(lastStep.value, ".steps li:last-child button");
  void clickAll(result.value, ".steps li:last-child button", ".actions button:last-child");
  void clickAll(modules.value, "button[aria-expanded]");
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
    ><AppearancePanel :draft="household" sample @update="updateHome"
  /></Specimen>
  <Specimen
    component="SettingsField"
    title="every kind: unchanged, changed, refused, disabled"
    panel
  >
    <div class="grid grid-cols-1 gap-8">
      <div
        v-for="({ path, options, changed }, kind) in kinds"
        :key="kind"
        class="grid grid-cols-1 items-start gap-5 md:grid-cols-2 xl:grid-cols-4"
        :data-source="'field ' + kind"
      >
        <SettingsField v-bind="at(path)" :options="options" @update="update" />
        <SettingsField v-bind="{ ...at(path), value: changed }" :options="options" />
        <SettingsField
          v-bind="at(path)"
          :options="options"
          :errors="{ [path.join('/')]: 'Refused by the server.' }"
        />
        <SettingsField v-bind="at(path)" :options="options" disabled />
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
      <SettingsBlock
        v-for="block in group.blocks"
        :key="JSON.stringify(block)"
        :block="block"
        :draft="draft"
        :base="config"
        :errors="{}"
        @update="update"
      />
    </Specimen>
    <Specimen component="SettingsField" title="empty entries" source="empty entries" panel>
      <SettingsField :node="nodeAt(battery)!" :path="battery" :value="{}" :base="{}" />
    </Specimen>
    <Specimen component="SettingsField" title="object with computed values" source="object" panel>
      <SettingsField v-bind="at(['optimization'])" @update="update" />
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
    <Specimen component="SettingsField" title="list of plain values" source="plain list" panel>
      <SettingsField v-bind="at(['measurement', 'load_emr_keys'])" @update="update" />
    </Specimen>
    <Specimen component="WeatherFallbacks" title="nothing chosen" panel>
      <WeatherFallbacks
        :providers="[]"
        :options="['OpenMeteo', 'BrightSky', 'ClearOutside']"
        :disabled="false"
      />
    </Specimen>
    <Specimen component="SettingsNavigation" title="with open changes" source="navigation">
      <SettingsNavigation section="solar" setup-needed :counts="{ solar: 2, prices: 1 }" />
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
  <Specimen component="SetupWizard" title="providers missing" source="wizard" panel>
    <SetupWizard
      :config="fresh"
      :draft="fresh"
      :base="fresh"
      :errors="{}"
      :apply="accept"
      :finish="accept"
    />
  </Specimen>
  <Specimen component="SetupWizard" title="with the readiness of the server" panel>
    <SetupWizard
      :config="fresh"
      :draft="fresh"
      :base="fresh"
      :errors="{}"
      :readiness="readiness"
      :apply="accept"
      :finish="accept"
    />
  </Specimen>
  <Specimen component="SetupWizard" title="readiness not known, edits open elsewhere" panel>
    <SetupWizard
      :config="config"
      :draft="config"
      :base="config"
      :pending="[{ path: ['load', 'vrm', 'token'] }]"
      :errors="{}"
      readiness="failed"
      :apply="accept"
      :finish="accept"
    />
  </Specimen>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen component="LocationFinder" source="finder" panel>
      <div ref="finder"><LocationFinder home-assistant /></div>
    </Specimen>
    <Specimen component="LocationFinder" title="without Home Assistant, disabled" panel>
      <LocationFinder disabled />
    </Specimen>
    <Specimen component="SetupTodo" title="every area, with links" source="todo" panel>
      <div class="grid gap-3">
        <SetupTodo :readiness="readiness" :areas="Object.keys(readiness.areas)" linked />
      </div>
    </Specimen>
    <Specimen component="PeakPower" title="below its field" source="modules" panel>
      <div ref="modules">
        <SettingsField :path="peakPower" :node="nodeAt(peakPower)!" :value="5" :base="5" />
      </div>
    </Specimen>
  </div>
  <Specimen component="SetupWizard" title="result after a failed check" panel>
    <div ref="result">
      <SetupWizard
        :config="short"
        :draft="short"
        :base="short"
        :errors="{}"
        readiness="failed"
        :apply="accept"
        :finish="accept"
      />
    </div>
  </Specimen>
  <Specimen component="SetupWizard" title="last step, nothing missing" panel>
    <div ref="lastStep">
      <SetupWizard
        :config="config"
        :draft="config"
        :base="config"
        :errors="{}"
        :apply="accept"
        :finish="accept"
      />
    </div>
  </Specimen>
</template>
