<script setup lang="ts">
import { computed, useTemplateRef } from "vue";
import { useElementSize } from "@vueuse/core";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  BatteryCharging01Icon,
  Home01Icon,
  Sun03Icon,
  ElectricTower01Icon,
  CarFrontIcon,
  HeaterIcon,
} from "@hugeicons/core-free-icons";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import { useIllustration, useRendering } from "./house/view";
import HomeInspector from "./HomeInspector.vue";
const { t } = useI18n();
const props = defineProps<{ sample?: boolean }>();
const { model, now, offline } = useHome();
const view = useIllustration(undefined, props.sample);
const mode = useRendering();
const { num, time } = useFormat();
const current = computed(() => model.value.current);
const grid = computed(() =>
  current.value?.sources.grid === "partialMeasurement" ? null : current.value?.grid,
);
const gridState = computed(() => {
  if (current.value?.sources.grid === "partialMeasurement") return "partialMeasurement";
  if (grid.value == null) return "noData";
  if (grid.value > 0) return "importing";
  if (grid.value === 0) return "balanced";
  return current.value?.solar && current.value.sources.solar !== "partialMeasurement"
    ? "surplus"
    : "exporting";
});
const storage = computed(() =>
  current.value?.sources.battery === "partialMeasurement" ? null : current.value?.battery,
);
const has = (kind: string) => model.value.devices.some((d) => d.configured && d.kind === kind);
const scene = useTemplateRef("scene");
const { width, height } = useElementSize(scene);
const icons = {
  solar: Sun03Icon,
  load: Home01Icon,
  grid: ElectricTower01Icon,
  battery: BatteryCharging01Icon,
  vehicle: CarFrontIcon,
  heat: HeaterIcon,
};
type Node = keyof typeof icons;
/** How much larger than usual the browser shows text. The picture grows with it and is measured. */
const textSize = computed(() =>
  height.value ? Number.parseFloat(getComputedStyle(document.documentElement).fontSize) / 16 : 1,
);
const compact = computed(() => width.value < 445 * textSize.value);
const nodes = computed(() => {
  const left: Node[] = [...(model.value.solarConfigured ? ["solar" as const] : []), "grid"];
  const right: Node[] = ["load"];
  if (has("battery")) right.push("battery");
  if (has("vehicle")) left.splice(left.length - 1, 0, "vehicle");
  if (has("heat")) right.splice(1, 0, "heat");
  const w = width.value,
    h = height.value;
  const rows = compact.value ? [...left, ...right] : [];
  const groups = compact.value
    ? [rows.filter((_, i) => i % 2 === 0), rows.filter((_, i) => i % 2 === 1)]
    : [left, right];
  return groups.flatMap((group, side) =>
    group.map((key, i) => {
      const value = current.value?.[key];
      const fraction = (i + 0.5) / group.length;
      const inset = textSize.value * (compact.value ? 45 : 60);
      const x = compact.value ? w * fraction : side ? w - inset : inset;
      const y = compact.value ? (side ? h - inset : inset) : h * fraction;
      const destX = w / 2 + (x - w / 2) * 0.22;
      const destY = h / 2 + (y - h / 2) * 0.22;
      const path = compact.value
        ? "M" + x + " " + y + " Q" + x + " " + destY + " " + destX + " " + destY
        : "M" +
          x +
          " " +
          y +
          " C" +
          (x + destX) / 2 +
          " " +
          y +
          " " +
          (x + destX) / 2 +
          " " +
          destY +
          " " +
          destX +
          " " +
          destY;
      const towardHouse = key === "solar" || key === "grid";
      const reverse = towardHouse ? (value ?? 0) < 0 : (value ?? 0) > 0;
      const partial = current.value?.sources[key] === "partialMeasurement";
      const label =
        key === "grid" && value && !partial ? (value < 0 ? "exporting" : "importing") : key;
      return {
        key,
        value,
        x,
        y,
        path,
        reverse,
        label,
        partial,
        source: current.value?.sources[key],
      };
    }),
  );
});
const source = computed(() => {
  const sources = new Set(
    nodes.value
      .filter((n) => n.value != null)
      .map((n) => n.source)
      .filter(Boolean),
  );
  return sources.size > 1 ? "mixed" : ([...sources][0] ?? "noData");
});
</script>
<template>
  <section class="panel flow">
    <div class="line min-h-9 pointer-coarse:min-h-11">
      <h2>{{ t("ui.flow") }}</h2>
      <span class="flow-note" :class="(grid ?? 0) > 0 ? 'hint' : 'status'">
        <i v-if="grid != null" />{{ t("ui." + gridState) }}
      </span>
    </div>
    <div ref="scene" class="scene" :class="{ compact, many: nodes.length > 4 }">
      <svg class="paths" aria-hidden="true">
        <g
          v-for="node in nodes"
          :key="node.key"
          :class="[node.label, { still: !node.value || node.partial }]"
        >
          <path :d="node.path" stroke="var(--surface)" stroke-width="5" />
          <path :d="node.path" stroke="currentColor" stroke-width="2.5" />
          <path
            v-if="node.value && !node.partial && !offline"
            :d="node.path"
            class="pulse"
            :class="{ reverse: node.reverse }"
            stroke="var(--pulse)"
            stroke-width="2.5"
            stroke-dasharray="4 28"
          />
        </g>
      </svg>
      <HomeInspector :view="view" :mode="sample ? 'static' : mode" :weather-frame="scene" />
      <div
        v-for="node in nodes"
        :key="node.key"
        :class="['reading', node.label]"
        :style="{ left: node.x + 'px', top: node.y + 'px' }"
      >
        <span
          ><HugeiconsIcon :icon="icons[node.key]" :stroke-width="2" aria-hidden="true" />{{
            t("ui." + node.label)
          }}</span
        >
        <b>{{ node.value == null ? "–" : num(Math.abs(node.value)) }} <small>kW</small></b>
        <small>{{ t("ui." + (node.source ?? "noData")) }}</small>
      </div>
    </div>
    <div v-if="has('battery')" class="charge-level">
      <HugeiconsIcon :icon="BatteryCharging01Icon" :stroke-width="2" aria-hidden="true" />{{
        t(
          "ui." +
            (storage == null
              ? "battery"
              : storage > 0
                ? "charging"
                : storage < 0
                  ? "discharging"
                  : "idle"),
        )
      }}
      <div><i :style="{ width: Math.min(100, Math.max(0, current?.soc ?? 0)) + '%' }" /></div>
      <strong>{{ num(current?.soc, 0) }} %</strong>
      <small v-if="current?.sources.soc" class="hint font-normal">{{
        t("ui." + current.sources.soc)
      }}</small>
    </div>
    <p class="hint origin">
      {{
        current
          ? t("ui.modeSpan", {
              mode: t("ui." + source),
              start: time(current.start),
              end: time(current.end),
            })
          : [t("ui." + source), time(now)].join(", ")
      }}
    </p>
  </section>
</template>
<style scoped>
.flow {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background:
    radial-gradient(ellipse at 50% 56%, var(--surface-container), transparent 74%), var(--surface);
}
.flow-note,
.charge-level {
  display: flex;
  align-items: center;
  gap: 8px;
}
.charge-level {
  font-size: 0.875rem;
  font-weight: 600;
}
.flow-note i {
  width: 7px;
  height: 7px;
  background: currentColor;
  border-radius: 50%;
}
.scene {
  position: relative;
  /* The readings grow with the text size of the browser and need the room above each other. */
  --more-text: calc(14 * max(0px, 1rem - 16px));
  flex: 1;
  min-height: calc(294px + var(--more-text));
  margin: 0 -4px;
  isolation: isolate;
  overflow: clip;
  overflow-clip-margin: 6px;
}
.scene:before {
  content: "";
  position: absolute;
  inset: 0;
  background: radial-gradient(var(--outline-variant) 0.9px, transparent 1px) center/16px 16px;
  mask-image: radial-gradient(ellipse, oklch(0 0 0) 30%, transparent 79%);
  z-index: -1;
}
.scene > .home-art {
  position: absolute;
  width: min(60%, 100% - 15.25rem);
  height: 100%;
  inset-inline: 0;
  margin-inline: auto;
  filter: drop-shadow(0 10px 10px oklch(0.306 0.076 262 / 0.09));
}
.paths {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  fill: none;
  stroke-linecap: round;
}
.pulse {
  animation: move 2s linear infinite;
}
@keyframes move {
  to {
    stroke-dashoffset: -32;
  }
}
.scene {
  max-height: calc(410px + var(--more-text));
  margin-block: auto;
}
.scene.many {
  min-height: calc(348px + var(--more-text));
}
.scene.compact {
  min-height: calc(342px + var(--more-text));
}
.compact .home-art {
  width: 76%;
  height: calc(100% - 10.5rem);
  top: 5.25rem;
}
.solar {
  --tone: var(--sun);
}
.load {
  --tone: var(--usage);
}
.battery,
.vehicle,
.exporting {
  --tone: var(--success);
}
.heat {
  --tone: var(--heat);
}
.importing,
.reading.grid {
  --tone: var(--tariff);
}
.paths g,
.reading svg {
  color: var(--tone);
}
.paths .still {
  color: var(--outline-variant);
}
.pulse.reverse {
  animation-direction: reverse;
}
.reading {
  position: absolute;
  transform: translate(-50%, -50%);
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 4px;
  font-size: 0.875rem;
  font-weight: 500;
  color: var(--on-surface-variant);
  width: 7.4375rem;
  padding: 10px 12px;
  background: var(--surface);
  border: 1px solid var(--outline-variant);
  border-radius: 12px;
}
.reading span {
  display: flex;
  align-items: center;
  gap: 4px;
}
.reading svg {
  width: 17px;
  height: 17px;
}
.reading b {
  font-size: 1.25rem;
  color: var(--on-surface);
  line-height: 1.15;
  overflow-wrap: anywhere;
}
.reading small {
  font-size: 0.75rem;
  font-weight: 500;
}
.compact .reading {
  width: min(42%, 6.875rem);
  padding: 8px 4px;
  font-size: 0.75rem;
  text-align: center;
}
.compact.many .reading {
  width: min(32%, 6.875rem);
}
.compact .reading span {
  justify-content: center;
  gap: 4px;
}
.compact .reading b {
  font-size: 1rem;
}
.compact .reading small {
  font-size: 0.75rem;
}
.compact .reading svg {
  width: 13px;
}
.origin {
  text-align: center;
  margin-top: 8px;
}
.charge-level {
  border-top: 1px solid var(--outline-variant);
  padding-top: 16px;
  gap: 8px;
  flex-wrap: wrap;
}
.charge-level div {
  min-width: 50px;
}
.charge-level svg {
  color: var(--success);
  width: 21px;
}
.charge-level div {
  flex: 1;
  background: var(--surface-container);
  height: 7px;
  border-radius: 6px;
}
.charge-level div i {
  display: block;
  background: var(--charge);
  height: 100%;
  border-radius: inherit;
}
/* On the narrowest phones the names need the room of the icons. */
@media (max-width: 375px) {
  .compact .reading svg {
    display: none;
  }
}
</style>
