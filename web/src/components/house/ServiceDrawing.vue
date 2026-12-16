<script setup lang="ts">
import { ledColor, batteryIndicators } from "./indicators";
import { computed } from "vue";
import { type Layout, garageRidge, garagePitch, snowCover } from "./layout";
import { front, side, top, pos } from "./projection";

const { plan: p, id } = defineProps<{ plan: Layout; id: string }>();
const paint = (key: string) => "url(#" + id + key + ")";
const indicator = computed(() => batteryIndicators[p.batteryState]);
const light = computed(() => ledColor(indicator.value.color));
const stone = computed(() => p.shape === "castle"),
  log = computed(() => p.shape === "cabin");
const pitched = computed(() => stone.value || log.value);
const timber = computed(() => p.shape === "villa" || p.shape === "bungalow");
const door = computed(() => (stone.value ? 2.49 : p.double ? 2.67 : 3.13));
const ridge = computed(() => garageRidge(p));
const snow = computed(() => snowCover(p.weather));
const span = computed(() => (p.battery && p.inverter ? 2.36 : 1.45));
const sideCladding = computed(() => {
  switch (p.shape) {
    case "cabin":
      return paint("logs");
    case "castle":
      return paint("masonry");
    case "row":
      return "#d79959";
    case "apartment":
    case "bungalow":
      return paint("wood");
    default:
      return paint("side");
  }
});
const trim = "#203144";
</script>
<template>
  <g>
    <defs>
      <radialGradient :id="id + 'batteryLight'">
        <stop :stop-color="light" stop-opacity=".85" />
        <stop offset="1" :stop-color="light" stop-opacity="0" />
      </radialGradient>
      <pattern :id="id + 'logs'" width=".4" height=".239" patternUnits="userSpaceOnUse">
        <rect width=".4" height=".24" fill="#864522" />
        <path d="M0 .06h.4" stroke="#b16735" stroke-width=".104" />
        <path d="M0 .229h.4" stroke="#4d291b" stroke-width=".057" />
      </pattern>
      <pattern :id="id + 'masonry'" width="1.37" height=".77" patternUnits="userSpaceOnUse">
        <rect width="1.37" height=".77" fill="#b9ac97" />
        <rect x=".36" y=".39" width=".68" height=".37" fill="#a49481" />
        <path
          d="M0 .01h1.37M0 .39h1.37M.01 0v.39M.68 0v.39M.35 .39v.38M1.04 .39v.38"
          stroke="#796f63"
          stroke-width=".034"
        />
      </pattern>
    </defs>
    <g v-if="p.design.garage" data-part="garage">
      <rect
        :transform="side(p.right, 3.06, 1.48)"
        width="6.06"
        height="3.06"
        :fill="sideCladding"
      />
      <rect
        :transform="side(p.right, 3.06, 1.48)"
        width="6.06"
        height=".33"
        fill="#1e334b"
        opacity=".3"
      />
      <g :transform="front(p.left, 3.06, 1.49)">
        <rect
          :width="p.width"
          height="3.06"
          :fill="pitched || p.shape === 'row' ? sideCladding : paint('front')"
        />
        <template v-if="pitched">
          <path
            :d="'M0 0L' + p.width / 2 + ' ' + (3.06 - ridge) + ' ' + p.width + ' 0Z'"
            :fill="stone ? paint('masonry') : paint('wood')"
          />
          <path
            :d="'M-.22 .16L' + p.width / 2 + ' ' + (3.06 - ridge) + ' ' + (p.width + 0.22) + ' .16'"
            fill="none"
            :stroke="trim"
            stroke-width=".2"
          />
          <rect
            v-if="stone"
            :x="p.width / 2 - 0.133"
            y="-1.16"
            width=".27"
            height=".63"
            :fill="trim"
            stroke="#ecddbf"
            stroke-width=".116"
          />
          <g v-else>
            <circle
              v-for="i in 12"
              :key="i"
              :cx="p.width + 0.16"
              :cy="i * 0.24"
              r=".11"
              stroke="#63321c"
              stroke-width=".052"
              fill="#dca86e"
            />
            <rect :width="p.width" height=".2" fill="#65371f" />
          </g>
        </template>
        <g v-for="x in p.stalls" :key="x" :transform="'translate(' + (x - p.left) + ' 3)'">
          <g v-if="pitched">
            <path
              v-if="stone"
              d="M-1.25 0v-1.52a1.25 1.25 0 0 1 2.5 0V0Z"
              :fill="paint('wood')"
              stroke="#60513e"
              stroke-width=".18"
            />
            <path
              v-if="stone"
              d="M-1.25 0v-1.52a1.25 1.25 0 0 1 2.5 0V0"
              fill="none"
              stroke="#ead6ad"
              stroke-width=".262"
              stroke-dasharray=".29 .043"
            />
            <rect
              v-else
              :x="-door / 2"
              :width="door"
              y="-2.5"
              height="2.5"
              :fill="paint('wood')"
              stroke="#4b2b1d"
              stroke-width=".115"
            />
            <path
              :d="
                stone
                  ? 'M0 0v-2.67M-1.14 -1.5h2.28M-1.14 -.4h2.28'
                  : 'M0 0v-2.49M-1.23 -.28 0 -2.22 1.23 -.28M-1.25 -.28h2.5M-1.25 -2.22h2.5'
              "
              :stroke="stone ? trim : '#74351b'"
              stroke-width=".103"
              fill="none"
            />
            <circle
              v-for="sign in [-1, 1]"
              :key="sign"
              :cx="sign * 0.16"
              cy="-.93"
              r=".073"
              :fill="trim"
            />
          </g>
          <g v-else>
            <rect
              :x="-door / 2"
              :width="door"
              y="-2.52"
              height="2.53"
              :fill="timber ? '#ba7844' : p.shape === 'row' ? '#9a4f3d' : paint('metal')"
              :stroke="trim"
              stroke-width=".1"
            />
            <path
              v-for="j in 9"
              :key="j"
              :d="'M' + -door / 2 + ' ' + -j * 0.25 + 'h' + door"
              :stroke="timber ? '#784828' : '#8291a3'"
              stroke-width=".036"
            />
            <g v-if="!timber">
              <rect
                v-for="j in [-1, 0, 1]"
                :key="j"
                :x="j * door * 0.29 - door * 0.11"
                y="-2.18"
                :width="door * 0.22"
                height=".19"
                :fill="paint(p.night ? 'garage-light' : 'glass')"
                :stroke="trim"
                stroke-width=".047"
              />
            </g>
            <rect x="-.24" y="-.64" width=".48" height=".064" fill="#c1d0da" />
          </g>
        </g>
        <g v-if="p.night">
          <ellipse
            v-for="x in [0.17, p.width - 0.15]"
            :key="x"
            :cx="x"
            cy=".74"
            rx="1.23"
            ry="1.4"
            :fill="paint('warm')"
          />
        </g>
        <rect
          v-for="x in [0.13, p.width - 0.19]"
          :key="x"
          :x="x"
          y=".52"
          width=".127"
          height=".43"
          :fill="p.night ? '#ffcd79' : '#f1e4d3'"
          :stroke="trim"
          stroke-width=".046"
        />
      </g>
      <g
        v-if="pitched"
        :transform="
          pos(p.driveX, ridge, 1.98) +
          ' matrix(9.36 -4.42 9.36 ' +
          (4.42 + garagePitch(p) * 11.8) +
          ' 0 0)'
        "
      >
        <rect
          width="6.99"
          :height="p.width / 2 + 0.24"
          :fill="paint('roof')"
          stroke="#152336"
          stroke-width=".148"
        />
        <path
          v-for="i in 12"
          :key="i"
          :d="
            stone
              ? 'M0 ' + (i * (p.width / 2 + 0.24)) / 13 + 'h6.99'
              : 'M' + i * 0.538 + ' 0v' + (p.width / 2 + 0.24)
          "
          stroke="#859caf"
          stroke-width=".044"
        />
        <rect
          v-if="snow"
          width="6.99"
          :height="p.width / 2 + 0.24"
          fill="#eaf4fb"
          :opacity="snow"
        />
      </g>
      <g v-else>
        <rect
          :transform="front(p.left - 0.21, 3.26, 1.78)"
          :width="p.width + 0.42"
          height=".29"
          :fill="trim"
        />
        <rect
          :transform="side(p.right + 0.21, 3.26, 1.78)"
          width="6.65"
          height=".29"
          :fill="trim"
        />
        <g :transform="top(p.left - 0.21, 3.26, -4.87)">
          <rect
            :width="p.width + 0.42"
            height="6.65"
            :fill="paint('side')"
            :stroke="trim"
            stroke-width=".127"
          />
          <rect
            x=".2"
            y=".2"
            :width="p.width + 0.02"
            height="6.25"
            :fill="snow > 0.32 ? '#e7f2fc' : '#acaa9e'"
            stroke="#cdd4db"
            stroke-width=".094"
          />
          <template v-if="p.shape === 'house' || timber">
            <g v-for="z in [1.32, 3.76]" :key="z">
              <rect
                :x="p.width / 2 - 0.42"
                :y="z"
                width="1.28"
                height="1.62"
                :fill="paint(p.night ? 'garage-light' : 'glass')"
                :stroke="trim"
                stroke-width=".19"
              />
              <path
                :d="'M' + (p.width / 2 - 0.42) + ' ' + (z + 1.62) + 'h1.28'"
                stroke="#728198"
                stroke-width=".105"
              />
            </g>
          </template>
        </g>
      </g>
    </g>
    <g v-if="p.inverter || p.battery" :transform="side(p.serviceX, 0, p.serviceZ)">
      <g v-if="!p.design.garage" data-part="rack">
        <rect :x="-span / 2" :width="span" y="-2.38" height="2.22" :fill="paint('logs')" />
        <rect :x="-span / 2 - 0.08" y="-2.45" :width="span + 0.16" height=".125" :fill="trim" />
      </g>
      <path :d="'M' + -span / 2 + ' -.09h' + span + 'l.44 .31h-' + span + 'Z'" fill="#758797" />
      <g
        v-if="p.battery"
        data-part="battery"
        :data-state="p.batteryState"
        :transform="p.inverter ? 'translate(.48 0)' : undefined"
      >
        <path d="M-.5 -1.83H.51L.87 -1.56H-.14Z" fill="#fffdf5" />
        <path d="M-.5 -1.83L-.14 -1.56V.025L-.5 -.26Z" fill="#a2afbb" />
        <rect
          x="-.14"
          y="-1.56"
          width="1.01"
          height="1.59"
          rx=".08"
          fill="#ecf1f3"
          stroke="#b9c9d6"
          stroke-width=".034"
        />
        <path
          d="M-.09 -1.11h.91M-.09 -.68h.91M-.09 -.29h.91"
          stroke="#92a5ba"
          stroke-width=".042"
        />
        <rect y="-1.4" width=".72" height=".14" :fill="trim" />
        <circle v-if="indicator.glow" cx=".68" cy="-1.33" r=".48" :fill="paint('batteryLight')" />
        <circle cx=".79" cy="-1.33" r=".053" :fill="light" />
        <rect
          v-if="p.soc"
          y="-1.394"
          :width="0.0072 * Math.min(100, Math.max(0, p.soc))"
          height=".1"
          :fill="light"
        />
      </g>
      <g
        v-if="p.inverter"
        data-part="inverter"
        :transform="p.battery ? 'translate(-.64 0)' : undefined"
      >
        <path d="M0 -1.1v1.1M.28 -1.1v1.1" :stroke="trim" stroke-width=".061" />
        <path d="M-.36 -2.14h.72l.31 .26V-1H-.05l-.31 -.27Z" fill="#9cadbc" />
        <rect x="-.05" width=".72" y="-1.88" height=".86" fill="#f3f5f4" rx=".089" />
        <circle v-if="p.producing" cx=".31" cy="-1.48" r=".59" :fill="paint('led')" />
        <rect x=".11" y="-1.53" width=".41" height=".1" :fill="p.producing ? '#11bc88' : trim" />
      </g>
    </g>
    <g v-if="p.pump" data-part="pump">
      <rect
        :transform="top(p.pumpX - 0.54, 0.16, p.pumpZ - 0.89)"
        width="1.08"
        height="1.78"
        fill="#72808c"
      />
      <rect
        :transform="top(p.pumpX - 0.35, 1.52, p.pumpZ - 0.74)"
        width=".7"
        height="1.48"
        fill="#f9faf7"
      />
      <rect
        :transform="front(p.pumpX - 0.35, 1.52, p.pumpZ + 0.74)"
        width=".7"
        height="1.2"
        fill="#a2b3c2"
      />
      <g :transform="side(p.pumpX + 0.35, 1.52, p.pumpZ + 0.74)">
        <rect width="1.48" height="1.2" fill="#edf1f0" />
        <circle cx=".61" cy=".6" r=".51" :fill="trim" />
        <path
          v-for="i in 5"
          :key="i"
          :transform="'rotate(' + i * 72 + ' .61 .6)'"
          d="M.56 .6Q.34 .18 .64 .15L.76 .56Z"
          fill="#94a7ba"
        />
        <path
          d="M1.2 .4h.19M1.2 .54h.19M1.2 .68h.19M1.2 .82h.19"
          stroke="#7f9caf"
          stroke-width=".06"
        />
        <circle v-if="p.fan" cx=".61" cy=".6" r=".59" :fill="paint('led')" />
        <circle cx=".61" cy=".6" r=".132" :fill="p.fan ? '#28efa5' : '#e0e6e8'" />
      </g>
    </g>
  </g>
</template>
