<script setup lang="ts">
/** Elements that are no component yet, copied live from the pages that own them. */
import { computed, shallowRef, type Component } from "vue";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  AlertCircleIcon,
  Cancel01Icon,
  CloudOffIcon,
  LoaderCircleIcon,
  RefreshCwIcon,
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
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import IconButton from "@/components/IconButton.vue";
import { useHome } from "@/state";
import Settings from "@/settings/Settings.vue";
import Excerpt from "./Excerpt.vue";
import HomeState from "./HomeState.vue";
import { groups } from "./oneoffs";
import { config } from "./sample";

/** Attribute that makes the scoped styles of a component apply to markup written here. */
const scope = (component: Component) => (component as { __scopeId?: string }).__scopeId ?? "";
const run = scope(RunDialog);

const { model } = useHome();
const only = (keep: (kind: string) => boolean) =>
  computed(() => ({ ...model.value, devices: model.value.devices.filter((d) => keep(d.kind)) }));
/** Pages that are rendered out of sight, only to copy from. */
const pages = [
  { name: "overview", page: Overview, changes: {} },
  { name: "devices", page: Devices, changes: {} },
  { name: "devices without plan", page: Devices, changes: { plan: shallowRef(null) } },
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
      <h3 class="font-semibold">{{ group.title }}</h3>
      <p class="muted">{{ group.look }}</p>
    </div>
    <div class="grid items-start gap-5 md:grid-cols-2">
      <div
        v-for="item in group.items"
        :key="item.name + item.file"
        class="grid min-w-0 gap-2"
        :data-oneoff="item.name"
      >
        <p class="text-sm text-on-surface-variant wrap-anywhere">
          <b class="text-on-surface">{{ item.name }}</b>, {{ item.file }}
          <template v-if="item.note">. {{ item.note }}</template>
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
      <h3 class="font-semibold">Written out</h3>
      <p class="muted">
        These only exist in an open dialog or in the page frame. The markup is repeated here, the
        styles are the real ones.
      </p>
    </div>
    <div class="grid items-start gap-5 md:grid-cols-2">
      <div class="grid min-w-0 gap-2">
        <p class="text-sm text-on-surface-variant">
          <b class="text-on-surface">Planning dialog</b>, devices/RunDialog.vue. Heading, choices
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
            <div class="callout">The plan leaves out Heat pump.</div>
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
        <p class="text-sm text-on-surface-variant">
          <b class="text-on-surface">Page notices</b>, App.vue, content.css. Running plan, no
          connection, failed action, setup and expired plan. The dot and the badge mark unsaved
          settings. The last one shows a page while its data is on the way.
        </p>
        <div class="rounded-lg border border-dashed p-3">
          <div class="notice flex-wrap">
            <span>Planning or updating forecasts… <code>7c1f0a52</code></span>
            <Button variant="secondary"
              ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />I checked
              the result</Button
            >
          </div>
          <div class="notice warning">
            <HugeiconsIcon :icon="CloudOffIcon" :stroke-width="2" aria-hidden="true" />
            <span>No connection. <b>Last available data (12:05)</b></span>
            <Button variant="secondary"
              ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />Try
              again</Button
            >
          </div>
          <div class="notice warning">
            <HugeiconsIcon :icon="AlertCircleIcon" :stroke-width="2" aria-hidden="true" />
            <span>The value was refused.</span>
            <IconButton label="Close">
              <HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />
            </IconButton>
          </div>
          <div class="notice">
            <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
            <span>Choose your data sources to get a first plan.</span>
            <Button
              ><HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />Set
              up</Button
            >
          </div>
          <div class="notice warning">
            <HugeiconsIcon :icon="AlertCircleIcon" :stroke-width="2" aria-hidden="true" />The plan
            has expired.
          </div>
          <div class="main-nav">
            <a class="active"
              ><span class="icon"
                ><HugeiconsIcon :icon="Settings01Icon" :stroke-width="2.75" aria-hidden="true" /><i
                  class="unsaved" /></span
              >Settings<span class="word"><Badge variant="secondary">Not saved</Badge></span></a
            ><a>Devices</a>
          </div>
          <div class="page-skeleton mt-3 max-h-40 overflow-hidden"><i /><i /></div>
          <div class="list-skeleton mt-3"><i /><i /></div>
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
