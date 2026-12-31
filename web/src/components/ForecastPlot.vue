<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { computed, useId } from "vue";
import type { Slot } from "@/domain";
import { useFormat } from "@/format";
import { ChartContainer } from "./ui/chart";
import { colors, value, type chart } from "./chart";
import { useForecastFormat } from "./forecastformat";

const props = defineProps<{
  plot: ReturnType<typeof chart>;
  position: number;
  selected: Slot;
  large?: boolean;
  width: number;
}>();
const emit = defineEmits<{ select: [position: number] }>();
const { t } = useI18n();
const { priceTick, priceUnit, currency, tick, time, shortDate } = useFormat();
const { text, channelLabel, stamp } = useForecastFormat();
const id = useId();
/** The line of the sun is darker than its color, so that it stands out from the panel. */
const fade = (key: keyof typeof colors) => (key === "solar" ? "var(--sun)" : colors[key]);
const unit = computed(() => {
  switch (props.plot.metric) {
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
  Object.fromEntries(props.plot.keys.map((k) => [k, { label: channelLabel(k), color: colors[k] }])),
);

const labels = computed(() => {
  const { start, end } = props.plot;
  const count = props.width > 740 ? 6 : props.width > 430 ? 4 : 2;
  const times = props.plot.slots.map((s) => s.start).concat(end);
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

function inspect(e: PointerEvent) {
  if (e.type === "pointerdown") (e.currentTarget as HTMLElement).focus({ preventScroll: true });
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
  const { start, end } = props.plot;
  const at = start + ((end - start) * (e.clientX - rect.left)) / rect.width;

  emit("select", props.plot.indexAt(at));
}
</script>
<template>
  <div class="plot" :class="{ large }">
    <ChartContainer :config="config" class="aspect-auto">
      <span class="axis-unit">{{ unit }}</span>
      <div
        v-for="(n, i) in plot.ticks"
        :key="i"
        class="rule"
        :style="{ bottom: 100 - plot.y(n) + '%' }"
      >
        <span>{{ (plot.metric === "prices" ? priceTick : tick)(n, plot.step) }}</span>
      </div>
      <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
        <g v-for="s in plot.series" :key="s.key">
          <defs>
            <linearGradient :id="id + s.key" x2="0" y2="1">
              <stop :stop-color="fade(s.key)" stop-opacity=".36" />
              <stop offset="1" :stop-color="fade(s.key)" stop-opacity=".03" />
            </linearGradient>
          </defs>
          <g v-for="(seg, index) in s.segments" :key="index">
            <path :d="seg.area" :fill="'url(#' + id + s.key + ')'" />
            <path
              :d="seg.line"
              :stroke="colors[s.key]"
              fill="none"
              :stroke-dasharray="seg.source === 'partialMeasurement' ? '4 3' : undefined"
              :stroke-width="seg.source === 'measured' ? 3.5 : 2.2"
              vector-effect="non-scaling-stroke"
              stroke-linejoin="round"
            />
          </g>
        </g>
      </svg>
      <div class="cursor">
        <template v-for="k in plot.keys" :key="k">
          <i
            v-if="value(selected, k) != null"
            :style="{ top: plot.y(value(selected, k) ?? 0) + '%', '--tone': colors[k] }"
          />
        </template>
      </div>
      <input
        type="range"
        min="0"
        :max="plot.slots.length - 1"
        :value="position"
        :aria-label="t('ui.inspect')"
        :aria-valuetext="
          stamp(selected.start) +
          ', ' +
          plot.keys.map((k) => channelLabel(k) + ' ' + text(selected, k)).join(', ')
        "
        @input="emit('select', Number(($event.target as HTMLInputElement).value))"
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
  </div>
</template>
<style scoped>
.plot {
  position: relative;
  height: 155px;
  width: 100%;
  margin: 24px 0 40px;
  color: var(--on-surface-variant);
}
.plot.large {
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
  font-weight: 600;
  white-space: nowrap;
}
.rule {
  position: absolute;
  width: 100%;
  border-top: 1px dashed var(--outline-variant);
}
.rule span {
  position: absolute;
  right: calc(100% + 9px);
  transform: translateY(-50%);
}
.cursor i {
  position: absolute;
  width: 12px;
  height: 12px;
  border-radius: 50%;
  border: 2px solid var(--surface);
  background: var(--tone);
  transform: translate(-55%, -50%);
}
.hour {
  position: absolute;
  top: calc(100% + 10px);
  transform: translateX(-50%);
  white-space: nowrap;
  text-align: center;
}
.hour small {
  display: block;
  font-size: 0.75rem;
  color: var(--on-surface-variant);
}

@media (width < 600px) {
  .plot.large {
    height: 180px;
  }
}
</style>
