<script setup lang="ts">
import { computed, useId } from "vue";
import { snowCover, type Layout } from "./layout";
import { flowerBeds, planting, speciesTraits, leafDrifts, turfColor, type Tree } from "./planting";
import { pools } from "./pools";
import { front, polygon, pos, side, top } from "./projection";

const { plan: p } = defineProps<{ plan: Layout }>();
const id = useId();
const conifers = Object.entries(speciesTraits).filter(([, traits]) => traits.form === "tiered");
const paint = (key: string) => "url(#" + id + key + ")";
const snow = computed(() => snowCover(p.weather));
const wet = computed(() => (p.weather.precipitation === "none" ? (p.weather.wet ?? 0) : 1));
const puddles = computed(() =>
  pools(p).map(({ bank, x, z, extent }) => ({
    x,
    z,
    extent,
    points: bank
      .filter((_, i) => i % 4 === 0)
      .map(([a, b]) => a.toFixed(3) + "," + b.toFixed(3))
      .join(" "),
  })),
);
const cabin = computed(() => p.shape === "cabin");
const castle = computed(() => p.shape === "castle");
const row = computed(() => p.shape === "row");
const bed = computed(() => (p.entries[p.entries.length - 1] + p.walkWidth / 2 + p.left) / 2);
const bench = computed(() => (p.shape === "apartment" ? p.entries[0] - 3.56 : bed.value));
const flower = computed(() =>
  p.shape === "villa" ? "#fff3c9" : p.shape === "bungalow" ? "#f8b4c6" : "#c9aff6",
);

// Project the footprint along the local sun vector. The plot clips long evening shadows.
function shadow(left: number, right: number, back: number, entry: number, height: number) {
  const [x, y, z] = p.lighting?.sun ?? [-0.5, 0.77, 0.42];
  const distance = height / Math.max(0.26, y);
  const dx = -x * distance,
    dz = -z * distance;
  const [x0, x1] = dx < 0 ? [right, left] : [left, right];
  const [z0, z1] = dz < 0 ? [entry, back] : [back, entry];
  return polygon(
    [x0, 0, z0],
    [x1, 0, z0],
    [x1 + dx, 0, z0 + dz],
    [x1 + dx, 0, z1 + dz],
    [x0 + dx, 0, z1 + dz],
    [x0, 0, z1],
  );
}

const trees = computed(() => planting(p).sort((a, b) => a.x + a.z - b.x - b.z));
const drifts = computed(() => (p.season === "autumn" && snow.value < 0.21 ? leafDrifts(p) : []));
const flowers = computed(() => flowerBeds(p));
const dormant = computed(() => p.season === "winter" || p.season === "autumn");
// The drawing stays still. Its wind shear follows the same local compass and
// axonometric projection as the rest of the plot.
function treeTransform(tree: Tree) {
  const a = (p.weather.direction * Math.PI) / 180;
  const shear =
    (Math.sin(a) + Math.cos(a)) * p.weather.wind * 0.058 + Math.sin(tree.x * 2.8) * 0.028;
  const sx = (tree.spread / 1.53) * (tree.x < 0 ? 1 : -1);
  const sy = tree.height / 6.62;
  return pos(tree.x, 0, tree.z) + " matrix(" + sx + " 0 " + shear * sy + " " + sy + " 0 0)";
}
const crowns = {
  birch: [
    [-8, -40, 0.76, 1.14],
    [8, -46, 0.85, 1.2],
    [-7, -55, 0.91, 1.18],
    [5, -61, 0.71, 0.99],
    [-1, -70, 0.58, 0.76],
  ],
  cherry: [
    [-10, -37, 1, 0.75],
    [8, -41, 1.14, 0.91],
    [-11, -51, 0.98, 0.93],
    [11, -56, 0.86, 0.96],
    [1, -64, 1.26, 1.07],
    [-2, -48, 1.11, 1.13],
  ],
  maple: [
    [-8, -40, 1.16, 0.83],
    [9, -42, 1.08, 0.94],
    [-10, -53, 1.06, 1.07],
    [7, -58, 1.08, 1.01],
    [-2, -67, 0.85, 0.85],
    [0, -48, 1.05, 1],
  ],
  oak: [
    [-11, -38, 1.13, 1.01],
    [9, -42, 1.2, 1.1],
    [-13, -52, 0.98, 1.23],
    [10, -56, 1.13, 0.99],
    [-1, -64, 1.24, 1.17],
    [-1, -47, 1.2, 1.12],
  ],
  pine: [
    [-12, -42, 0.86, 0.52],
    [11, -48, 0.91, 0.61],
    [-8, -55, 1.28, 0.67],
    [8, -62, 1.15, 0.84],
    [-3, -69, 1.33, 0.68],
  ],
};
const lawn = computed(() => turfColor(p));
const grass = (delta: number) => "rgb(" + lawn.value.map((c) => c + delta).join(" ") + ")";
const shrubs = computed(() =>
  p.season === "winter" ? "#63775b" : p.season === "autumn" ? "#b97433" : "#75974f",
);
function canopy(tree: Tree) {
  if (tree.blossom) return p.night ? "#a46e84" : "#efabc2";
  const warm = !tree.evergreen && (p.season === "autumn" || tree.hue > 0.9);
  const light =
    (tree.evergreen ? 32 : tree.traits.form === "weeping" ? 51 : 42) - (p.night ? 12 : 0);
  return "hsl(" + Math.round(tree.hue * 360) + (warm ? " 73% " : " 40% ") + light + "%)";
}
function place(x: number, z: number, size: number) {
  return pos(x, 0, z) + " scale(" + size + ")";
}
</script>

<template>
  <g data-part="garden" :data-season="p.season">
    <defs>
      <clipPath :id="id + 'plot'">
        <rect :transform="top(-p.halfX, 0, -p.halfZ)" :width="2 * p.halfX" :height="2 * p.halfZ" />
      </clipPath>
      <linearGradient :id="id + 'lawn'" x2=".28" y2="1">
        <stop :stop-color="grass(-3)" />
        <stop offset=".58" :stop-color="grass(49)" />
        <stop offset="1" :stop-color="grass(23)" />
      </linearGradient>
      <radialGradient :id="id + 'shade'">
        <stop stop-color="#142d34" stop-opacity=".58" />
        <stop offset="1" stop-color="#142d34" stop-opacity="0" />
      </radialGradient>
      <radialGradient :id="id + 'glow'">
        <stop stop-color="#fff6c1" />
        <stop offset=".38" stop-color="#ffbd61" stop-opacity=".76" />
        <stop offset="1" stop-color="#ff8b38" stop-opacity="0" />
      </radialGradient>
      <linearGradient :id="id + 'water'" x1=".26" y1=".08" x2=".49" y2="1">
        <stop :stop-color="p.night ? '#101d3c' : '#567483'" />
        <stop offset=".43" :stop-color="p.night ? '#31475d' : '#88a3b2'" />
        <stop offset=".61" :stop-color="p.night ? '#d5a064' : '#deeffc'" />
        <stop offset="1" :stop-color="p.night ? '#5d769f' : '#9eb6cd'" />
      </linearGradient>
      <pattern :id="id + 'grass'" width="2.71" height="2.46" patternUnits="userSpaceOnUse">
        <path
          d="M.12 .22l.07 .17 .09-.13M1.32 1.53l.06 .15 .1-.19M2.04 .64l.11 .16 .11-.12M.67 1.86l.21 .05"
          fill="none"
          stroke="#304839"
          stroke-width=".054"
        />
        <path
          d="M.67 1.14l.05 .1 .1-.17M1.39 .28l.16 .013M2.25 1.75l.09 .14 .09-.19M.1 2.25l.13-.08"
          fill="none"
          stroke="#e7edb5"
          stroke-width=".063"
        />
      </pattern>
      <pattern
        :id="id + 'paving'"
        width="2.34"
        height="1.3"
        patternUnits="userSpaceOnUse"
        :patternTransform="row ? 'scale(.59 .58)' : castle ? 'scale(.5 .44)' : undefined"
      >
        <rect width="2.34" height="1.3" :fill="row ? '#b9795e' : castle ? '#ad9f8a' : '#d0ccbf'" />
        <path d="M0 0h.78v.65H0ZM1.17 .65h.78v.65h-.78Z" fill="#fffbed" opacity=".19" />
        <path d="M1.56 0h.78v.65h-.78ZM.39 .65h.78v.65H.39Z" fill="#46332b" opacity=".14" />
        <path d="M0 .03h2.34M0 .68h2.34" stroke="#fff9ee" stroke-width=".041" opacity=".58" />
        <path
          d="M0 0h2.34M0 .65h2.34M0 0v.65M.78 0v.65M1.56 0v.65M.39 .65v.65M1.17 .65v.65M1.95 .65v.65"
          fill="none"
          stroke="#504f4a"
          stroke-width=".033"
          opacity=".61"
        />
      </pattern>
      <pattern
        v-if="cabin"
        :id="id + 'gravel'"
        width=".96"
        height="1.12"
        patternUnits="userSpaceOnUse"
      >
        <rect width=".96" height="1.12" fill="#ae9f89" />
        <path
          d="M.16 .22l.15 .02M.44 .84l.09-.09M.62 .12l.13 .05M.75 .62l.11 .08M.06 .65h.11"
          stroke="#766b5b"
          stroke-width=".11"
        />
        <path
          d="M.36 .46l.14 .04M.65 .91h.13M.14 .94l.05-.05M.81 .28v.13"
          stroke="#ded0b3"
          stroke-width=".14"
        />
      </pattern>
      <pattern
        v-if="cabin"
        :id="id + 'timber'"
        width="1.45"
        height=".64"
        patternUnits="userSpaceOnUse"
      >
        <rect width="1.45" height=".64" fill="#926344" />
        <rect width="1.45" height=".21" fill="#b7815a" />
        <path d="M0 .02h1.45M0 .22h1.45M0 .43h1.45" stroke="#553928" stroke-width=".036" />
        <path d="M.28 .12h.74M.72 .36h.6M.12 .51h.47" stroke="#d4976c" stroke-width=".031" />
      </pattern>

      <!-- Each crown is built from overlapping sprays with a darker underside. -->
      <g :id="id + 'spray'">
        <path
          d="M-11 0Q-13-5-8-7Q-8-10-4-10Q-1-14 3-10Q9-11 9-5Q15-2 11 3Q13 8 6 8Q3 13-1 10Q-7 12-9 7Q-14 5-11 0"
          fill="currentColor"
        />
        <path
          d="M-11 0Q-5 5 1 4L11 0Q13 8 6 8Q3 13-1 10Q-7 12-9 7Q-14 5-11 0"
          fill="#1b3640"
          opacity=".54"
        />
        <path
          d="M-11 0Q-14-4-8-7Q-10-10-4-11Q0-15 4-10Q8-11 9-6Q12-4 10 1Q7 6 4 4Q-2 10-6 5Q-12 6-11 0"
          fill="currentColor"
        />
        <path
          d="M-11-3Q-11-8-7-8Q-6-12-2-10Q0-14 4-10L7-8Q3-10 2-6Q-2-8-4-4Q-7-6-11-3"
          :fill="p.season === 'spring' ? '#ffebd4' : '#f3f5a1'"
          opacity=".55"
        />
        <path
          d="M-6 .1l1-1 1 1M-1-4l1-1 2 .8M5-5l1 1M1 3l2-1M7 1l.8-.9"
          :stroke="p.season === 'spring' ? '#fff5ed' : '#e0e980'"
          stroke-width="1.3"
          stroke-linecap="round"
          fill="none"
          opacity=".69"
        />
        <path
          v-if="snow"
          d="M-11-2Q-13-8-8-8Q-7-13-3-11Q2-16 5-10Q11-11 10-4L7-6Q6-2 3-4L1-2Q-4-5-6-1L-8-4Z"
          fill="#f4f9ff"
          :opacity="snow"
        />
      </g>

      <g v-for="(sprays, species) in crowns" :id="id + species" :key="species">
        <path
          :d="
            species === 'oak'
              ? 'M-4 0Q1-9-3-24L1-56L3-57L1-23Q1-7 5 0Z'
              : species === 'pine'
                ? 'M-2 0L1-25-3-43 0-68H2L0-44 4-23 2 0Z'
                : 'M-2.2 0Q.1-20-2-53L0-60Q.5-16 2.2 0Z'
          "
          :fill="'#' + speciesTraits[species].bark.toString(16)"
          stroke="#56382b"
          stroke-width=".58"
        />
        <path
          :d="
            species === 'pine'
              ? 'M-1-35Q-8-35-14-44M0-41Q6-40 12-48M1-50L-10-55M0-54L11-61'
              : species === 'cherry'
                ? 'M0-14Q-11-25-12-43M0-17 11-43M-2-29-8-51M0-38 9-57'
                : 'M-1-39L-13-54M0-27 12-46M-1-23-11-38M0-39 6-54'
          "
          fill="none"
          stroke="#67432f"
          :stroke-width="species === 'oak' ? 3.4 : 1.72"
        />
        <path
          v-if="species === 'birch'"
          d="M-1-3H1M0-7H1M-1-11H.5M-1-14H0M0-19H1M-1-24H1M-1-28h1.2M-1-33H.4"
          stroke="#483e34"
          stroke-width="1.26"
        />
        <g
          v-if="p.season === 'winter' && speciesTraits[species].autumn !== null"
          fill="none"
          stroke="#705344"
          stroke-linecap="round"
        >
          <path
            d="M-11-38Q-17-48-14-58M-14-45Q-17-46-21-51M-1-42Q9-55 4-68M5-60 12-68M0-51Q-8-62-4-72M-5-61-13-67M0-34Q18-50 14-57M11-43 18-51"
            :stroke-width="species === 'oak' ? 2 : 1.32"
          />
          <path
            :d="
              species === 'birch'
                ? 'M-10-38Q-18-43-15-28M-14-58Q-20-57-18-40M-5-67Q-15-70-11-56M4-67Q14-62 11-55M13-51Q20-50 18-34M-5-71Q-3-79 4-69'
                : 'M-20-50-21-58M-14-58-19-63M-13-67-11-73M-8-64-6-74M-5-68-10-73M5-65 2-75M7-61 8-69M13-47 10-56M15-54 20-60M-12-52-10-60M-21-54-24-58M-11-54-6-57M-15-57-14-64M13-47 20-47 23-51M17-49 18-55M-4-71 0-77M6-54 3-60'
            "
            stroke-width=".89"
          />
          <path
            v-if="snow"
            d="M-15-50-10-38M-8-49-2-42M-1-36 11-47M5-60 11-67M-8-64-13-68"
            stroke="#edf6ff"
            stroke-width="2.1"
            :opacity="snow"
          />
        </g>
        <template v-else>
          <use
            v-for="([x, y, sx, sy], j) in sprays"
            :key="j"
            :href="'#' + id + 'spray'"
            :transform="'translate(' + x + ' ' + y + ') scale(' + sx + ' ' + sy + ')'"
          />
          <path
            v-if="species === 'birch'"
            d="M-14-41Q-16-29-12-24M-10-42Q-12-28-8-21M13-53Q20-43 15-35M9-40Q13-35 9-29"
            fill="none"
            stroke="currentColor"
            stroke-width="2.1"
            stroke-dasharray="4.1 .7"
          />
          <path
            v-if="species === 'cherry' && p.season === 'spring'"
            d="M-12-48h.1M-5-52h.1M5-47h.1M12-45h.1M3-66h.1M-8-62h.1M15-59h.1M-15-36h.1M3-38h.1M-3-41h.1"
            stroke="#fff9ee"
            stroke-width="3.1"
            stroke-linecap="round"
          />
        </template>
      </g>
      <g :id="id + 'branch'">
        <path
          d="M0-18Q-6-6-17 1L-12 0-17 5-8 3-11 7-3 5-1 9 5 5 10 7 9 3 16 6 12 1 17 2Q5-6 0-18"
          fill="#16392f"
        />
        <path
          d="M0-18Q-6-6-17 1L-10-2-13 2-5-2-6 2 0-2 5 2 3-4 11-2Q4-8 0-18"
          fill="currentColor"
        />
        <path d="M-2-12-11-2-4-6-5-3 1-7 5-6 0-13" fill="#b5d296" opacity=".48" />
        <path
          v-if="snow"
          d="M-2-16-16 1-11 0-15 4-7 1-10 5-2 2 0 5 3 2 10 5 8 0 14 3 12-1 16 1 1-16"
          fill="#f2f7ff"
          :opacity="snow * 0.82"
        />
      </g>
      <g v-for="[species, traits] in conifers" :id="id + species" :key="species">
        <path d="M-2 0L0-76 2.1 0" :fill="'#' + traits.bark.toString(16)" />
        <use
          v-for="i in 9"
          :key="i"
          :href="'#' + id + 'branch'"
          :transform="
            'translate(0 ' +
            (-12 - i * 6.58) +
            ') rotate(' +
            Math.sin(i * 5) * 4 +
            ') scale(' +
            (1.36 - i * 0.128) * (species === 'fir' ? 1.18 : 0.98) +
            ' ' +
            (species === 'fir' ? 0.55 : 0.74) +
            ')'
          "
        />
      </g>
      <g :id="id + 'drift'" stroke-linecap="round" stroke-width="0.13">
        <path
          d="M-.57 .3l.07 .09M-.45-.14l.16-.07M-.12-.48l.03 .13M.46-.31l.14 .06M.21 .34l.11 .04M.64 .51l.12-.06M-.42-.66l.09-.12"
          stroke="#e99521"
        />
        <path
          d="M-.82-.09l.09 .12M-.6-.31l.07-.09M.12-.14l.12-.04M.25-.55l.08 .11M.51 .09l.11 .07M-.41 .67l.15 .06M-.21 .36l.09-.09"
          stroke="#ac391a"
        />
        <path
          d="M.03-.64l.11 .07M-.44 .11l.08 .11M-.1-.06l.05 .14M.04 .21l.07-.03M.1 .69l.04-.08M-.37-.21l.09-.03M.36-.04l.14 .04"
          stroke="#ffbb34"
        />
      </g>
      <g :id="id + 'bush'">
        <ellipse rx="11" ry="5.2" fill="#213825" opacity=".26" />
        <use
          :href="'#' + id + 'spray'"
          transform="translate(0 -4.7) scale(.77 .55)"
          :color="shrubs"
        />
        <path
          d="M-7 1l-6-6 4 2-1-6 4 9M6 1l4-7-1 6 3-2-2 4"
          :fill="p.season === 'autumn' ? '#ab8643' : '#668143'"
        />
      </g>
      <g :id="id + 'flowers'">
        <use :href="'#' + id + 'bush'" />
        <path
          d="M-6-6h.01M-4-8h.01M-1-4h.01M0-7h.01M3-6h.01M4-3h.01M7-5h.01"
          stroke-linecap="round"
          v-if="p.season === 'spring' || p.season === 'summer'"
          :stroke-width="p.season === 'spring' ? 2.8 : 2.16"
          :stroke="flower"
          :opacity="1 - snow"
        />
      </g>
      <g :id="id + 'meadow'">
        <ellipse rx="5.6" ry="3.1" :fill="paint('shade')" />
        <path
          d="M-1 0Q-5-3-7-3L-2-2-5-6-1-3 0-5 1-1 6-5 3 0Z"
          :fill="dormant ? '#a28444' : '#507837'"
        />
        <path
          d="M-1 0L-3-6M1-1Q1-5 3-7M0 0L-1-4M2 0L5-4"
          :stroke="dormant ? '#c09757' : '#4b7326'"
          stroke-width=".58"
          fill="none"
        />
        <g stroke-linecap="round">
          <path
            v-if="dormant"
            d="M-3-6h.01M3-7h.01M-1-4h.01M5-4h.01"
            :stroke="snow > 0.36 ? '#eff9ff' : p.season === 'winter' ? '#b84427' : '#fabd53'"
            stroke-width="1.75"
          />
          <template v-else>
            <path d="M-3-6h.01M3-7h.01M5-4h.01" stroke="currentColor" stroke-width="2.86" />
            <path d="M-1-4h.01M1-5h.01" stroke="#fff4dd" stroke-width="2.31" />
            <path
              d="M-3-6h.01M3-7h.01M-1-4h.01M5-4h.01M1-5h.01"
              stroke="#ffd04d"
              stroke-width=".91"
            />
          </template>
        </g>
      </g>
      <g :id="id + 'rock'">
        <path d="M-7 0-4-5 2-7 6-5 8 0 4 3-3 2" fill="#766f64" />
        <path d="M-7 0-4-5 2-7 6-5 1-1-3 2" fill="#ab9d88" />
        <path d="M-6-2-4-5 2-7 6-5 1-3" :fill="snow ? '#f2f8ff' : '#d4c8b3'" />
      </g>
      <g :id="id + 'lamp'">
        <ellipse v-if="p.night" rx="18" ry="8.5" :fill="paint('glow')" opacity=".93" />
        <path d="M-1.3 0V-8H1.3V0Z" fill="#314351" />
        <path d="M-2 0H2M-1.6-5.7H1.6" stroke="#243445" stroke-width=".88" />
        <path d="M-1.9-8.6H1.9" stroke="#243445" stroke-width="1.1" />
        <circle v-if="p.night" cy="-7" r="8" :fill="paint('glow')" opacity=".84" />
        <path d="M-1.4-7H1.4" :stroke="p.night ? '#fffae1' : '#f1ead0'" stroke-width="2.1" />
      </g>
    </defs>

    <!-- The plinth and lawn share their corners with the WebGPU plot. -->
    <rect
      :transform="front(-p.halfX, 0, p.halfZ)"
      :width="2 * p.halfX"
      height=".51"
      fill="#adac99"
    />
    <rect :transform="side(p.halfX, 0, p.halfZ)" :width="2 * p.halfZ" height=".51" fill="#697974" />
    <g :transform="top(0, 0, 0)">
      <rect
        :x="-p.halfX"
        :y="-p.halfZ"
        :width="2 * p.halfX"
        :height="2 * p.halfZ"
        :fill="paint('lawn')"
      />
      <rect
        :x="-p.halfX"
        :y="-p.halfZ"
        :width="2 * p.halfX"
        :height="2 * p.halfZ"
        :fill="paint('grass')"
        opacity=".52"
      />
      <ellipse :cx="p.homeX" cy="-1" rx="8.1" ry="9.81" :fill="paint('shade')" />
      <!-- Compacted snow keeps more of the paving visible than the lawn. -->
      <rect
        v-if="snow"
        :x="-p.halfX"
        :y="-p.halfZ"
        :width="2 * p.halfX"
        :height="2 * p.halfZ"
        fill="#f1f8ff"
        :opacity="0.66 * snow"
      />
      <rect
        v-if="p.design.garage"
        :x="p.left"
        y="-4.95"
        :width="p.width + 0.28"
        height="6.83"
        rx=".26"
        fill="#142f28"
        opacity=".29"
      />
      <rect
        :x="p.left - 0.12"
        y="1.5"
        :width="p.width + 0.24"
        :height="p.halfZ - 1.55"
        fill="#8d9189"
        stroke="#fffbe4"
        stroke-width=".046"
      />
      <rect
        data-part="driveway"
        :x="p.left"
        y="1.5"
        :width="p.width"
        :height="p.halfZ - 1.55"
        :fill="paint(cabin ? 'gravel' : 'paving')"
      />
      <rect
        v-if="castle"
        :x="p.entries[0] + 1.8"
        y="5"
        :width="p.left - p.entries[0] - 1.93"
        height="4.95"
        :fill="paint('paving')"
      />
      <g
        v-for="x in p.entries"
        :key="x"
        data-part="walkway"
        :transform="'translate(' + (x - p.walkWidth / 2) + ' 3.55)'"
      >
        <rect
          y="-1.04"
          :width="p.walkWidth"
          height="1.13"
          fill="#c6c1b4"
          stroke="#969488"
          stroke-width=".035"
        />
        <rect
          x="-.1"
          :width="p.walkWidth + 0.2"
          :height="p.halfZ - 3.6"
          fill="#a9a799"
          stroke="#e9e9d8"
          stroke-width=".038"
        />
        <rect
          :width="p.walkWidth"
          :height="p.halfZ - 3.6"
          :fill="cabin ? paint('timber') : row || castle ? paint('paving') : '#dbd6c6'"
        />
        <path
          v-if="!cabin && !row && !castle"
          d="M0 .32H1.8M0 .96H1.8M0 1.6H1.8M0 2.24H1.8M0 2.88H1.8M0 3.52H1.8M0 4.16H1.8M0 4.8H1.8M0 5.44H1.8M0 6.08H1.8"
          stroke="#938d83"
          stroke-width=".043"
        />
      </g>
      <g v-if="p.inverter || p.battery || p.pump" fill="#b9b8a8">
        <rect
          v-for="n in p.pump ? (p.design.garage ? 7 : 8) : 5"
          :key="n"
          :x="p.serviceX + 0.72"
          :y="1.33 - n * 0.55"
          width=".73"
          height=".45"
        />
      </g>
      <rect
        v-if="p.shape === 'apartment' || p.shape === 'house'"
        :x="bench - 1.52"
        y="5.86"
        width="3.04"
        height="1.49"
        fill="#a6a599"
      />
      <rect
        v-if="p.shape === 'apartment'"
        :x="bed - 1.46"
        y="5.16"
        width="2.92"
        height="2.67"
        fill="#bbb6a9"
      />
      <rect
        v-if="p.shape === 'villa'"
        :x="bed - 2.13"
        y="5.12"
        width="4.26"
        height="2.69"
        :fill="paint('paving')"
      />
      <rect
        :x="-p.halfX"
        :y="-p.halfZ"
        :width="2 * p.halfX"
        :height="2 * p.halfZ"
        fill="#1e3348"
        :opacity="0.22 * wet"
      />
      <rect
        :x="-p.halfX"
        :y="-p.halfZ"
        :width="2 * p.halfX"
        :height="2 * p.halfZ"
        fill="#f3f8ff"
        :opacity="0.64 * snow"
      />
      <rect
        v-if="p.night"
        :x="-p.halfX"
        :y="-p.halfZ"
        :width="2 * p.halfX"
        :height="2 * p.halfZ"
        fill="#102446"
        opacity=".54"
      />
      <g v-for="(pool, i) in puddles" :key="'pool' + i" data-part="puddle" opacity=".79">
        <polygon
          :points="pool.points"
          :fill="paint('water')"
          stroke="#eff9ff"
          stroke-width=".039"
          stroke-opacity=".57"
        />
        <circle
          v-if="p.weather.precipitation !== 'none'"
          :cx="pool.x"
          :cy="pool.z"
          :r="pool.extent"
          stroke="#f4fbff"
          stroke-width=".045"
          fill="none"
        />
      </g>
    </g>
    <g
      :clip-path="paint('plot')"
      fill="#20354b"
      :opacity="p.night ? 0.17 : 0.26 * (1 - 0.82 * p.weather.clouds)"
    >
      <polygon :points="shadow(p.homeX - 4.2, p.left, -5.7, 3.54, p.levels * 2.7)" />
      <polygon v-if="p.design.garage" :points="shadow(p.left, p.right, -4.65, 1.56, 3.08)" />
    </g>

    <g v-if="drifts.length" :transform="top(0, 0, 0)" data-part="fallen-leaves">
      <use
        v-for="([x, z, rx, rz], i) in drifts"
        :key="i"
        :href="'#' + id + 'drift'"
        :transform="'translate(' + x + ' ' + z + ') scale(' + rx + ' ' + rz + ')'"
      />
    </g>
    <g v-for="(tree, i) in trees" :key="'tree' + i">
      <ellipse
        :transform="top(tree.x, 0, tree.z)"
        :rx="tree.spread"
        :ry="tree.spread"
        :fill="paint('shade')"
      />
      <path
        v-if="!tree.evergreen && (p.season === 'autumn' || tree.blossom)"
        :transform="place(tree.x, tree.z, tree.spread / 1.48)"
        d="M-12 0l1 1M-17 4l1-1M-8 5h1.7M-2 6l1-1M9 5l1 .7M12 0l-1 1M15 4l2-.5M6-4l1-1M-6-3l1-1"
        :stroke="tree.blossom ? '#ffe9de' : '#bd5825'"
        stroke-width="1.74"
        stroke-linecap="round"
        :opacity="1 - snow"
      />
      <use
        :data-species="tree.species"
        :href="'#' + id + tree.species"
        :transform="treeTransform(tree)"
        :color="canopy(tree)"
      />
    </g>
    <use
      v-for="n in 12"
      :key="'hedge' + n"
      :href="'#' + id + (n % 3 === 0 ? 'flowers' : 'bush')"
      :transform="place(-9.48 + 0.38 * Math.cos(n * 4), -10.12 + n * 1.48, 0.63 + (n % 4) * 0.08)"
    />
    <use
      v-for="n in 9"
      :key="'edge' + n"
      :href="'#' + id + (n % 3 === 1 ? 'flowers' : 'bush')"
      :transform="
        place(p.right + 1.07 + 0.21 * Math.sin(n * 4), 1.11 + n * 0.89, 0.64 + (n % 3) * 0.1)
      "
    />
    <use
      v-for="n in 6"
      :key="'grove' + n"
      :href="'#' + id + 'bush'"
      :transform="
        place(
          p.halfX - 0.87 + 0.15 * Math.sin(n * 4),
          -9.86 + n * 0.72,
          0.62 + 0.07 * Math.sin(n * 3),
        )
      "
    />
    <template v-if="!p.design.garage">
      <use
        v-for="n in 6"
        :key="'row' + n"
        :href="'#' + id + 'bush'"
        :transform="place(p.right + 0.36, -6.91 + n * 0.94, 0.62)"
      />
    </template>
    <template v-if="cabin || castle">
      <use
        v-for="n in 4"
        :key="'border' + n"
        :href="'#' + id + 'rock'"
        :transform="place(p.right + 1.39, 0.53 + n * 2.06, 0.77)"
      />
    </template>

    <g v-if="row">
      <g v-for="x in p.entries" :key="x">
        <g :transform="side(x + 1.46, 0.81, 9.12)" stroke="#885538" fill="none">
          <path d="M0 0v.81M1.86 0v.81M3.72 0v.81" stroke-width=".11" />
          <path d="M0 .13h3.72M0 .45h3.72" stroke-width=".082" />
        </g>
        <use
          v-for="n in 8"
          :key="n"
          :href="'#' + id + (n % 3 === 0 ? 'flowers' : 'bush')"
          :transform="place(x + 1.46, 4.37 + n * 0.61, 0.59)"
        />
      </g>
    </g>
    <g v-else-if="castle">
      <g v-for="sign in [-1, 1]" :key="sign">
        <rect
          :transform="side(p.entries[0] + sign * 1.565 + 0.24, 0.52, 9.7)"
          width="4.67"
          height=".52"
          fill="#7e7667"
        />
        <rect
          :transform="top(p.entries[0] + sign * 1.565 - 0.29, 0.54, 5.03)"
          width=".58"
          height="4.67"
          :fill="paint('paving')"
        />
        <rect
          :transform="side(p.entries[0] + sign * 1.565 + 0.24, 1.02, 9.7)"
          width=".54"
          height="1.02"
          fill="#7d776d"
        />
        <rect
          :transform="front(p.entries[0] + sign * 1.565 - 0.24, 1.02, 9.7)"
          width=".48"
          height="1.02"
          fill="#ab9d87"
        />
        <rect
          :transform="top(p.entries[0] + sign * 1.565 - 0.3, 1.02, 9.13)"
          width=".6"
          height=".6"
          :fill="snow ? '#f0f6ff' : '#c6bba3'"
        />
      </g>
    </g>
    <g v-else>
      <g v-if="cabin" :transform="pos(bed, 0, 5.65)">
        <path d="M-12-5 5-11 13-7-3 1Z" fill="#65412d" />
        <path d="M-7-9-1-12 9-7 12-1 6 3Z" fill="#503723" />
        <path d="M-7-9-1-12 9-7 3-4Z" :fill="snow ? '#dce9f1' : '#795034'" />
        <g
          v-for="i in 4"
          :key="i"
          :transform="'translate(' + (-11 + i * 1.05) + ' ' + (-2.31 - i * 1.91) + ') skewY(25.3)'"
        >
          <circle
            v-for="j in 9 - i"
            :key="j"
            :cx="j * 2.19"
            r="1.15"
            fill="#d79c62"
            stroke="#693a21"
            stroke-width=".38"
          />
        </g>
      </g>
      <g v-else-if="p.shape === 'bungalow'">
        <use
          v-for="n in 9"
          :key="n"
          :href="'#' + id + (n % 3 === 1 ? 'rock' : 'flowers')"
          :transform="
            place(bed - 2.28 + n * 0.46, 6.21 + 0.53 * Math.sin(n * 0.79), 0.65 + (n % 4) * 0.1)
          "
        />
      </g>
      <g v-else-if="p.shape === 'villa'">
        <g v-for="x in [bed - 0.86, bed + 0.86]" :key="x">
          <rect
            :transform="top(x - 0.46, 0.08, 5.55)"
            width="1.02"
            height="2.11"
            fill="#283433"
            opacity=".42"
          />
          <rect :transform="front(x - 0.38, 0.46, 7.41)" width=".76" height=".37" fill="#a26d4b" />
          <rect :transform="side(x + 0.38, 0.46, 7.41)" width="1.76" height=".37" fill="#7f5030" />
          <rect :transform="top(x - 0.38, 0.49, 6.08)" width=".76" height="1.33" fill="#fff5df" />
          <polygon
            :points="
              polygon(
                [x - 0.38, 0.49, 6.08],
                [x + 0.38, 0.49, 6.08],
                [x + 0.38, 0.92, 5.46],
                [x - 0.38, 0.92, 5.46],
              )
            "
            fill="#f7ead1"
            stroke="#c6a575"
            stroke-width=".82"
          />
        </g>
        <rect :transform="top(bed - 0.24, 0.51, 6.05)" width=".48" height=".48" fill="#b77847" />
      </g>
      <g v-else :transform="pos(bench, 0, 6.47)">
        <path d="M-13-3-7-6 14 2 7 6Z" fill="#35443f" opacity=".56" />
        <path d="M-9-2v-5l3-1v-5M6 4v-5l3-1v-4" stroke="#465452" fill="none" stroke-width="1.1" />
        <path d="M-11-8-7-10 12-2 8 0Z" fill="#d5955e" />
        <path d="M-7-15 12-7v4L-7-11Z" fill="#aa693e" />
        <path d="M-7-13 12-5M-10-9 9-1" stroke="#6e4b38" stroke-width=".55" />
        <path v-if="snow" d="M-11-8-7-10 12-2 8 0Z" fill="#f1f8ff" :opacity="snow" />
      </g>
      <g v-if="p.shape === 'apartment'">
        <path
          v-for="i in 3"
          :key="i"
          :transform="side(bed + (i - 2) * 0.89, 0.84, 6.95)"
          d="M0 .84V0H1.08V.84M0 .42H1.08"
          stroke="#334751"
          stroke-width=".092"
          fill="none"
        />
      </g>
      <use
        v-for="n in 7"
        :key="'flowers' + n"
        :href="'#' + id + (n % 2 ? 'flowers' : 'bush')"
        :transform="
          place(bed + (n - 4) * 0.47, 8.85 + 0.22 * Math.sin(n * 4), 0.6 + (n % 3) * 0.077)
        "
      />
    </g>
    <template v-for="n in 8" :key="'entry' + n">
      <use
        v-if="p.shape !== 'apartment' || n === 1 || n > 5"
        :href="'#' + id + (n % 2 ? 'flowers' : cabin || castle ? 'rock' : 'bush')"
        :transform="
          place(
            p.entries[0] - p.walkWidth / 2 - 1.42 + 0.26 * Math.cos(n),
            4.4 + n * 0.58,
            0.64 + (n % 3) * 0.098,
          )
        "
      />
    </template>
    <g data-part="flower-beds" :opacity="1 - snow * 0.72">
      <use
        v-for="(patch, n) in flowers"
        :key="n"
        :href="'#' + id + 'meadow'"
        :color="patch.accent ? (cabin ? '#ffbc2c' : row ? '#f08452' : '#ef7a9c') : flower"
        :transform="place(patch.x, patch.z, 0.81 + (n % 4) * 0.078)"
      />
    </g>
    <g v-for="x in p.entries" :key="x">
      <use
        v-for="sign in [-1, 1]"
        :key="sign"
        :href="'#' + id + 'lamp'"
        :transform="pos(x + sign * (p.walkWidth / 2 + 0.34), castle ? 0.59 : 0, 8.34)"
      />
    </g>
    <use :href="'#' + id + 'lamp'" :transform="pos(p.right + 0.32, 0, 8.77)" />
  </g>
</template>
