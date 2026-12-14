<script setup lang="ts">
import { modeLabel } from "@/devices/modes";
import { computed, shallowRef, watch, useId, useTemplateRef } from "vue";
import { useElementSize } from "@vueuse/core";
import { useI18n } from "vue-i18n";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import { ChartContainer } from "./ui/chart";
import { Button } from "./ui/button";
import Choices from "./Choices.vue";
import { chart, colors, metrics, origin, value, type Channel, type Metric } from "./chart";
import { segments, type Slot } from "@/domain";

const props = defineProps<{ large?: boolean; initial?: string }>();
const { t, te } = useI18n();
const { model, now } = useHome();
const { price, priceTick, priceUnit, currency, num, money, stamp, time, day, shortDate } =
  useFormat();
const id = useId();
const metric = shallowRef<Metric>(props.initial === "prices" ? "prices" : "power");
const modes = computed<Metric[]>(() =>
  props.large ? ["power", "prices", "soc", "grid", "money"] : ["power", "prices"],
);
const options = computed(() => modes.value.map((m) => t("ui." + m)));
const choice = computed({
  get: () => t("ui." + metric.value),
  set: (label: string) => {
    metric.value = modes.value[options.value.indexOf(label)] ?? "power";
  },
});
const slots = computed(() => {
  const all = model.value.slots;
  if (props.large) return all;
  const today = day(now.value);
  return all.filter((slot) => day(slot.start) === today);
});
const plot = computed(() => chart(slots.value, metric.value));
const instant = shallowRef<number | null>(null);
const position = computed({
  get: () => {
    const at = instant.value ?? now.value;
    const i = slots.value.findIndex((s) => at < s.end);
    return i === -1 ? Math.max(0, slots.value.length - 1) : i;
  },
  set: (i: number) => {
    instant.value = slots.value[i]?.start ?? null;
  },
});
watch(slots, () => {
  if (instant.value != null && !slots.value.some((s) => s.start === instant.value))
    instant.value = null;
});
const selected = computed(() => slots.value[position.value]);
const keys = computed<readonly Channel[]>(() => metrics[metric.value]);
const channelLabel = (k: Channel) => t("ui." + (k === "load" ? "consumption" : k));
const unit = computed(() => {
  switch (metric.value) {
    case "power":
    case "grid":
      return "kW";
    case "soc":
      return "%";
    case "money":
      return currency.value ?? "¤";
    case "prices":
      return priceUnit.value;
  }
});
const config = computed(() =>
  Object.fromEntries(keys.value.map((k) => [k, { label: channelLabel(k), color: colors[k] }])),
);
const section = useTemplateRef("section");
const { width } = useElementSize(section);
const labels = computed(() => {
  const { start, end } = plot.value;
  const count = width.value > 740 ? 6 : width.value > 430 ? 4 : 2;
  const times = slots.value.map((s) => s.start).concat(end);
  const ticks = [start];
  for (let i = 1; i < count; i++) {
    const at = start + ((end - start) * i) / count;
    const gap = (end - start) / count;
    const near = times.filter((ms) => Math.abs(ms - at) <= gap * 0.2);
    const rounded = near.filter((ms) => time(ms).endsWith("00"));
    const tick = (rounded.length ? rounded : near).sort(
      (a, b) => Math.abs(a - at) - Math.abs(b - at),
    )[0];
    if (tick !== undefined) ticks.push(tick);
  }
  return ticks.concat(end);
});
function text(s: Slot, k: Channel) {
  const n = value(s, k);
  if (n == null) return "–";
  if (k === "price" || k === "tariff") return price(n);
  if (k === "cost" || k === "revenue") return money(n, 3);
  return k === "soc" ? num(n, 1) + " %" : num(n) + " kW";
}
const cursor = computed(() => (selected.value ? plot.value.x(selected.value.start) : 0));
const devices = computed(() =>
  model.value.devices
    .filter((d) => d.entries.length)
    .map((d) => ({ ...d, entries: segments(d.entries, true) })),
);
const table = shallowRef(false);
const tableKeys = Object.values(metrics).flat();
function inspect(e: PointerEvent) {
  if (e.type === "pointerdown") (e.currentTarget as HTMLElement).focus({ preventScroll: true });
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
  const { start, end } = plot.value;
  const at = start + ((end - start) * (e.clientX - rect.left)) / rect.width;
  const i = slots.value.findIndex((s) => at < s.end);
  position.value = i < 0 ? slots.value.length - 1 : i;
}
</script>
<template>
  <section ref="section" class="forecast" :class="{ large }">
    <div class="line">
      <h2>{{ t("ui.energy") }}</h2>
      <Choices :label="t('ui.forecast')" v-model="choice" :options="options" />
    </div>
    <div v-if="!selected || plot.empty" class="empty">{{ t("ui.missing") }}</div>
    <template v-if="selected">
      <div v-if="!plot.empty" class="legend">
        <span v-for="k in keys" :key="k"
          ><i :style="{ background: colors[k] }" />{{ channelLabel(k) }}
          <strong>{{ text(selected, k) }}</strong>
          <small>{{ t("ui." + origin(selected, k)) }}</small>
        </span>
        <b>{{ stamp(selected.start) }}</b>
      </div>
      <div v-if="!plot.empty || large" class="horizon">
        <ChartContainer :config="config" class="plot">
          <span class="axis-unit">{{ unit }}</span>
          <div v-for="(n, i) in plot.ticks" :key="i" class="rule" :style="{ bottom: i * 25 + '%' }">
            <span>{{
              metric === "prices" ? priceTick(n) : num(n, Math.abs(n) < 1 && n !== 0 ? 3 : 1)
            }}</span>
          </div>
          <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
            <g v-for="s in plot.series" :key="s.key">
              <defs>
                <linearGradient :id="id + s.key" x2="0" y2="1">
                  <stop :stop-color="colors[s.key]" stop-opacity=".36" />
                  <stop offset="1" :stop-color="colors[s.key]" stop-opacity=".03" />
                </linearGradient>
              </defs>
              <g v-for="(seg, index) in s.segments" :key="index">
                <path :d="seg.area" :fill="'url(#' + id + s.key + ')'" />
                <path
                  :d="seg.line"
                  :stroke="colors[s.key]"
                  fill="none"
                  :stroke-width="seg.source === 'measured' ? 3.5 : 2.2"
                  vector-effect="non-scaling-stroke"
                  stroke-linejoin="round"
                />
              </g>
            </g>
          </svg>
          <div class="cursor" :style="{ left: cursor + '%' }">
            <template v-for="k in keys" :key="k">
              <i
                v-if="value(selected, k) != null"
                :style="{ top: plot.y(value(selected, k) ?? 0) + '%', background: colors[k] }"
              />
            </template>
          </div>
          <input
            type="range"
            min="0"
            :max="slots.length - 1"
            :value="position"
            :aria-label="t('ui.inspect')"
            :aria-valuetext="
              stamp(selected.start) +
              ', ' +
              keys.map((k) => channelLabel(k) + ' ' + text(selected!, k)).join(', ')
            "
            @input="position = Number(($event.target as HTMLInputElement).value)"
            @pointerdown.prevent="inspect"
            @pointermove="
              (e) => {
                if (e.buttons === 1) inspect(e);
              }
            "
          />
          <span class="hour" v-for="ms in labels" :key="ms" :style="{ left: plot.x(ms) + '%' }"
            >{{ time(ms) }}<small v-if="large">{{ shortDate(ms) }}</small></span
          >
        </ChartContainer>
        <div v-if="large && devices.length" class="schedule">
          <h3>{{ t("ui.schedule") }}</h3>
          <RouterLink
            v-for="device in devices"
            :key="device.id"
            :to="{ name: 'device', params: { id: device.id } }"
          >
            <span>{{ device.name || device.id }}</span>
            <template v-for="entry in device.entries" :key="entry.start">
              <small v-if="entry.start <= selected.start && entry.end > selected.start">{{
                modeLabel(device.kind, entry.mode, t, te)
              }}</small>
            </template>
            <div class="track">
              <b
                v-for="e in device.entries"
                :key="e.start"
                :style="{
                  left: plot.x(e.start) + '%',
                  width: plot.x(e.end) - plot.x(e.start) + '%',
                }"
                :class="{
                  idle: ['OFF', 'IDLE', 'DEFER', 'PAUSE'].includes(e.mode),
                  discharge: (e.peak ?? 0) < 0,
                }"
                :title="stamp(e.start) + ' · ' + modeLabel(device.kind, e.mode, t, te)"
              />
              <i class="cursor" :style="{ left: cursor + '%' }" />
            </div>
          </RouterLink>
        </div>
      </div>
      <div v-if="large && !plot.empty" class="line foot">
        <span class="muted">{{ t("ui.explanation") }}</span>
        <Button variant="outline" @click="instant = null">{{ t("ui.current") }}</Button>
      </div>
      <div v-if="large" class="table-wrap">
        <Button variant="outline" :aria-expanded="table" @click="table = !table">{{
          t("ui.table")
        }}</Button>
        <div v-if="table" class="scroll" tabindex="0">
          <table>
            <caption class="sr-only">
              {{ t("ui.table") }}
            </caption>
            <thead>
              <tr>
                <th>{{ t("ui.interval") }}</th>
                <th v-for="k in tableKeys" :key="k">{{ channelLabel(k) }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="slot in slots" :key="slot.start">
                <th scope="row">{{ stamp(slot.start) }}</th>
                <td v-for="k in tableKeys" :key="k">
                  {{ text(slot, k) }}
                  <small v-if="value(slot, k) != null">{{ t("ui." + origin(slot, k)) }}</small>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </template>
  </section>
</template>
<style scoped>
.forecast {
  min-width: 0;
}
.line {
  flex-wrap: wrap;
}
.empty {
  font-size: 14px;
  color: var(--quiet);
  padding: 24px 0;
}
.legend {
  display: flex;
  align-items: center;
  gap: 12px 24px;
  flex-wrap: wrap;
  font-size: 13px;
  color: var(--quiet);
  margin: 18px 0 42px;
}
.legend span {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.legend i {
  width: 9px;
  height: 9px;
  border-radius: 50%;
}
.legend strong {
  color: var(--foreground);
  font-weight: 650;
}
.legend b {
  margin-left: auto;
  color: var(--primary);
}
.horizon {
  margin: 0 23px 0 43px;
}
.plot {
  position: relative;
  height: 155px;
  width: 100%;
  aspect-ratio: auto;
  margin: 22px 0 38px;
  color: var(--quiet);
}
.large .plot {
  height: 255px;
  margin-bottom: 62px;
}
.plot svg,
.plot input {
  position: absolute;
  width: 100%;
  height: 100%;
  inset: 0;
}
.plot input {
  appearance: none;
  opacity: 0;
  cursor: crosshair;
  margin: 0;
  touch-action: pan-y;
}
.plot:focus-within {
  outline: 2px solid var(--ring);
  outline-offset: 5px;
}
.axis-unit {
  position: absolute;
  bottom: calc(100% + 13px);
  left: -36px;
  font-weight: 650;
  white-space: nowrap;
}
.rule {
  position: absolute;
  width: 100%;
  border-top: 1px dashed var(--border);
}
.rule span {
  position: absolute;
  right: calc(100% + 9px);
  transform: translateY(-50%);
}
.cursor {
  position: absolute;
  inset-block: 0;
  border-left: 1.5px dashed var(--quiet);
}
.cursor i {
  position: absolute;
  width: 12px;
  height: 12px;
  border-radius: 50%;
  border: 2px solid var(--card);
  transform: translate(-55%, -50%);
}
.hour {
  position: absolute;
  top: calc(100% + 10px);
  transform: translateX(-50%);
  white-space: nowrap;
  text-align: center;
}
.hour small,
td small {
  display: block;
  color: var(--quiet);
}
.schedule {
  font-size: 14px;
}
.schedule h3 {
  font-size: 17px;
  font-weight: 650;
  margin-bottom: 12px;
}
.schedule a {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 5px;
  flex-wrap: wrap;
  margin-bottom: 12px;
  overflow-wrap: anywhere;
}
.schedule small {
  color: var(--quiet);
}
.schedule a:hover {
  color: var(--primary);
}
.track {
  position: relative;
  width: 100%;
  height: 17px;
  background: var(--muted);
  overflow: hidden;
  border-radius: 5px;
}
.track b {
  position: absolute;
  inset-block: 0;
  background: var(--usage);
  border-right: 1px solid var(--card);
}
.track b.discharge {
  background: var(--charge);
}
.track b.idle {
  opacity: 0.16;
}
.track .cursor {
  border-color: var(--foreground);
  background: var(--card);
  width: 2px;
}
.foot,
.table-wrap {
  border-top: 1px solid var(--border);
  padding-top: 16px;
  margin-top: 18px;
}
.scroll {
  overflow: auto;
  max-height: 440px;
  margin-top: 15px;
}
table {
  width: 100%;
  white-space: nowrap;
  text-align: right;
  font-size: 13px;
}
th,
td {
  padding: 10px;
  border-bottom: 1px solid var(--border);
}
thead {
  position: sticky;
  top: 0;
  background: var(--muted);
}
@media (max-width: 600px) {
  .legend {
    font-size: 12px;
    gap: 6px 12px;
  }
  .legend b {
    margin-left: 0;
  }
  .large .plot {
    height: 180px;
  }
  .horizon {
    margin-inline: 37px 20px;
  }
  .large :deep([data-slot="segmented-control"]) {
    max-width: 100%;
    flex-wrap: wrap;
  }
  .large :deep([data-slot="segmented-control-item"]) {
    font-size: 11px;
    padding-inline: 6px;
  }
}
</style>
