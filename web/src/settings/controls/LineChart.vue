<script setup lang="ts">
/** A small line chart beside a table that has all its values. */
import { computed } from "vue";

const props = defineProps<{
  label: string;
  lines: readonly { name?: string; points: readonly { x: number; y: number }[] }[];
  /** Names below the chart, at values of x. */
  ticks: readonly { x: number; label: string }[];
  low: string;
  high: string;
  /** The values at the lower and upper edge. */
  range: readonly [number, number];
  filled?: boolean;
  steps?: boolean;
}>();
const wide = 320;
const tall = 96;
const x = (value: number) => {
  const from = props.ticks[0]?.x ?? 0;
  const span = (props.ticks.at(-1)?.x ?? 1) - from;
  return span ? ((value - from) / span) * wide : wide / 2;
};
const y = (value: number) => {
  const [from, until] = props.range;
  return tall - ((value - from) / (until - from || 1)) * (tall - 8);
};
const paths = computed(() =>
  props.lines
    .filter(({ points }) => points.length > 0)
    .map(({ name, points }, index, all) => {
      const line = points
        .map((point, at) =>
          at === 0
            ? `M${x(point.x)} ${y(point.y)}`
            : props.steps
              ? `H${x(point.x)} V${y(point.y)}`
              : `L${x(point.x)} ${y(point.y)}`,
        )
        .join(" ");
      return {
        name,
        line,
        area: `${line} L${x(points.at(-1)!.x)} ${tall} L${x(points[0]!.x)} ${tall} Z`,
        points: props.steps || points.length > 24 ? [] : points,
        // One color from light to strong: the lines follow one measure, such as a temperature.
        strength: all.length === 1 ? 1 : 0.4 + (0.6 * index) / (all.length - 1),
      };
    }),
);
</script>
<template>
  <figure class="chart" role="img" :aria-label="label">
    <div class="scale" aria-hidden="true"><span>{{ high }}</span><span>{{ low }}</span></div>
    <svg :viewBox="`-4 -4 ${wide + 8} ${tall + 8}`" aria-hidden="true">
      <path :d="`M0 ${tall} H${wide} M0 8 H${wide}`" class="grid-line" />
      <g v-for="(path, index) in paths" :key="index" :opacity="path.strength">
        <path v-if="filled" :d="path.area" class="area" />
        <path :d="path.line" class="line" />
        <circle
          v-for="(point, at) in path.points"
          :key="at"
          :cx="x(point.x)"
          :cy="y(point.y)"
          r="4"
          class="dot"
        />
      </g>
    </svg>
    <div class="ticks" aria-hidden="true">
      <span v-for="tick in ticks" :key="tick.x">{{ tick.label }}</span>
    </div>
    <ul v-if="paths.length > 1" class="legend" aria-hidden="true">
      <li v-for="path in paths" :key="path.name">
        <svg viewBox="0 0 16 4" :opacity="path.strength"><path d="M1 2 H15" class="line" /></svg
        >{{ path.name }}
      </li>
    </ul>
  </figure>
</template>
<style scoped>
.chart {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 4px 8px;
  max-width: 480px;
  margin: 0;
  color: var(--on-surface-variant);
  font-size: 0.875rem;
}
.scale {
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  text-align: end;
}
.grid-line,
.line {
  fill: none;
  stroke: var(--outline-variant);
}
.line {
  stroke: var(--primary);
  stroke-width: 2;
  stroke-linejoin: round;
  stroke-linecap: round;
}
.area {
  fill: var(--primary);
  opacity: 0.12;
}
.dot {
  fill: var(--primary);
  stroke: var(--surface);
  stroke-width: 2;
}
.ticks {
  grid-column: 2;
  display: flex;
  justify-content: space-between;
}
.legend {
  grid-column: 2;
  display: flex;
  flex-wrap: wrap;
  gap: 2px 14px;
}
.legend li {
  display: flex;
  align-items: center;
  gap: 6px;
}
.legend svg {
  width: 16px;
}
</style>
