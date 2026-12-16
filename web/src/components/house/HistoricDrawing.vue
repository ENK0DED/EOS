<script setup lang="ts">
import { computed, useId } from "vue";
import { cabinPitch, castleTowers, snowCover, type Layout } from "./layout";
import { front, point, polygon, pos, side, top } from "./projection";

const props = defineProps<{ plan: Layout; id: string }>();
const uid = useId();
const refId = (name: string) => "#" + uid + name;
const paint = (name: string) => "url(" + refId(name) + ")";
const cabin = computed(() => props.plan.shape === "cabin");
const snow = computed(() => snowCover(props.plan.weather));
const lit = (index: number) => props.plan.lamps[index % 3] > 0.3;
const panes = (index: number) => paint(lit(index) ? "warm" : "cool");
const translate = (x: number, y: number) => "translate(" + x + " " + y + ")";

// Project a metre along and a metre down a tilted face. The pitch stays in world
// coordinates so the upright railing modules and roof banks share the same cells.
function plane(origin: number[], across: number[], down: number[]) {
  const [x, y] = origin;
  return "matrix(" + [across[0] - x, across[1] - y, down[0] - x, down[1] - y, x, y].join(" ") + ")";
}
const roof = plane(point(0, 7.3, 5.48), point(0, 7.3, 4.48), point(1, 7.3 - cabinPitch, 5.48));
const array = computed(() => props.plan.arrays[0]);
const rack = computed(() => {
  const [x, y, z, columns] = array.value;
  const left = x - 0.56 * columns;
  return plane(
    point(left, y + 0.68, z - 1.84),
    point(left + 1, y + 0.68, z - 1.84),
    point(left, y + 0.53, z - 0.85),
  );
});
const railing = computed(() => {
  const [x, y, z] = props.plan.balconyMount;
  return plane(
    point(x, y + 0.97, z + 0.07),
    point(x + 1, y + 0.97, z + 0.07),
    point(x, y - 0.01, z + 0.28),
  );
});
const cabinPanel = (index: number) => {
  const [x, , z, columns] = array.value;
  const slope = Math.hypot(1, cabinPitch);
  const left = 5.48 - z - 0.56 * columns;
  return (
    translate(left + (index % columns) * 1.12, x + (index >= columns ? 0 : -1.86) / slope) +
    " scale(1.1 " +
    1.83 / slope +
    ")"
  );
};
const faces = [
  { transform: "matrix(.67 .32 0 1 -1.15 .22)", shade: 0 },
  { transform: "matrix(.96 0 0 1 -.48 .54)", shade: 0.12 },
  { transform: "matrix(.67 -.32 0 1 .48 .54)", shade: 0.25 },
];
const towers = castleTowers.map((t) => ({
  ...t,
  eave: t.peak - t.spire,
  slits: [1.73, 3.82, 5.91].filter((y) => y + 1.93 < t.peak - t.spire),
}));
</script>
<template>
  <g stroke-linejoin="round" stroke-linecap="round">
    <defs>
      <linearGradient :id="uid + 'cool'" x2=".28" y2="1">
        <stop :stop-color="plan.night ? '#0c182b' : '#213548'" />
        <stop offset=".6" :stop-color="plan.night ? '#234059' : '#6390a1'" />
        <stop offset="1" :stop-color="plan.night ? '#5c6873' : '#b9c9b9'" />
      </linearGradient>
      <linearGradient :id="uid + 'warm'" x2=".1" y2="1">
        <stop stop-color="#985230" />
        <stop offset=".44" stop-color="#ffc377" />
        <stop offset="1" stop-color="#fff5c3" />
      </linearGradient>
      <linearGradient :id="uid + 'shade'" x2="0" y2="1">
        <stop stop-color="#152037" stop-opacity=".46" />
        <stop offset="1" stop-color="#152037" stop-opacity="0" />
      </linearGradient>
      <radialGradient :id="uid + 'base'">
        <stop stop-color="#182735" stop-opacity=".67" />
        <stop offset=".71" stop-color="#182735" stop-opacity=".46" />
        <stop offset="1" stop-color="#182735" stop-opacity="0" />
      </radialGradient>
      <radialGradient :id="uid + 'glow'">
        <stop stop-color="#ffb452" stop-opacity=".77" />
        <stop offset="1" stop-color="#fc9639" stop-opacity="0" />
      </radialGradient>
      <g :id="uid + 'lamp'">
        <circle v-if="plan.night" r=".98" :fill="paint('glow')" />
        <path
          d="M-.14-.18H.14V.19H-.14Z"
          :fill="plan.night ? '#fff5b9' : '#e6ddca'"
          stroke="#403330"
          stroke-width=".054"
        />
        <path d="M-.21-.19 0-.35 .21-.19ZM-.18.19H.18L0 .29Z" fill="#382c28" />
      </g>
      <pattern :id="uid + 'blocks'" width="1.88" height=".96" patternUnits="userSpaceOnUse">
        <rect width="1.88" height=".96" fill="#796f63" />
        <path
          d="M0 0H.57V.213H0ZM.6 0H1.5V.213H.6ZM1.53 0H1.88V.213H1.53ZM0 .24H.25V.455H0ZM1.35 .24H1.88V.455H1.35ZM.41 .48H.99V.697H.41ZM.09 .72H.79V.937H.09Z"
          fill="#bfaf95"
        />
        <path
          d="M.28.24H.78V.455H.28ZM0 .48H.38V.697H0ZM1.02 .48H1.88V.697H1.02ZM.82 .72H1.34V.937H.82Z"
          fill="#a29683"
        />
        <path
          d="M.81 .24H1.32V.455H.81ZM1.37 .72H1.88V.937H1.37ZM0 .72H.06V.937H0Z"
          fill="#b5a58e"
        />
        <path
          d="M0 .025H1.88M0 .265H1.88M0 .503H1.88M0 .744H1.88"
          stroke="#f8ecd0"
          opacity=".29"
          stroke-width=".039"
        />
      </pattern>
      <template v-if="cabin">
        <linearGradient :id="uid + 'log'" x2="0" y2="1">
          <stop stop-color="#673518" />
          <stop offset=".28" stop-color="#c78045" />
          <stop offset=".68" stop-color="#b46935" />
          <stop offset="1" stop-color="#542712" />
        </linearGradient>
        <linearGradient :id="uid + 'copper'" x2=".09" y2="1">
          <stop stop-color="#405652" />
          <stop offset="1" stop-color="#193235" />
        </linearGradient>
        <g :id="uid + 'end'">
          <circle r=".137" fill="#e1ae6d" stroke="#673215" stroke-width=".03" />
          <circle r=".067" fill="none" stroke="#ac6938" stroke-width=".019" />
          <path d="M-.01 0 .11.08" stroke="#8c4826" stroke-width=".019" />
        </g>
        <g :id="uid + 'sash'">
          <path
            d="M0 0V2H1.28V0ZM0 .76H1.28M.64 0V2"
            stroke="#512a17"
            stroke-width=".104"
            fill="none"
          />
          <path d="M-.17 2.03H1.45" stroke="#56331e" stroke-width=".166" />
          <path d="M-.17 1.99H1.45M-.12-.061H1.4" stroke="#d39959" stroke-width=".068" />
          <path
            v-if="plan.radiator"
            d="M.16 1.87H.51"
            stroke="#ebe4cc"
            stroke-width=".136"
            stroke-dasharray=".03 .067"
          />
        </g>
        <g :id="uid + 'parlour'">
          <path
            d="M.07 1.94V1.46Q.07 1.3 .27 1.3H.97Q1.18 1.3 1.18 1.46V1.94Z"
            fill="#873d2e"
            opacity=".71"
          />
          <path d="M.1 1.71H1.1M.28 1.41H.47" stroke="#f0c181" stroke-width=".098" />
          <path d="M.83.03V.4" stroke="#4c4031" stroke-width=".029" />
          <path d="M.74 .37H.94L1.04 .61H.64Z" fill="#ffe5ae" />
        </g>
        <g :id="uid + 'study'">
          <path d="M.07.24H.4V1.87H.07Z" fill="#472d28" opacity=".69" />
          <path
            d="M.12.37H.34M.12.6H.31M.12.87H.35M.12 1.1H.33"
            stroke="#dcbb89"
            stroke-width=".14"
          />
          <path d="M.41 1.89V1.54H1.19V1.9" fill="#38483e" stroke="#4a3733" stroke-width=".071" />
          <path d="M.91 1.46V1.04" stroke="#373229" stroke-width=".051" />
          <path d="M.84.97H.99L1.09 1.22H.73Z" fill="#fff1b7" />
        </g>
      </template>
    </defs>

    <g v-if="cabin">
      <ellipse :transform="top(0, 0, 4.963)" rx="5.09" ry="1.19" :fill="paint('base')" />
      <ellipse :transform="top(3.55, 0, 0.03)" rx="1.1" ry="5.26" :fill="paint('base')" />
      <!-- Rear flue, stacked log walls and the glazed loft. -->
      <rect :transform="side(-1.45, 7.31, -1.79)" width=".7" height="2.29" fill="#92836d" />
      <g :transform="front(-2.25, 7.31, -1.79)">
        <rect width=".8" height="2.29" :fill="paint('blocks')" />
        <path d="M-.04 0H.85M.43 0V-.41" stroke="#303b3c" stroke-width=".156" />
        <path d="M.13-.41 .44-.58 .74-.41Z" fill="#344043" />
      </g>
      <polygon
        :points="
          polygon(
            [-2.25, 7.31, -1.79],
            [-1.45, 7.31, -1.79],
            [-1.45, 7.31, -2.49],
            [-2.25, 7.31, -2.49],
          )
        "
        fill="#33464a"
      />
      <g :transform="front(-3.73, 4, 3.65)">
        <rect y="3.62" width="7.46" height=".42" :fill="paint('blocks')" />
        <path d="M0 0 3.73-3.3 7.46 0Z" :fill="panes(0)" />
        <path d="M1.84-.04V-.75H2.32V-.28H4.4V-.04Z" fill="#a9694b" opacity=".69" />
        <path d="M1.86-.75H2.3L2.22-1.09H1.95Z" :fill="lit(0) ? '#fff5bc' : '#e5d4bc'" />
        <path
          d="M.61-.5V0M1.23-1.08V0M1.85-1.62V0M2.47-2.16V0M3.08-2.69V0M3.73-3.25V0M4.36-2.7V0M4.99-2.17V0M5.61-1.62V0M6.23-1.08V0M6.85-.5V0"
          stroke="#552815"
          stroke-width=".088"
        />
        <path
          d="M2.2 0 3.73-1.77 5.26 0M3.73-3.29V0"
          fill="none"
          stroke="#8a4420"
          stroke-width=".147"
        />
        <rect width="7.46" height="3.79" fill="#61341d" />
        <rect
          v-for="i in 15"
          :key="i"
          :x="-0.16 - (i % 2) * 0.12"
          :y="(i - 1) / 4"
          :width="7.78 + (i % 2) * 0.24"
          height=".256"
          rx=".071"
          :fill="paint('log')"
        />
        <g :transform="translate(0.36, 1.22)">
          <rect width="1.13" height="2.59" fill="#743b21" stroke="#4e2a1e" stroke-width=".132" />
          <path
            d="M.21.09V2.54M.44.09V2.54M.69.09V2.54M.92.09V2.54"
            stroke="#432117"
            stroke-width=".033"
          />
          <rect
            x=".16"
            y=".23"
            width=".81"
            height=".58"
            :fill="panes(2)"
            stroke="#37251e"
            stroke-width=".084"
          />
          <path d="M.84 1.25V1.61" stroke="#e6bb6a" stroke-width=".079" />
        </g>
        <g v-for="i in 3" :key="'bay' + i" :transform="translate(0.292 + i * 1.865, 1.25)">
          <rect width="1.28" height="2" :fill="panes(i + 1)" />
          <use :href="refId(i % 2 ? 'parlour' : 'study')" />
          <use :href="refId('sash')" />
        </g>
        <rect width="7.46" height="2.22" :fill="paint('shade')" />
        <use :href="refId('lamp')" x="1.65" y="1.94" />
        <use :href="refId('lamp')" x="6.51" y="1.94" />
      </g>
      <g :transform="side(3.76, 4, 3.65)">
        <rect y="3.62" width="7.7" height=".42" :fill="paint('blocks')" />
        <rect
          v-for="i in 15"
          :key="i"
          :x="-0.27 + (i % 2) * 0.12"
          :y="0.115 + (i - 1) / 4"
          width="8.15"
          height=".259"
          rx=".073"
          :fill="paint('log')"
        />
        <rect x="-.078" width="7.93" height="3.89" fill="#2f211e" opacity=".3" />
        <rect width="7.72" height="2.13" :fill="paint('shade')" />
        <g
          v-for="i in 3"
          :key="'garden' + i"
          :transform="translate(0.391 + (i - 1) * 2.568, 1.25) + ' scale(1.38 1)'"
        >
          <rect width="1.28" height="2" :fill="panes(i)" />
          <use :href="refId(i % 2 ? 'study' : 'parlour')" />
          <use :href="refId('sash')" />
        </g>
        <g
          v-for="i in 15"
          :key="'log' + i"
          :transform="translate(-0.132 + (i % 2) * 0.112, (i - 0.5) / 4)"
        >
          <use :href="refId('end')" />
          <use :href="refId('end')" x="7.81" />
        </g>
      </g>
      <g :transform="front(-3.76, 4, 3.86)">
        <g v-for="i in 15" :key="i" :transform="translate(0.06 - (i % 2) * 0.106, i / 4)">
          <use :href="refId('end')" />
          <use :href="refId('end')" x="7.56" />
        </g>
      </g>

      <!-- A covered porch with space between the first two posts for the path. -->
      <g :transform="top(-3.92, 0.32, 3.61)">
        <rect width="7.84" height="1.81" fill="#aa6839" />
        <rect width="7.84" height="1.45" :fill="paint('shade')" />
        <path
          v-for="i in 9"
          :key="i"
          :d="'M0 ' + i * 0.18 + 'h7.84'"
          stroke="#70402a"
          stroke-width=".029"
        />
        <path d="M.21 1.81H2.08V2.22H.21Z" fill="#b8aa96" />
      </g>
      <rect :transform="side(3.92, 0.32, 5.42)" width="1.81" height=".32" fill="#512f1b" />
      <g :transform="side(3.68, 1.23, 5.22)">
        <path
          d="M0 0H1.47M0 .78H1.47M0 .77 1.47 0M0 0 1.47 .76"
          stroke="#6b3b20"
          stroke-width=".128"
        />
      </g>
      <g :transform="front(0, 0, 5.22)" fill="none">
        <path d="M-3.92 0H3.92V-.316H-3.92Z" fill="#743f24" />
        <path d="M-3.92-.31H3.92" stroke="#d99c64" stroke-width=".07" />
        <g v-for="x in [-3.61, -1.92, 1.81, 3.61]" :key="x">
          <path
            :d="'M' + x + '-.32V' + (-7.3 + cabinPitch * Math.abs(x))"
            stroke="#68371c"
            stroke-width=".206"
          />
          <path
            :d="'M' + (x - 0.07) + '-.38V' + (-7.23 + cabinPitch * Math.abs(x))"
            stroke="#bf723b"
            stroke-width=".046"
          />
          <path
            :d="'M' + (x - 0.124) + '-.43h.248m-.248-.762h.248'"
            stroke="#ca8952"
            stroke-width=".19"
          />
        </g>
        <path
          d="M-3.76-3.65H3.76M-3.6-2.54 -2.54-3.65M3.6-2.54 2.54-3.65"
          stroke="#884a25"
          stroke-width=".189"
        />
        <g v-for="i in 3" :key="i" :transform="translate(-1.92 + (i - 1) * 1.845, -1.22)">
          <path d="M0 0 1.845 .74M0 .74 1.845 0" stroke="#a86434" stroke-width=".104" />
          <path d="M0 0H1.85V.74H0" stroke="#69391f" stroke-width=".126" />
          <path d="M0-.043H1.85" stroke="#e2a16a" stroke-width=".049" />
        </g>
      </g>

      <g :transform="roof">
        <rect width="10.63" height="4.41" :fill="paint('copper')" />
        <path
          v-for="i in 20"
          :key="i"
          :d="'M' + (0.2 + (i - 1) * 0.52) + ' 0v4.41'"
          stroke="#192d30"
          stroke-width=".027"
        />
        <path
          v-for="i in 20"
          :key="'seam' + i"
          :d="'M' + (0.235 + (i - 1) * 0.52) + ' 0v4.41'"
          stroke="#587074"
          stroke-width=".021"
        />
        <rect v-if="snow" width="10.63" height="4.41" fill="#e2edf2" :opacity="snow" />
        <path d="M0 0H10.63M0 4.41H10.63" stroke="#21333a" stroke-width=".113" />
        <g v-if="plan.roofSolar" data-part="roof-solar">
          <rect x=".82" y=".93" width="9.03" height="2.81" fill="#1c2a36" />
          <use
            v-for="i in 2 * array[3]"
            :key="i"
            :href="'#' + id + 'panel'"
            :transform="cabinPanel(i - 1)"
          />
        </g>
      </g>
      <rect :transform="side(4.41, 3.396, 5.48)" width="10.63" height=".19" fill="#15242c" />
      <g :transform="front(0, 7.3, 5.51)" fill="none">
        <path d="M-4.4 3.94 0 0 4.4 3.94" stroke="#542d19" stroke-width=".343" />
        <path d="M-4.4 3.87 0-.064 4.4 3.87" stroke="#d29459" stroke-width=".12" />
        <path
          v-if="snow"
          d="M-4.4 3.77 0-.16 4.4 3.77"
          stroke="#eff5fc"
          :stroke-width="0.16 * snow"
        />
      </g>
    </g>

    <g v-else>
      <defs>
        <linearGradient :id="uid + 'slate'" x2=".95" y2=".11">
          <stop stop-color="#63788a" /><stop offset=".29" stop-color="#425972" />
          <stop offset=".72" stop-color="#2a3c55" /><stop offset="1" stop-color="#1b293e" />
        </linearGradient>
        <g :id="uid + 'band'">
          <path
            d="M-1.23 .21 -.5 .59H.5L1.23 .21V.36L.5 .75H-.5L-1.23 .36Z"
            fill="#d0bea5"
            stroke="#766e65"
            stroke-width=".023"
          />
          <path
            d="M-1.23 .22 -.5 .6H.5L1.23 .22"
            fill="none"
            stroke="#f6e2bf"
            stroke-width=".043"
          />
          <path d="M.5 .61 1.23 .22V.36L.5 .75Z" fill="#655c55" opacity=".44" />
        </g>

        <!-- Three visible faces per octagonal tower. The same stonework wraps around the corners. -->
        <g
          v-for="(tower, j) in towers"
          :id="uid + 'tower' + j"
          :key="j"
          :transform="pos(tower.x, 0, tower.z) + ' scale(11.8)'"
        >
          <g v-for="(face, f) in faces" :key="f" :transform="face.transform">
            <rect :y="-tower.eave" width="1" :height="tower.eave" :fill="paint('blocks')" />
            <rect
              :y="-tower.eave"
              width="1"
              :height="tower.eave"
              fill="#1e2732"
              :opacity="face.shade"
            />
            <g v-for="(y, i) in tower.slits" :key="y" :transform="translate(0.5, -y)">
              <path
                d="M-.15.45V-.29L0-.51 .15-.29V.45Z"
                :fill="panes(i + j + f)"
                stroke="#dbc8a7"
                stroke-width=".076"
              />
              <path
                d="M-.22-.31 0-.56 .22-.31M-.24.46H.24"
                fill="none"
                stroke="#e0cfb1"
                stroke-width=".093"
              />
              <path d="M-.074-.114H.074" stroke="#342e2a" stroke-width=".053" />
            </g>
            <g :transform="translate(0, -tower.eave)">
              <rect width="1" height=".86" fill="#f3e5cb" stroke="#823622" stroke-width=".102" />
              <path
                v-if="f === 1"
                d="M.043.026 .956.833M.043.833 .956.026"
                stroke="#983522"
                stroke-width=".093"
              />
              <g v-else>
                <rect
                  x=".29"
                  y=".13"
                  width=".42"
                  height=".57"
                  :fill="panes(f + j)"
                  stroke="#6b311f"
                  stroke-width=".068"
                />
                <path d="M.5.13V.7M.29.34H.71" stroke="#512a21" stroke-width=".033" />
              </g>
              <path
                d="M.14.96H.37L.31 1.27H.18ZM.63.96H.86L.82 1.27H.69Z"
                fill="#d8c6a9"
                stroke="#9e8d77"
                stroke-width=".031"
              />
              <rect width="1" height=".46" :fill="paint('shade')" />
              <rect y=".91" width="1" height=".73" :fill="paint('shade')" />
            </g>
          </g>
          <use
            v-for="y in [0.35, 2.95, tower.eave - 0.86]"
            :key="y"
            :href="refId('band')"
            :y="-y"
          />
          <g :transform="translate(0, -tower.eave)">
            <path
              :d="'M-1.385 .242 0 ' + -tower.spire + ' 1.385 .242 .568 .671H-.568Z'"
              :fill="paint('slate')"
              stroke="#1b3045"
              stroke-width=".037"
            />
            <path
              v-if="snow"
              :d="'M-1.385 .242 0 ' + -tower.spire + ' 1.385 .242 .568 .671H-.568Z'"
              fill="#eff5fa"
              :opacity="snow"
            />
            <path
              v-for="i in 6"
              :key="i"
              :transform="translate(0, (-tower.spire * i) / 7) + ' scale(' + (1 - i / 7) + ')'"
              d="M-1.38.242 -.568.671H.568L1.38.242"
              fill="none"
              :stroke="snow ? '#d4e4ef' : '#738699'"
              opacity=".54"
              stroke-width=".059"
            />
            <path
              d="M-1.389.231 -.568.657H.568L1.389.231"
              stroke="#182941"
              fill="none"
              stroke-width=".112"
            />
          </g>
          <g :transform="translate(0, -tower.peak)">
            <path d="M0 .11V-.41" stroke="#7b562a" stroke-width=".075" />
            <circle cy="-.14" r=".106" fill="#edb34d" />
            <g v-if="tower.z < 0">
              <path d="M0-.3V-.882" stroke="#513e35" stroke-width=".057" />
              <path
                d="M.027-.835Q.285-.964 .572-.79T1.02-.827L.864-.55 1.005-.339Q.761-.217 .525-.383T.027-.413Z"
                fill="#ad3d25"
              />
              <path d="M.166-.794V-.471M.31-.762V-.493" stroke="#efbc58" stroke-width=".052" />
            </g>
          </g>
        </g>
        <g :id="uid + 'lancet'">
          <path
            d="M-.62 0V-1.73L0-2.084 .62-1.73V0Z"
            fill="none"
            stroke="#dbcbb5"
            stroke-width=".148"
          />
          <path
            d="M-.53-1.79 0-2.024 .53-1.79M-.693.01H.693"
            fill="none"
            stroke="#846344"
            stroke-width=".071"
          />
          <path
            d="M-.526-.077V-1.42L-.278-1.788 0-1.42 .278-1.788 .526-1.42V-.077Z"
            stroke="#dccab1"
            stroke-width=".067"
          />
          <path
            d="M-.44-.092V-.562H.339V-.092ZM-.35-.563V-.844H-.221V-.563Z"
            fill="#563726"
            opacity=".62"
          />
          <path d="M-.416-.84H-.14L-.207-1.036H-.351Z" fill="#ffe5ae" />
          <path
            v-if="plan.radiator"
            d="M.132-.234H.42"
            stroke="#e9ddc9"
            stroke-width=".161"
            stroke-dasharray=".03 .065"
          />
          <path d="M0-1.844V-.084M-.534-1.348H.534" stroke="#d7c7b1" stroke-width=".078" />
          <path d="M-.719-.023H.719" stroke="#f2e3ca" stroke-width=".116" />
        </g>
      </defs>

      <ellipse
        v-for="tower in towers"
        :key="'shadow' + tower.x + ',' + tower.z"
        :transform="top(tower.x, 0, tower.z)"
        rx="1.73"
        ry="1.73"
        :fill="paint('base')"
      />
      <use :href="refId('tower0')" />
      <g :transform="side(3.355, 6.279, 3.54)">
        <rect width="6.95" height="6.32" :fill="paint('blocks')" />
        <rect width="6.95" height="6.32" fill="#35414b" opacity=".29" />
        <g v-for="i in 2" :key="i" :transform="translate(0, (i - 1) * 3.16)">
          <rect x=".51" y=".11" width="5.77" height="1.29" :fill="paint('shade')" />
          <path d="M.713.105H6.21" stroke="#d4c2aa" stroke-width=".177" />
          <path d="M.713.199H6.21" stroke="#655040" stroke-width=".064" />
          <path
            v-for="n in 9"
            :key="n"
            :d="'M' + (1.11 + n * 0.462) + ' .212h.262l-.041.264h-.168Z'"
            fill="#dbc9ab"
            stroke="#8f7a60"
            stroke-width=".025"
          />
          <use
            v-for="n in 2"
            :key="'glass' + n"
            :href="refId('lancet')"
            :fill="panes(i + n)"
            :transform="translate(2.284 + (n - 1) * 2.354, 2.41)"
          />
        </g>
        <g transform="translate(3.46 .41)">
          <path
            d="M-.438 0H.438V2.05L0 2.384-.438 2.05Z"
            fill="#a33b23"
            stroke="#dbac56"
            stroke-width=".064"
          />
          <path d="M-.577 0H.577" stroke="#d5aa5c" stroke-width=".098" />
          <path
            d="M-.39.467H.39V1.19Q.385 1.5 0 1.683Q-.385 1.5-.39 1.19Z"
            fill="#17344c"
            stroke="#e7b063"
            stroke-width=".065"
          />
          <path
            d="M-.269.993 0 .761 .269.993M-.269 1.268 0 1.047 .269 1.268"
            fill="none"
            stroke="#f6ce70"
            stroke-width=".073"
          />
        </g>
      </g>
      <g :transform="front(0, 0, 3.69)">
        <rect x="-3.28" y="-6.223" width="6.56" height="6.223" :fill="paint('blocks')" />
        <rect x="-2.216" y="-6.222" width="4.432" height="3.046" fill="#efe3ca" />
        <g v-for="i in 3" :key="i" :transform="translate((i - 2) * 1.478, -5.75)">
          <path
            d="M-.39 0H.39V2.396H-.39Z"
            :fill="panes(i - 1)"
            stroke="#d3bf9e"
            stroke-width=".125"
          />
          <path
            v-if="i === 2"
            d="M-.31 2.339V1.679Q-.267 1.522-.221 1.522H.238L.31 1.662V2.339Z"
            fill="#8a493b"
            opacity=".7"
          />
          <path
            v-else
            d="M-.311.094H.263L.086 1.436 .244 2.282H-.304Z"
            :fill="i === 1 ? '#864831' : '#36645f'"
            opacity=".45"
          />
          <path d="M-.39 .618H.39M0 0V2.39" stroke="#c3a680" stroke-width=".055" />
          <path d="M-.737-.353V2.518M.737-.353V2.518" stroke="#943922" stroke-width=".141" />
        </g>
        <path
          d="M-2.303-6.066H2.303M-2.303-5.828H2.303M-2.303-3.253H2.303"
          stroke="#89341d"
          stroke-width=".126"
        />
        <path
          d="M-1.077 0V-1.69A1.077 1.077 0 0 1 1.077-1.69V0Z"
          fill="#6c351d"
          stroke="#d1bea0"
          stroke-width=".293"
        />
        <path
          v-for="i in 13"
          :key="'arch' + i"
          :transform="'translate(0 -1.69) rotate(' + ((i - 1) * 180) / 13 + ')'"
          d="M-1-.008H-1.296L-1.253-.296-1-.231Z"
          :fill="i % 2 ? '#beac90' : '#e0cba9'"
        />
        <path
          d="M0 0V-2.573M-.91-.45H.91M-.91-1.382H.91M-.878-2.017H.878"
          stroke="#261f1c"
          stroke-width=".11"
        />
        <rect x="-2.18" y="-3.057" width="4.36" height="1.92" :fill="paint('shade')" />
        <g v-for="sign in [-1, 1]" :key="sign" :transform="'scale(' + sign + ' 1)'">
          <path
            d="M.245 0V-2.582M.495 0V-2.448M.75 0V-2.244"
            stroke="#311c15"
            stroke-width=".031"
          />
          <circle cx=".223" cy="-1.012" r=".09" fill="#efb566" />
          <path
            d="M1.1-.33H1.218M1.1-.62H1.218M1.1-.914H1.218M1.1-1.221H1.218"
            stroke="#776656"
            stroke-width=".038"
          />
          <use :href="refId('lamp')" x="1.67" y="-1.75" />
        </g>
      </g>
      <polygon
        :points="
          polygon(
            [-3.37, 6.25, -3.39],
            [3.37, 6.25, -3.39],
            [3.37, 6.25, 3.71],
            [-3.37, 6.25, 3.71],
          )
        "
        fill="#34495f"
      />
      <rect
        v-if="snow"
        :transform="top(-3.37, 6.26, -3.39)"
        width="6.74"
        height="7.1"
        fill="#e1ebf3"
        :opacity="snow"
      />
      <g v-if="plan.roofSolar" data-part="roof-solar" :transform="rack">
        <rect :width="array[3] * 1.12" height="3.7" fill="#20354b" />
        <use
          v-for="i in array[3] * 2"
          :key="i"
          :href="'#' + id + 'panel'"
          :transform="
            translate(((i - 1) % array[3]) * 1.12, i > array[3] ? 1.86 : 0) + ' scale(1.1 1.83)'
          "
        />
      </g>
      <g v-for="i in 7" :key="i">
        <g v-for="z in [-3.35, 3.65]" :key="z">
          <rect
            :transform="front((i - 4) * 0.611 - 0.19, 6.603, z + 0.145)"
            width=".38"
            height=".35"
            fill="#bcaa8d"
          />
          <rect
            :transform="side((i - 4) * 0.611 + 0.19, 6.603, z + 0.145)"
            width=".31"
            height=".35"
            fill="#93846f"
          />
          <rect
            :transform="top((i - 4) * 0.611 - 0.19, 6.603, z - 0.165)"
            width=".38"
            height=".31"
            :fill="snow ? '#f1f8fb' : '#e8d6b7'"
          />
        </g>
        <rect
          :transform="side(3.46, 6.63, (i - 4) * 0.611 + 0.19)"
          width=".38"
          height=".388"
          fill="#a69880"
        />
        <rect
          :transform="top(3.14, 6.63, (i - 4) * 0.611 - 0.19)"
          width=".32"
          height=".38"
          :fill="snow ? '#eef7fa' : '#d9c7aa'"
        />
      </g>
      <use v-for="i in 3" :key="'tower' + i" :href="refId('tower' + i)" />
      <!-- Timber gallery and carved brackets in front of the arched gate. -->
      <rect :transform="top(-1.26, 0.14, 3.846)" width="2.52" height=".703" fill="#ceb997" />
      <g v-for="x in [-1.61, 1.61]" :key="x" :transform="side(x, 3.128, 5.08)">
        <path d="M0 0 1.31 1M0 0H1.31" stroke="#61341e" stroke-width=".177" />
      </g>
      <rect :transform="top(-2.66, 3.25, 3.6)" width="5.32" height="1.617" fill="#b5753f" />
      <g :transform="side(2.588, 4.119, 5.11)">
        <path
          d="M0 0H1.354V.851H0Z M0 .851 1.354 0M0 0 1.354 .851"
          stroke="#6b3820"
          stroke-width=".103"
          fill="none"
        />
        <path d="M0 .958H1.354" stroke="#4a2d1f" stroke-width=".228" />
      </g>
      <g :transform="front(0, 3.25, 5.145)">
        <path d="M-2.66.108H2.66" stroke="#562c19" stroke-width=".25" />
        <path d="M-2.581 0H2.581M-2.581-.861H2.581" stroke="#8f3821" stroke-width=".115" />
        <path
          d="M-2.52-.82 -1.68 0 -.84-.82 0 0 .84-.82 1.68 0 2.52-.82"
          fill="none"
          stroke="#7c4425"
          stroke-width=".082"
        />
        <path
          v-for="n in 13"
          :key="n"
          :d="'M' + (n - 7) * 0.42 + '-.863v.867'"
          stroke="#63371e"
          stroke-width=".081"
        />
        <path d="M-2.586-.902H2.586" stroke="#d39055" stroke-width=".047" />
      </g>
    </g>

    <g v-if="plan.balconyPanels" :transform="railing">
      <g
        v-for="i in plan.balconyPanels"
        :key="i"
        data-part="balcony-panel"
        :transform="translate(1.22 * (i - (plan.balconyPanels + 1) / 2) - 0.6, 0)"
      >
        <path d="M.18-.055V.927M1.02-.055V.927" stroke="#33444a" stroke-width=".073" />
        <use :href="'#' + id + 'panel'" transform="scale(1.2 .952)" />
      </g>
    </g>
  </g>
</template>
