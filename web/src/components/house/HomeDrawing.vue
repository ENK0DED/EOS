<script setup lang="ts">
import { computed, useId } from "vue";
import type { Orbit } from "./orbit";
import type { HomeView } from "./view";
import { homeZ, layout, snowCover } from "./layout";
import { pos } from "./projection";
import GardenDrawing from "./GardenDrawing.vue";
import ModernDrawing from "./ModernDrawing.vue";
import HistoricDrawing from "./HistoricDrawing.vue";
import ServiceDrawing from "./ServiceDrawing.vue";
import CarDrawing from "./CarDrawing.vue";

const props = defineProps<{ view: HomeView; thumbnail?: boolean; pose?: Orbit }>();
const p = computed(() => layout(props.view));
const id = useId();
const snow = computed(() => snowCover(p.value.weather));
const paint = (key: string) => "url(#" + id + key + ")";
const crop = computed(() => {
  if (props.pose) {
    const { zoom, x, y } = props.pose;
    return [
      200 - ((0.5 + x) * 400) / zoom,
      160 - ((0.5 + y) * 320) / zoom,
      400 / zoom,
      320 / zoom,
    ].join(" ");
  }
  if (!props.thumbnail) return "0 0 400 320";
  switch (p.value.shape) {
    case "bungalow":
      return "94 98 212 174";
    case "castle":
    case "apartment":
      return "83 9 234 242";
    default:
      return "90 49 220 202";
  }
});

// One compound path per type keeps the fallback light, including in a snow shower.
const precipitation = computed(() => {
  const { precipitation: kind, intensity, wind, direction } = p.value.weather;
  const paths = { rain: "", flakes: "" };
  if (kind === "none" || props.thumbnail) return paths;
  const angle = (direction * Math.PI) / 180;
  const drift = (-wind * 7 * (Math.sin(angle) + Math.cos(angle))).toFixed(1);
  let seed = 73;
  const next = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  for (let i = 0; i < Math.round(intensity * 386); i++) {
    const x = Math.floor(next() * 400),
      y = Math.floor(next() * 296);
    const start = "M" + x + " " + y;
    if (kind === "snow" || kind === "grains" || kind === "hail" || (kind === "sleet" && i % 2)) {
      paths.flakes += start + "h" + (kind === "grains" || i % 3 ? ".35" : "1.1");
    } else paths.rain += start + "l" + drift + " " + (kind === "drizzle" ? 2 : 5);
  }
  return paths;
});
</script>

<template>
  <svg
    :viewBox="crop"
    :data-shape="p.shape"
    :data-season="p.season"
    class="size-full"
    aria-hidden="true"
  >
    <defs>
      <radialGradient :id="id + 'perimeter'">
        <stop offset=".67" stop-color="#fff" />
        <stop offset="1" stop-color="#fff" stop-opacity="0" />
      </radialGradient>
      <mask :id="id + 'weather'" x="0" y="0" width="400" height="320" maskUnits="userSpaceOnUse">
        <rect width="400" height="320" :fill="paint('perimeter')" />
      </mask>
      <radialGradient :id="id + 'mist'">
        <stop :stop-color="p.night ? '#bccfe4' : '#f3f7fb'" stop-opacity=".85" />
        <stop offset="1" :stop-color="p.night ? '#899fb3' : '#d2dee7'" stop-opacity="0" />
      </radialGradient>
      <radialGradient :id="id + 'warm'">
        <stop stop-color="#ffe4a3" stop-opacity=".94" />
        <stop offset=".3" stop-color="#ffbf60" stop-opacity=".51" />
        <stop offset="1" stop-color="#ffac44" stop-opacity="0" />
      </radialGradient>
      <radialGradient :id="id + 'led'">
        <stop stop-color="#73ffde" stop-opacity=".96" />
        <stop offset="1" stop-color="#16f7c4" stop-opacity="0" />
      </radialGradient>
      <linearGradient :id="id + 'garage-light'" x2=".2" y2="1">
        <stop stop-color="#f6af65" />
        <stop offset=".46" stop-color="#ffedb3" />
        <stop offset="1" stop-color="#ab632f" />
      </linearGradient>
      <filter :id="id + 'night'" color-interpolation-filters="sRGB">
        <feComponentTransfer>
          <feFuncR type="gamma" amplitude="1" exponent="1.73" offset="0" />
          <feFuncG type="gamma" amplitude=".98" exponent="1.71" offset="0" />
          <feFuncB type="gamma" amplitude=".91" exponent="1.46" offset=".025" />
        </feComponentTransfer>
      </filter>
      <linearGradient :id="id + 'glass'" x2=".28" y2="1">
        <stop :stop-color="p.night ? '#0c172d' : '#173552'" />
        <stop offset=".52" :stop-color="p.night ? '#1a3854' : '#567c97'" />
        <stop offset="1" :stop-color="p.night ? '#365571' : '#a7c7ce'" />
      </linearGradient>
      <linearGradient :id="id + 'front'" x2=".08" y2="1">
        <stop :stop-color="p.night ? '#91a4be' : '#d7e5ed'" />
        <stop offset=".39" :stop-color="p.night ? '#708ca7' : '#fffdf5'" />
        <stop offset="1" :stop-color="p.night ? '#485f79' : '#d6e0e6'" />
      </linearGradient>
      <linearGradient :id="id + 'side'" x2=".94" y2=".38">
        <stop :stop-color="p.night ? '#425874' : '#92a7bb'" />
        <stop offset="1" :stop-color="p.night ? '#6a7f9a' : '#d2dee6'" />
      </linearGradient>
      <linearGradient :id="id + 'roof'" x2=".28" y2="1">
        <stop stop-color="#637895" />
        <stop offset=".52" stop-color="#354760" />
        <stop offset="1" stop-color="#223650" />
      </linearGradient>
      <linearGradient :id="id + 'metal'" x2=".05" y2="1">
        <stop stop-color="#475b70" />
        <stop offset=".7" stop-color="#203345" />
        <stop offset="1" stop-color="#172336" />
      </linearGradient>
      <linearGradient :id="id + 'cell'" x2=".7" y2="1">
        <stop stop-color="#456db2" />
        <stop offset=".5" stop-color="#22427a" />
        <stop offset="1" stop-color="#102849" />
      </linearGradient>
      <pattern :id="id + 'wood'" width=".34" height="1" patternUnits="userSpaceOnUse">
        <rect width=".34" height="1" fill="#db975d" />
        <path d="M.059 0v1" stroke="#af6338" stroke-width=".119" />
        <path d="M.149 0v1" stroke="#f6bf7c" stroke-width=".041" />
        <path d="M.314 0v1" stroke="#7d462f" stroke-width=".048" />
      </pattern>
      <g :id="id + 'panel'">
        <rect width="1" height="1" :fill="paint('cell')" stroke="#c1d9e8" stroke-width=".038" />
        <path
          d="M.167 0v1M.33 0v1M.5 0v1M.667 0v1M.833 0v1M0 .2h1M0 .4h1M0 .6h1M0 .8h1"
          fill="none"
          stroke="#9fb4de"
          stroke-width=".009"
          opacity=".8"
        />
        <path d="M.5 0v1" stroke="#accded" stroke-width=".018" />
        <path
          v-if="snow"
          :transform="'translate(0 1) scale(1 ' + snow + ')'"
          d="M0 0v-.33Q.13-.41 .23-.32T.48-.35Q.56-.39 .64-.26T.85-.24Q.91-.33 1-.27V0Z"
          fill="#edf8ff"
        />
      </g>
    </defs>
    <g :filter="p.night && !thumbnail ? paint('night') : undefined">
      <GardenDrawing v-if="!thumbnail" :plan="p" />
      <!-- Translate the whole residence once. All elevations are drawn in local metres. -->
      <g
        :transform="
          pos(thumbnail ? 0 : p.homeX, 0, thumbnail ? 0 : homeZ) + ' translate(-200 -199)'
        "
      >
        <HistoricDrawing v-if="p.shape === 'cabin' || p.shape === 'castle'" :plan="p" :id="id" />
        <ModernDrawing v-else :plan="p" :id="id" />
      </g>
      <template v-if="!thumbnail">
        <ServiceDrawing :plan="p" :id="id" />
        <CarDrawing v-if="p.cars.length" :plan="p" />
      </template>
    </g>
    <g
      v-if="!thumbnail && (p.weather.fog || precipitation.rain || precipitation.flakes)"
      :mask="paint('weather')"
    >
      <g v-if="p.weather.fog" :opacity="p.weather.fog" data-part="fog">
        <rect width="400" height="320" :fill="p.night ? '#8998ae' : '#cedbe6'" opacity=".45" />
        <ellipse cx="70" cy="127" rx="233" ry="76" :fill="paint('mist')" />
        <ellipse cx="318" cy="73" rx="162" ry="102" :fill="paint('mist')" />
        <ellipse cx="291" cy="238" rx="244" ry="63" :fill="paint('mist')" />
        <ellipse cx="102" cy="267" rx="123" ry="71" :fill="paint('mist')" />
      </g>
      <g v-if="p.weather.storm" fill="none" stroke-linecap="round" stroke-linejoin="round">
        <path
          d="M75 5 103 41 92 43 114 66 103 68 125 118 103 91 89 73 97 70 76 41Z"
          fill="#c6dfff"
          opacity=".6"
        />
        <path
          d="M75 5 96 41 86 43 107 69 98 72 125 118M105 67 117 64 154 86M95 41 62 68 67 74 40 95"
          stroke="#77a6f1"
          stroke-width="4"
          opacity=".65"
        />
        <path
          d="M75 5 96 41 86 43 107 69 98 72 125 118M105 67 117 64 154 86M95 41 62 68 67 74 40 95"
          stroke="#f8fcff"
          stroke-width="1.45"
        />
        <path
          d="M129 72 143 59 154 60 167 49 M56 83 63 102 54 123 M118 105 85 112 72 137"
          stroke="#d4e5ff"
          stroke-width=".89"
        />
      </g>
      <path
        v-if="precipitation.rain"
        :d="precipitation.rain"
        stroke="#87b4da"
        stroke-width=".71"
        opacity=".64"
      />
      <path
        v-if="precipitation.flakes"
        :d="precipitation.flakes"
        :stroke="p.night ? '#fff' : '#bfdaeb'"
        stroke-width="1.55"
        stroke-linecap="round"
        opacity=".96"
      />
    </g>
  </svg>
</template>
