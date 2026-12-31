<script setup lang="ts">
import { computed, shallowRef, useTemplateRef } from "vue";
import { useElementSize } from "@vueuse/core";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  FullScreenIcon,
  RotateLeft01Icon,
  RotateRight01Icon,
  ZoomInIcon,
  ZoomOutIcon,
  ArrowReloadHorizontalIcon,
  Location01Icon,
} from "@hugeicons/core-free-icons";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import type { RenderMode } from "@/domain/appearance";
import IconButton from "@/components/IconButton.vue";
import { Button } from "./ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "./ui/dialog";
import EquipmentPin from "./house/EquipmentPin.vue";
import SolarHome from "./SolarHome.vue";
import { layout } from "./house/layout";
import { drawingPosition, useOrbit } from "./house/orbit";
import type { HomeView } from "./house/view";
import type { Point } from "./house/parts";

const props = defineProps<{
  view: HomeView;
  mode: RenderMode;
  weatherFrame?: HTMLElement | null;
}>();
const { t } = useI18n();
const { num } = useFormat();
const { model, offline } = useHome();
const open = shallowRef(false);
const labels = shallowRef(false);
const trigger = useTemplateRef<InstanceType<typeof IconButton>>("trigger");
const scene = useTemplateRef("scene");
const { width, height } = useElementSize(scene);
const enlarged = useTemplateRef<InstanceType<typeof SolarHome>>("enlarged");
const orbiting = computed((): boolean => !!enlarged.value?.live);
const { pose, reset, change, zoom, events } = useOrbit(() => orbiting.value);
const plan = computed(() => layout(props.view));
const name = computed(() => t("settings.appearance.shapes." + plan.value.shape));
const gear = computed(() => {
  const p = plan.value;
  const slot = offline.value ? null : model.value.current;
  const power = (kw?: number | null) => (kw == null ? "" : num(kw) + "\u00a0kW");
  const solarPower = slot?.sources.solar === "measured" ? power(slot.solar) : "";
  const items: { label: string; at: Point; value: string }[] = [];
  function item(label: string, at: Point, value = "") {
    items.push({ label, at, value });
  }
  const [x, y, z] = p.balconyMount;
  if (p.roofSolar)
    item(
      t("settings.appearance.gear.solar"),
      [p.homeX + 1.4, p.shape === "house" ? 7.8 : (p.arrays[0]?.[1] ?? 6) + 0.4, 0],
      solarPower,
    );
  if (p.balconyPanels)
    item(t("ui.housePanel"), [p.homeX + x, y + 0.63, z - 1], p.roofSolar ? "" : solarPower);
  if (p.battery)
    item(
      t("settings.appearance.gear.battery"),
      [p.serviceX + 0.35, 1.12, p.serviceZ - (p.inverter ? 0.48 : 0)],
      [
        t("ui.houseBattery_" + p.batteryState),
        power(p.batteryPower),
        p.soc == null ? "" : num(p.soc, 0) + "\u00a0%",
      ]
        .filter(Boolean)
        .join(", "),
    );
  if (p.inverter)
    item(t("settings.appearance.gear.inverter"), [
      p.serviceX + 0.35,
      1.72,
      p.serviceZ + (p.battery ? 0.64 : 0),
    ]);
  if (p.pump)
    item(
      t("ui.houseHeatPump"),
      [p.pumpX, 1.04, p.pumpZ],
      offline.value ? "" : power(p.heatPower?.pump),
    );
  if (p.radiator)
    item(
      t("ui.houseRadiator"),
      [p.homeX + 1.65, 0.75, 3],
      offline.value ? "" : power(p.heatPower?.radiator),
    );
  p.cars.forEach((car, i) => {
    const device = model.value.devices.find(
      (d) => d.configured && d.kind === "vehicle" && d.id === car.vehicle_id,
    );
    const value = offline.value ? "" : power(p.vehiclePower?.[car.vehicle_id]);
    item(
      device?.name ?? t("settings.appearance.bodies." + car.body),
      [p.stalls[i], 1.32, p.carZ],
      value,
    );
  });
  return items;
});
const pins = computed(() => {
  const project = orbiting.value && enlarged.value?.project;
  const occupied: { x: number; y: number }[] = [];
  return gear.value.flatMap(({ at }, i) => {
    const [x, y] = project ? project(at) : drawingPosition(pose.value, at);
    if (x < 0 || y < 0 || x > 1 || y > 1) return [];
    const x0 = x * width.value,
      y0 = y * height.value;
    let left = x0,
      top = y0;
    for (let n = 0; n < 40; n++) {
      const radius = n ? 26 + Math.floor((n - 1) / 8) * 9 : 0;
      const angle = (n - 1) * Math.PI * 0.75;
      left = Math.max(12, Math.min(width.value - 12, x0 + radius * Math.cos(angle)));
      top = Math.max(12, Math.min(height.value - 12, y0 + radius * Math.sin(angle)));
      if (occupied.every((other) => Math.hypot(left - other.x, top - other.y) > 26)) break;
    }
    occupied.push({ x: left, y: top });
    return [{ number: i + 1, left: left + "px", top: top + "px", x0, y0 }];
  });
});
function show() {
  reset();
  labels.value = false;
  open.value = true;
}
function restore(event: Event) {
  event.preventDefault();
  trigger.value?.focus();
}
</script>

<template>
  <div class="home-art">
    <SolarHome
      v-bind="view"
      :class="{ 'size-full': weatherFrame }"
      :mode="mode"
      :weather-frame="weatherFrame"
      :paused="open"
    />
    <div class="absolute inset-0 flex justify-end">
      <IconButton
        ref="trigger"
        class="mt-2 mr-2"
        variant="secondary"
        size="icon-sm"
        aria-haspopup="dialog"
        :label="t('ui.inspectHome')"
        @click="show"
      >
        <span aria-hidden="true" class="absolute inset-0 cursor-zoom-in" />
        <HugeiconsIcon :icon="FullScreenIcon" :stroke-width="2" aria-hidden="true" />
      </IconButton>
    </div>
    <Dialog v-model:open="open">
      <DialogContent
        class="sm:max-w-5xl max-h-dvh overflow-y-auto"
        @close-auto-focus="restore"
        @open-auto-focus.prevent="scene?.focus({ preventScroll: true })"
      >
        <DialogHeader class="mr-8">
          <DialogTitle>{{ name }}</DialogTitle>
          <DialogDescription>{{ t(orbiting ? "ui.camera3d" : "ui.camera2d") }}</DialogDescription>
        </DialogHeader>
        <div class="stage rounded-lg" :class="{ 'home-dusk': view.night }">
          <div
            class="inspection"
            ref="scene"
            tabindex="0"
            role="group"
            :aria-label="t('ui.inspectHome')"
            v-on="events"
          >
            <SolarHome ref="enlarged" v-bind="view" :mode="mode" :pose="pose" />
            <template v-if="labels">
              <svg class="links" aria-hidden="true">
                <g v-for="pin in pins" :key="pin.number">
                  <line :x1="pin.x0" :y1="pin.y0" :x2="pin.left" :y2="pin.top" />
                  <circle :cx="pin.x0" :cy="pin.y0" r="2.5" />
                </g>
              </svg>
              <EquipmentPin
                v-for="pin in pins"
                :key="pin.number"
                class="marker"
                :number="pin.number"
                aria-hidden="true"
                :style="{ '--x': pin.left, '--y': pin.top }"
              />
            </template>
          </div>
        </div>
        <div class="flex flex-wrap justify-center gap-2">
          <IconButton
            v-if="orbiting"
            variant="secondary"
            size="icon"
            :label="t('ui.houseLeft')"
            @click="change(-0.09, 0)"
            ><HugeiconsIcon :icon="RotateLeft01Icon" :stroke-width="2" aria-hidden="true"
          /></IconButton>
          <IconButton
            variant="secondary"
            size="icon"
            :label="t('ui.houseZoomOut')"
            :disabled="pose.zoom <= 1"
            @click="zoom(0.8)"
            ><HugeiconsIcon :icon="ZoomOutIcon" :stroke-width="2" aria-hidden="true"
          /></IconButton>
          <IconButton variant="secondary" size="icon" :label="t('ui.houseReset')" @click="reset"
            ><HugeiconsIcon :icon="ArrowReloadHorizontalIcon" :stroke-width="2" aria-hidden="true"
          /></IconButton>
          <IconButton
            variant="secondary"
            size="icon"
            :label="t('ui.houseZoomIn')"
            :disabled="pose.zoom >= 4"
            @click="zoom(1.25)"
            ><HugeiconsIcon :icon="ZoomInIcon" :stroke-width="2" aria-hidden="true"
          /></IconButton>
          <IconButton
            v-if="orbiting"
            variant="secondary"
            size="icon"
            :label="t('ui.houseRight')"
            @click="change(0.09, 0)"
            ><HugeiconsIcon :icon="RotateRight01Icon" :stroke-width="2" aria-hidden="true"
          /></IconButton>
          <Button
            v-if="gear.length"
            :aria-pressed="labels"
            :variant="labels ? 'default' : 'secondary'"
            @click="labels = !labels"
            ><HugeiconsIcon :icon="Location01Icon" :stroke-width="2" aria-hidden="true" />{{
              t("ui.houseLabels")
            }}</Button
          >
        </div>
        <div v-if="labels">
          <dl class="facts rows grid gap-x-6 sm:grid-cols-2 lg:grid-cols-3">
            <div v-for="(device, index) in gear" :key="device.label + index">
              <dt class="flex items-center gap-2">
                <EquipmentPin :number="index + 1" />{{ device.label }}
              </dt>
              <dd>{{ device.value }}</dd>
            </div>
          </dl>
          <p v-if="gear.some((item) => item.value)" class="hint">{{ t("ui.houseSensors") }}</p>
        </div>
      </DialogContent>
    </Dialog>
  </div>
</template>
<style scoped>
.home-art {
  position: relative;
  min-width: 0;
}
.stage {
  background: radial-gradient(var(--surface-container), var(--surface));
}
.home-dusk {
  background: radial-gradient(
    color-mix(in oklab, var(--on-surface) 70%, var(--primary)),
    var(--on-surface)
  );
}
:global(.dark .home-dusk) {
  background: radial-gradient(var(--surface-container), var(--surface));
}
.inspection {
  position: relative;
  width: min(100%, 78dvh);
  margin-inline: auto;
  aspect-ratio: 5 / 4;
  overflow: hidden;
  touch-action: none;
  user-select: none;
  cursor: grab;
}
.inspection:active {
  cursor: grabbing;
}
.inspection:focus-visible {
  outline: 2px solid var(--ring);
  outline-offset: -2px;
}
.links {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  stroke: var(--primary);
  stroke-width: 2;
  fill: var(--surface);
  pointer-events: none;
  filter: drop-shadow(0 0 1px var(--surface));
}
.marker {
  position: absolute;
  left: var(--x);
  top: var(--y);
  transform: translate(-50%, -50%);
  pointer-events: none;
}
</style>
