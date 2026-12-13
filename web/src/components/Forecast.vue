<script setup lang="ts">
import { computed, shallowRef, useId } from "vue";
import { Array as Arr } from "effect";
import { hours, now, time, today } from "../plan";
import { ChartContainer } from "./ui/chart";
import Choices from "./Choices.vue";

const props = defineProps<{ large?: boolean; price?: boolean }>();
const chartId = useId();
const mode = shallowRef(props.price ? "Price" : "Power");
const power = computed(() => mode.value === "Power");
const cursor = defineModel<number>({ default: now });
const reading = computed(() => hours.value[cursor.value]);
const config = {
  pv: { label: "Solar", color: "var(--sun)" },
  load: { label: "Consumption", color: "var(--usage)" },
  price: { label: "Grid price", color: "var(--tariff)" },
};
type Series = keyof typeof config;
const series = computed<Series[]>(() => (power.value ? ["pv", "load"] : ["price"]));
const scale = computed(() => (power.value ? 8 : 40));
const y = (key: Series, hour: number) => 200 - (hours.value[hour][key] * 200) / scale.value;
function curve(key: Series) {
  return Arr.map(hours.value, (_, i) => {
    const height = y(key, i);
    return i === 0
      ? "M0 " + height
      : `C${i * 40 - 22} ${y(key, i - 1)} ${i * 40 - 18} ${height} ${i * 40} ${height}`;
  }).join(" ");
}
const percent = computed(() => (cursor.value * 100) / 24 + "%");
</script>

<template>
  <section class="forecast" :class="{ large }">
    <div class="line">
      <h2>{{ large ? "Hourly forecast" : "Energy forecast" }}</h2>
      <Choices label="Chart metric" v-model="mode" :options="['Power', 'Price']" />
    </div>
    <div class="legend">
      <span v-for="key in series" :key="key"
        ><i :style="{ background: config[key].color }" />{{ config[key].label }}
        <strong
          >{{ reading[key].toFixed(key === "price" ? 1 : 2) }} {{ power ? "kW" : "ct/kWh" }}</strong
        ></span
      >
      <b>{{ time(cursor) }}</b>
    </div>
    <ChartContainer :config="config" class="plot">
      <div
        v-for="tick in [0, 1, 2, 3, 4]"
        :key="tick"
        class="rule"
        :style="{ bottom: tick * 25 + '%' }"
      >
        <span>{{ (tick * scale) / 4 }}</span>
      </div>
      <svg viewBox="0 0 960 200" preserveAspectRatio="none" aria-hidden="true">
        <g v-for="key in series" :key="key">
          <defs>
            <linearGradient :id="chartId + key" x2="0" y2="1">
              <stop :stop-color="'var(--color-' + key + ')'" stop-opacity=".38" />
              <stop offset="1" :stop-color="'var(--color-' + key + ')'" stop-opacity=".02" />
            </linearGradient>
          </defs>
          <path :d="curve(key) + 'H960V200H0Z'" :fill="'url(#' + chartId + key + ')'" />
          <path
            :d="curve(key) + 'H960'"
            fill="none"
            :stroke="'var(--color-' + key + ')'"
            stroke-width="2.7"
            vector-effect="non-scaling-stroke"
          />
        </g>
      </svg>
      <div class="cursor" :style="{ left: percent }">
        <i
          v-for="key in series"
          :key="key"
          :style="{ top: y(key, cursor) / 2 + '%', background: config[key].color }"
        />
      </div>
      <input
        type="range"
        min="0"
        max="23"
        v-model.number="cursor"
        aria-label="Inspect hour"
        :aria-valuetext="
          time(cursor) +
          ', ' +
          series
            .map(
              (key) =>
                config[key].label + ' ' + reading[key].toFixed(2) + (power ? ' kW' : ' ct/kWh'),
            )
            .join(', ')
        "
      />
      <span
        v-for="n in [0, 4, 8, 12, 16, 20, 24]"
        :key="n"
        class="hour"
        :style="{ left: (n * 100) / 24 + '%' }"
        >{{ time(n) }}</span
      >
    </ChartContainer>
    <div v-if="!large" class="totals">
      Today's forecast <b>{{ today.solar.toFixed(1) }} kWh solar</b
      ><b>{{ today.usage.toFixed(1) }} kWh used</b>
    </div>
  </section>
</template>

<style scoped>
.legend,
.totals {
  display: flex;
  align-items: center;
  gap: 12px 24px;
  flex-wrap: wrap;
  font-size: 13px;
  color: var(--quiet);
  margin: 18px 0 26px;
}
.legend span {
  display: flex;
  align-items: center;
  gap: 7px;
}
.legend i {
  width: 9px;
  height: 9px;
  border-radius: 50%;
}
.legend strong,
.totals b {
  color: var(--foreground);
  font-weight: 650;
}
.legend b {
  margin-left: auto;
  color: var(--primary);
}
.plot {
  position: relative;
  height: 146px;
  width: auto;
  aspect-ratio: auto;
  margin: 0 20px 38px 31px;
  color: var(--quiet);
}
.large .plot {
  height: 238px;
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
  width: calc(100% * 23 / 24 + 16px);
  left: -8px;
}
.plot:focus-within {
  outline: 2px solid var(--ring);
  outline-offset: 5px;
}
.rule {
  position: absolute;
  width: 100%;
  border-top: 1px dashed var(--border);
}
.rule span {
  position: absolute;
  right: calc(100% + 13px);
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
}
.totals {
  margin: 0;
  padding-top: 16px;
  border-top: 1px solid var(--border);
}
@media (max-width: 600px) {
  .legend,
  .totals {
    font-size: 12px;
    gap: 6px 12px;
  }
  .legend span {
    gap: 4px;
  }
  .legend {
    margin-top: 14px;
  }
  .legend strong {
    display: block;
  }
  .legend b {
    margin-left: 0;
  }
  .hour:nth-last-of-type(even) {
    display: none;
  }
  .totals b {
    font-size: 11px;
  }
  .large .plot {
    height: 165px;
  }
}
</style>
