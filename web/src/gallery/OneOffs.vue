<script setup lang="ts">
/** Elements that are no component yet, copied live from the pages that own them. */
import { computed, shallowRef, type Component } from "vue";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  AlertCircleIcon,
  Cancel01Icon,
  CloudOffIcon,
  LoaderCircleIcon,
  Settings01Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import ForecastPage from "@/components/ForecastPage.vue";
import Overview from "@/components/Overview.vue";
import System from "@/components/System.vue";
import CheckBox from "@/components/CheckBox.vue";
import Devices from "@/devices/Devices.vue";
import RunDialog from "@/devices/RunDialog.vue";
import Models from "@/models/Models.vue";
import { Button } from "@/components/ui/button";
import { useHome } from "@/state";
import Settings from "@/settings/Settings.vue";
import SetupWizard from "@/settings/SetupWizard.vue";
import Excerpt from "./Excerpt.vue";
import HomeState from "./HomeState.vue";
import { groups } from "./oneoffs";
import { config } from "./sample";

/** Attribute that makes the scoped styles of a component apply to markup written here. */
const scope = (component: Component) => (component as { __scopeId?: string }).__scopeId ?? "";
const run = scope(RunDialog);
const setup = scope(SetupWizard);

const { model } = useHome();
const only = (keep: (kind: string) => boolean) =>
  computed(() => ({ ...model.value, devices: model.value.devices.filter((d) => keep(d.kind)) }));
/** Pages that are rendered out of sight, only to copy from. */
const pages = [
  { name: "overview", page: Overview, changes: {} },
  { name: "devices", page: Devices, changes: {} },
  { name: "devices without plan", page: Devices, changes: { plan: shallowRef(null) } },
  {
    name: "devices without heat",
    page: Devices,
    changes: { model: only((kind) => kind !== "heat") },
  },
  { name: "devices empty", page: Devices, changes: { model: only(() => false) } },
  { name: "forecast page", page: ForecastPage, changes: {} },
  { name: "models page", page: Models, changes: {} },
  { name: "settings", page: Settings, changes: {} },
  { name: "system", page: System, changes: {} },
];
const zones = Object.keys(config.thermal?.zones ?? {});
</script>

<template>
  <div aria-hidden="true" inert class="invisible relative h-0 overflow-hidden">
    <div v-for="{ name, page, changes } in pages" :key="name" :data-source="name">
      <HomeState :changes="changes"><component :is="page" /></HomeState>
    </div>
  </div>

  <section v-for="group in groups" :key="group.title" class="grid gap-3">
    <div>
      <h3 class="text-lg font-semibold">{{ group.title }}</h3>
      <p class="muted">{{ group.look }}</p>
    </div>
    <div class="grid items-start gap-5 md:grid-cols-2">
      <div
        v-for="item in group.items"
        :key="item.name + item.file"
        class="grid min-w-0 gap-2"
        :data-oneoff="item.name"
      >
        <p class="text-caption text-muted-foreground wrap-anywhere">
          <b class="text-foreground">{{ item.name }}</b> · {{ item.file }}
          <template v-if="item.note"> · {{ item.note }}</template>
        </p>
        <div
          class="min-w-0 rounded-lg border border-dashed p-3"
          :class="{ feature: item.onFeature }"
        >
          <Excerpt :from="item.from" :select="item.select" />
        </div>
      </div>
    </div>
  </section>

  <section class="grid gap-3">
    <div>
      <h3 class="text-lg font-semibold">Written out</h3>
      <p class="muted">
        These only exist in an open dialog, in a finished setup or in the page frame. The markup is
        repeated here, the styles are the real ones.
      </p>
    </div>
    <div class="grid items-start gap-5 md:grid-cols-2">
      <div class="grid min-w-0 gap-2">
        <p class="text-caption text-muted-foreground">
          <b class="text-foreground">Planning dialog</b> · devices/RunDialog.vue · Heading, choices
          and progress.
        </p>
        <div data-form class="grid gap-4 rounded-lg border border-dashed p-3">
          <div :[run]="''" class="preview">
            <h3 :[run]="''">Planning size</h3>
            <dl class="facts rows">
              <div>
                <dt>Control slots</dt>
                <dd>96</dd>
              </div>
              <div>
                <dt>Tail slots</dt>
                <dd>48</dd>
              </div>
            </dl>
            <div class="callout">The tail adds about 20 s to each run.</div>
          </div>
          <fieldset :[run]="''" class="checks">
            <legend :[run]="''" class="legend">Rooms</legend>
            <label v-for="zone in zones" :key="zone" class="choice">
              <CheckBox :checked="zone === 'living'" />{{ zone }}
            </label>
          </fieldset>
          <p class="problem">The optimizer found no plan.</p>
          <p :[run]="''" class="hint summary">
            <HugeiconsIcon
              :[run]="''"
              :icon="LoaderCircleIcon"
              :stroke-width="2"
              aria-hidden="true"
              class="spin"
            />Planning… This can take a few minutes.
          </p>
        </div>
      </div>
      <div class="grid min-w-0 gap-2">
        <p class="text-caption text-muted-foreground">
          <b class="text-foreground">Page notices</b> · App.vue, content.css · Loading, running
          plan, no connection, failed action, setup and expired plan. The dot marks unsaved
          settings.
        </p>
        <div class="rounded-lg border border-dashed p-3">
          <div class="notice">
            <HugeiconsIcon
              :icon="LoaderCircleIcon"
              :stroke-width="2"
              aria-hidden="true"
              class="animate-spin"
            />Loading your home…
          </div>
          <div class="notice flex-wrap">
            <span>Planning or updating forecasts… <code>7c1f0a52</code></span>
            <Button variant="outline">I checked the result</Button>
          </div>
          <div class="notice warning">
            <HugeiconsIcon :icon="CloudOffIcon" :stroke-width="2" aria-hidden="true" />
            <span>No connection. <b>Last available data · 12:05</b></span>
            <Button variant="outline">Try again</Button>
          </div>
          <div class="notice warning">
            <HugeiconsIcon :icon="AlertCircleIcon" :stroke-width="2" aria-hidden="true" />
            <span>The value was refused.</span>
            <Button variant="ghost" size="icon" aria-label="Close">
              <HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />
            </Button>
          </div>
          <div class="notice">
            <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
            <span>Choose your data sources to get a first plan.</span>
            <Button>Set up</Button>
          </div>
          <div class="notice warning">
            <HugeiconsIcon :icon="AlertCircleIcon" :stroke-width="2" aria-hidden="true" />The plan
            has expired.
          </div>
          <div class="main-nav">
            <a class="active">Settings<i /></a><a>System</a>
          </div>
        </div>
      </div>
      <div class="grid min-w-0 gap-2">
        <p class="text-caption text-muted-foreground">
          <b class="text-foreground">Finished setup</b> · settings/SetupWizard.vue
        </p>
        <div class="rounded-lg border border-dashed p-3">
          <div :[setup]="''" class="done">
            <HugeiconsIcon :[setup]="''" :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />
            <div :[setup]="''">
              <h2 :[setup]="''">Setup complete</h2>
              <p class="muted">Wattwerk plans with your data from now on.</p>
            </div>
            <a :[setup]="''" class="link">To the overview</a>
          </div>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
/* The surface of the device card, for elements that inherit its colors. */
.feature {
  background: var(--feature);
  color: var(--on-feature);
}
/* The measured values below the copy. */
.feature > :deep(p) {
  color: inherit;
}
</style>
