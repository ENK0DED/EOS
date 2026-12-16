<script setup lang="ts">
import { computed } from "vue";
import { type Layout, snowCover } from "./layout";
import { front, side, top, pos, polygon } from "./projection";

const { plan: p, id } = defineProps<{ plan: Layout; id: string }>();
const paint = (key: string) => "url(#" + id + key + ")";
const link = (key: string) => "#" + id + key;
const snow = computed(() => snowCover(p.weather));
const gable = computed(() => p.shape === "house");
const apartment = computed(() => p.shape === "apartment");
const villa = computed(() => p.shape === "villa");
const row = computed(() => p.shape === "row");
const bungalow = computed(() => p.shape === "bungalow");
const light = (index: number) => p.lamps[index % 3] > 0.3;
const iron = "#26374c";
const snowyRoof = computed(() => (snow.value > 0.5 ? "#e1ebf3" : paint("roof")));
const rail = computed(() => p.balconyMount);

// Each block is an independent storey or wing with its own footprint, elevation and opening rhythm.
function block(
  left: number,
  right: number,
  base: number,
  height: number,
  z: number,
  fill: string,
  count: number,
  door: number,
  depth = z + 4.05,
) {
  return {
    left,
    right,
    base,
    height,
    z,
    fill,
    count,
    door,
    depth,
    width: right - left,
    top: base + height,
  };
}
const blocks = computed(() => {
  if (row.value)
    return [
      block(-4.2, -1.4, 0, 5.95, 3.75, "#75a4b2", 2, 0),
      block(-1.4, 1.4, 0, 6.4, 4.2, "#d6815e", 2, 0),
      block(1.4, 4.2, 0, 5.95, 3.8, "#edc781", 2, 0),
    ];
  if (bungalow.value)
    return [
      block(-4.2, -1.4, 0, 3.5, 4.2, "#a4bfaf", 1, 0),
      block(-1.4, 4.2, 0, 3.15, 2.45, paint("front"), 2, -1),
    ];
  if (villa.value)
    return [
      block(-4.2, 4.2, 0, 3.1, 3.85, paint("front"), 3, 0),
      block(-4.2, 3.14, 3.1, 3.1, 3.02, paint("front"), 3, -1),
    ];
  if (apartment.value) return [block(-4.2, 4.2, 0, 10.06, 4.07, paint("larch"), 4, 1)];
  return [block(-4.2, 4.2, 0, 5.8, 4.15, paint("wood"), 0, -1, 9.15)];
});
const stories = computed(() => (apartment.value ? 4 : row.value ? 2 : 1));
const floors = computed(() =>
  blocks.value.map((b, k) =>
    Array.from({ length: stories.value }, (_, i) => {
      const h = b.height / stories.value;
      const count = row.value && i ? 1 : b.count;
      const countSide = apartment.value ? 4 : 3;
      const roomWidth = b.width / Math.max(1, count);
      const height = row.value ? 1.57 : apartment.value ? 1.77 : 2.26;
      const wide = roomWidth * (row.value ? 0.69 : apartment.value ? 0.74 : 0.89);
      const glazing = (index: number) => link("room" + (index % 3));
      return {
        height: h,
        offset: b.base + h * (i + 1),
        windows: Array.from({ length: count }, (_, j) => ({
          x: roomWidth * (j + 0.5),
          w: wide,
          h: height,
          door: j === b.door && i === 0,
          room: glazing(k + i + j),
        })),
        windowsSide: Array.from({ length: countSide }, (_, j) => ({
          x: (b.depth * (j + 0.5)) / countSide,
          w: (b.depth / countSide) * (villa.value ? 0.91 : 0.66),
          h: height,
          room: glazing(2 + k + i + j),
        })),
      };
    }),
  ),
);
const balconies = computed(() => {
  if (apartment.value)
    return [
      [0.86, 2.55, 5.17, 5.53],
      [-1.78, 5.04, 5.17, 4.29],
      [1.56, 7.53, 5.17, 4.29],
    ];
  if (row.value && p.balconyPanels) return [[0, 3.05, 5.15, 5.28]];
  if (gable.value) return [[0, 3.44, 5.46, 8.48]];
  if (bungalow.value) return [[1.4, 0.2, 5.18, 5.44]];
  return [];
});
const incline = (x: number, y: number, z: number) =>
  pos(x, y, z) + " matrix(9.36 -4.42 9.36 12.68 0 0)";
</script>

<template>
  <g>
    <defs>
      <linearGradient :id="id + 'lit'" x2=".28" y2="1">
        <stop stop-color="#f8974d" /><stop offset=".58" stop-color="#ffe2a2" /><stop
          offset="1"
          stop-color="#bb6e42"
        />
      </linearGradient>
      <pattern :id="id + 'larch'" width="1" height=".29" patternUnits="userSpaceOnUse">
        <rect width="1" height=".29" fill="#d7a671" />
        <path d="M0 .03h1" stroke="#9e6843" stroke-width=".046" />
        <path d="M0 .126h1" stroke="#f8c08f" stroke-width=".049" />
      </pattern>
      <!-- A framed one-metre symbol can be used for a sash or a full-height picture window. -->
      <g v-for="i in [0, 1, 2]" :id="id + 'room' + i" :key="i">
        <rect width="1" height="1" :fill="iron" />
        <rect
          x=".044"
          y=".052"
          width=".912"
          height=".896"
          :fill="paint(light(i) ? 'lit' : 'glass')"
        />
        <g :opacity="light(i) ? 0.9 : 0.62">
          <path
            v-if="i === 0"
            d="M.12 .92V.64Q.12 .55 .21 .55H.72Q.8 .55 .8 .67V.92Z"
            fill="#c27f61"
          />
          <path v-if="i === 0" d="M.11 .7h.75v.14H.11Z" fill="#edd6b8" />
          <path v-if="i === 1" d="M.6 .29h.21v.62H.6zM.2 .78h.41v.13H.2z" fill="#a2bcab" />
          <path v-if="i === 2" d="M.15 .52h.19v.41H.15zM.24 .79h.54v.12H.24Z" fill="#587280" />
          <path d="M.35 .05v.19" stroke="#253447" stroke-width=".025" />
          <path d="M.295 .2h.11l.07 .145h-.25Z" :fill="light(i) ? '#fff5ce' : '#f5d394'" />
          <path d="M.059 .05h.112L.13 .6l.06 .31H.059Z" fill="#e1e6e5" opacity=".69" />
        </g>
        <path
          v-if="p.radiator"
          data-part="radiator"
          d="M.57 .834h.309"
          stroke="#f4eee3"
          stroke-width=".119"
          stroke-dasharray=".041 .011"
        />
        <path d="M.065 .07H.8L.28 .93H.065Z" fill="#d4f3ff" opacity=".1" />
        <path d="M.5 .02v.96M.035 .13h.934" :stroke="iron" stroke-width=".036" />
        <path d="M-.035 1.01h1.07" stroke="#edf0ed" stroke-width=".064" />
      </g>
      <g :id="id + 'door'">
        <rect width="1" height="1" fill="#1e3346" />
        <rect x=".07" y=".038" width=".67" height=".944" :fill="row ? '#8f402c' : paint('metal')" />
        <rect x=".79" y=".042" width=".165" height=".92" :fill="paint(p.night ? 'lit' : 'glass')" />
        <path d="M.598 .39V.69" stroke="#e4e6df" stroke-width=".049" />
        <path d="M-.11 1h1.23" stroke="#acafb2" stroke-width=".069" />
      </g>
      <g :id="id + 'cap'">
        <rect width="1" height="1" :fill="paint('metal')" />
        <rect x=".018" y=".024" width=".964" height=".951" :fill="snowyRoof" />
        <path d="M.027 .959V.034H.98" fill="none" stroke="#aab8c3" stroke-width=".009" />
      </g>
    </defs>

    <g v-for="(b, k) in blocks" :key="k">
      <g :transform="side(b.right, b.top, b.z)">
        <rect
          :width="b.depth"
          :height="b.height"
          :fill="row || apartment ? b.fill : paint('side')"
        />
        <rect
          v-if="row || apartment"
          :width="b.depth"
          :height="b.height"
          fill="#163a58"
          opacity=".19"
        />
        <rect :width="b.depth" :height="0.32" fill="#0b263e" opacity=".23" />
        <rect :width="b.depth" :y="b.height - 0.27" height=".27" fill="#7b8998" opacity=".67" />
        <template v-if="gable">
          <use
            v-for="j in [0, 1, 2]"
            :key="j"
            :href="link('room' + ((j + 1) % 3))"
            :transform="'translate(' + (j * 3.06 + 0.45) + ' .52) scale(2.07 1.63)'"
          />
          <use :href="link('room2')" transform="translate(.46 3.28) scale(1.2 2.12)" />
          <path d="M.22 0v5.77M8.94 0v5.77" :stroke="iron" stroke-width=".14" />
        </template>
        <template v-else-if="k === blocks.length - 1 || villa">
          <g
            v-for="(floor, i) in floors[k]"
            :key="i"
            :transform="'translate(0 ' + (b.top - floor.offset) + ')'"
          >
            <use
              v-for="w in floor.windowsSide"
              :key="w.x"
              :href="w.room"
              :transform="'translate(' + (w.x - w.w / 2) + ' .42) scale(' + w.w + ' ' + w.h + ')'"
            />
            <rect
              v-if="row || apartment"
              :width="b.depth"
              height=".13"
              :fill="row ? '#fff5ce' : '#83482c'"
            />
          </g>
          <rect
            v-if="villa && k === 1"
            :x="b.depth - 1.6"
            width="1.6"
            :height="b.height"
            :fill="paint('wood')"
          />
        </template>
      </g>
      <g :transform="front(b.left, b.top, b.z)">
        <rect :width="b.width" :height="b.height" :fill="b.fill" />
        <rect :width="b.width" height=".32" fill="#20354e" opacity=".16" />
        <rect :width="b.width" :y="b.height - 0.234" height=".234" fill="#9ba8b5" />
        <template v-if="gable">
          <path d="M0 .04 4.2 -2.94 8.4 .04Z" :fill="b.fill" />
          <use :href="link('door')" transform="translate(1.1 3.07) scale(1.66 2.5)" />
          <use :href="link('room0')" transform="translate(3.49 3.03) scale(3.72 2.48)" />
          <path d="M5.97 3.04v2.39M4.72 3.04v2.4" :stroke="iron" stroke-width=".068" />
          <use :href="link('room1')" transform="translate(1.49 0) scale(2.71 2.39)" />
          <use :href="link('room2')" transform="translate(4.2 0) scale(2.71 2.39)" />
          <path
            d="M1.49 .01 4.2 -1.93 6.91 .01Z"
            :fill="paint(p.night ? 'lit' : 'glass')"
            :stroke="iron"
            stroke-width=".1"
          />
          <path d="M2.845 -.936V0M4.2 -1.93V0M5.555 -.936V0" :stroke="iron" stroke-width=".085" />
          <rect
            v-for="x in [0, 7.94]"
            :key="x"
            :x="x"
            width=".46"
            height="5.8"
            :fill="paint('front')"
          />
          <g v-for="x in [0.76, 3.12, 7.62]" :key="x">
            <rect :x="x" y="3.42" width=".17" height=".38" :fill="iron" />
            <rect :x="x" y="3.78" width=".17" height=".13" fill="#ffe1a3" />
          </g>
        </template>
        <template v-else>
          <g
            v-for="(floor, i) in floors[k]"
            :key="i"
            :transform="'translate(0 ' + (b.top - floor.offset) + ')'"
          >
            <g v-for="w in floor.windows" :key="w.x">
              <use
                v-if="w.door"
                data-part="entry"
                :href="link('door')"
                :transform="
                  'translate(' + (w.x - 0.58) + ' ' + (floor.height - 2.27) + ') scale(1.16 2.21)'
                "
              />
              <use
                v-else
                :href="w.room"
                :transform="'translate(' + (w.x - w.w / 2) + ' .41) scale(' + w.w + ' ' + w.h + ')'"
              />
            </g>
            <rect
              v-if="row || apartment"
              :width="b.width"
              height=".13"
              :fill="row ? '#fff5ce' : '#8a492b'"
            />
            <rect
              v-if="row"
              :x="b.width - 0.135"
              width=".078"
              :height="floor.height"
              fill="#475664"
            />
          </g>
        </template>
      </g>
      <template v-if="!gable">
        <use
          :href="link('cap')"
          :transform="
            top(b.left - 0.1, b.top + 0.07, b.z - b.depth - 0.2) +
            ' scale(' +
            (b.width + 0.2) +
            ' ' +
            (b.depth + 0.4) +
            ')'
          "
        />
        <rect
          :transform="front(b.left - 0.1, b.top + 0.08, b.z + 0.2)"
          :width="b.width + 0.2"
          height=".21"
          :fill="row || villa ? '#fffcf0' : iron"
        />
        <rect
          :transform="side(b.right + 0.1, b.top + 0.08, b.z + 0.2)"
          :width="b.depth + 0.4"
          height=".21"
          :fill="villa ? '#d7e3ed' : iron"
        />
      </template>
    </g>
    <g v-if="gable">
      <g :transform="front(-4.74, 8.84, 5.48)">
        <path d="M0 3.318 4.74 0 9.48 3.318V3.64L4.74 .373 0 3.64Z" :fill="iron" />
        <path d="M0 3.318 4.74 0 9.48 3.318" stroke="#8998a9" stroke-width=".07" fill="none" />
      </g>
      <g :transform="incline(0, 8.84, 5.48)">
        <rect width="10.96" height="4.74" :fill="snowyRoof" stroke="#142537" stroke-width=".18" />
        <path
          v-for="i in 20"
          :key="i"
          :d="'M' + 0.522 * i + ' 0v4.72'"
          stroke="#8595a8"
          stroke-width=".038"
        />
        <rect y="4.69" width="10.96" height=".17" :fill="iron" />
        <rect width="10.96" height=".109" fill="#778696" />
        <g v-if="p.roofSolar" data-part="roof-solar">
          <rect x=".71" y=".6" width="9.52" height="3.62" fill="#152233" />
          <g v-for="r in [0, 1]" :key="r">
            <use
              v-for="i in 8"
              :key="i"
              :href="link('panel')"
              :transform="
                'translate(' +
                (0.768 + (i - 1) * 1.18) +
                ' ' +
                (0.59 + r * 1.78) +
                ') scale(1.14 1.74)'
              "
            />
          </g>
        </g>
      </g>
      <g :transform="pos(-1.6, 9.44, -2.94)">
        <path d="M-8 0 0 4V20L-8 17Z" fill="#e4e5e3" />
        <path d="M0 4 8 0V15L0 20Z" fill="#96aabc" />
        <path d="M-8 0 0 -4 8 0 0 4Z" :fill="iron" stroke="#5d7488" />
        <path d="M-7 -3 0 -6 7 -3 0 0Z" fill="#47596a" />
      </g>
    </g>
    <g v-else>
      <g
        v-if="villa || apartment"
        :transform="pos(villa ? -2.8 : -1.96, villa ? 6.95 : 10.85, villa ? -2.8 : -2.41)"
      >
        <g :transform="villa ? 'scale(.67)' : 'scale(1.26)'">
          <path d="M-14 0 2 7V14L-14 7Z" :fill="villa ? '#b05138' : '#aebbca'" />
          <path d="M2 7 14 2V9L2 14Z" :fill="villa ? '#713a32' : '#8297ac'" />
          <path d="M-14 0 -2 -5 14 2 2 7Z" :fill="iron" stroke="#66819c" />
        </g>
      </g>
      <g v-if="p.roofSolar" data-part="roof-solar">
        <g
          v-for="[x, y, z, n] in p.arrays"
          :key="x"
          :transform="pos(x - n * 0.56, y + 0.68, z - 1.86) + ' matrix(9.36 4.42 -9.36 6.19 0 0)'"
        >
          <rect x=".046" y=".117" :width="n * 1.12" height="3.75" fill="#0b1528" opacity=".51" />
          <g v-for="r in [0, 1]" :key="r">
            <use
              v-for="i in n"
              :key="i"
              :href="link('panel')"
              :transform="'translate(' + (i - 1) * 1.12 + ' ' + r * 1.86 + ') scale(1.1 1.83)'"
            />
          </g>
        </g>
      </g>
    </g>
    <g v-if="bungalow">
      <rect :transform="top(-1.4, 0.2, 2.46)" width="5.67" height="2.85" :fill="paint('larch')" />
      <path
        v-for="x in [-1.23, 4.04]"
        :key="x"
        :transform="front(x, 2.72, 5.08)"
        d="M0 0v2.55"
        :stroke="iron"
        stroke-width=".135"
      />
      <g :transform="top(-1.25, 2.89, 2.53)">
        <rect
          v-for="i in 12"
          :key="i"
          :x="(i - 1) * 0.471"
          width=".128"
          height="2.73"
          fill="#c18a51"
          stroke="#905832"
          stroke-width=".034"
        />
        <rect y="2.58" width="5.45" height=".16" :fill="iron" />
      </g>
    </g>
    <g v-if="villa">
      <rect
        v-for="x in [-4.02, 2.9]"
        :key="x"
        :transform="front(x, 3.08, 4.75)"
        width=".133"
        height="3.08"
        fill="#9c4938"
      />
      <g :transform="top(-4.37, 3.1, -4.26)">
        <path
          d="M0 7.3H7.41V0H8.9V8.02Q8.9 9.51 7.41 9.51H0Z"
          :fill="paint('front')"
          stroke="#e5edf6"
          stroke-width=".21"
        />
        <path
          d="M0 9.55H7.45Q8.97 9.55 8.97 8V0"
          fill="none"
          :stroke="iron"
          stroke-width=".094"
          v-for="y in [0, 0.38, 0.72]"
          :key="y"
          :transform="'translate(' + -y + ' ' + -y + ')'"
        />
      </g>
      <path
        v-for="i in 10"
        :key="i"
        d="M0 0v.88"
        :transform="front((i - 1) * 0.75 - 4.27, 3.96, 5.23)"
        stroke-width=".059"
        :stroke="iron"
      />
    </g>
    <g v-if="apartment">
      <g
        v-for="[y, z] in [
          [5.04, 1.57],
          [7.53, -1.71],
        ]"
        :key="y"
      >
        <rect :transform="top(4.18, y, z - 2.12)" width="1.1" height="4.24" :fill="paint('side')" />
        <rect
          :transform="side(5.28, y + 0.91, z + 2.12)"
          width="4.24"
          height=".91"
          fill="#a6d6e5"
          fill-opacity=".54"
          stroke="#38506a"
          stroke-width=".083"
        />
        <rect :transform="side(5.28, y, z + 2.12)" width="4.24" height=".21" fill="#d7e1eb" />
      </g>
    </g>
    <g v-for="[x, y, z, w] in balconies" :key="y">
      <polygon
        v-if="!bungalow"
        :points="
          polygon(
            [x - w / 2, y, z],
            [x - w / 2, y, z - 1.33],
            [x + w / 2, y, z - 1.33],
            [x + w / 2, y, z],
          )
        "
        fill="#becace"
      />
      <g :transform="front(x - w / 2, y + 0.91, z)">
        <rect :width="w" height=".91" fill="#97ccdc" opacity=".55" />
        <rect :width="w" y=".91" height=".25" :fill="paint('front')" />
        <rect :width="w" y="1.16" height=".09" :fill="iron" />
        <path
          v-for="i in 7"
          :key="i"
          :d="'M' + ((i - 1) * w) / 6 + ' 0v.94'"
          stroke-width=".059"
          :stroke="iron"
        />
        <rect :width="w" height=".085" :fill="iron" />
      </g>
      <rect
        :transform="side(x + w / 2, y + 0.91, z)"
        width="1.32"
        height=".91"
        fill="#85b3c9"
        fill-opacity=".44"
        :stroke="iron"
        stroke-width=".072"
      />
    </g>
    <use
      v-for="i in p.balconyPanels"
      :key="i"
      data-part="balcony-panel"
      :href="link('panel')"
      :transform="
        front(
          rail[0] + (i - 0.5 - p.balconyPanels / 2) * 1.22 - 0.6,
          rail[1] + 0.99,
          rail[2] + 0.16,
        ) + ' scale(1.2 .96)'
      "
    />
  </g>
</template>
