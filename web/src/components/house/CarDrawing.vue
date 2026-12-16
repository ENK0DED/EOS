<script setup lang="ts">
import { computed, useId } from "vue";
import { vehicleColors, ledColor } from "./indicators";
import { fascia } from "./fascia";
import { snowCover, type Layout } from "./layout";
import type { Point } from "./parts";
import {
  chargePort,
  chargerMount,
  mix,
  parkingHeight,
  profile,
  stations,
  type PatchPoint,
} from "./profiles";
import { front, point, pos, side, top } from "./projection";

const props = defineProps<{ plan: Layout }>();
const id = useId();
const fill = (name: string) => "url(#" + id + name + ")";
const signs = [-1, 1];
const finish = {
  trim: "#1d2732",
  graphite: "#536372",
  rubber: "#101824",
  lens: "#e5faff",
  alloy: "#a9bccb",
  tail: "#ed394b",
};
const cars = computed(() => props.plan.cars.map((_, i) => drawing(props.plan, i)));

// Trace the edges of the same curved panels used by the 3D cars. The SVG
// only needs their visible outlines, with a second layer for the shaded side.
function drawing(plan: Layout, i: number) {
  const car = plan.cars[i];
  const p = profile(car.body);
  const x = plan.stalls[i],
    z = plan.carZ;
  const w = p.width / 2,
    h = p.half;
  const floor = parkingHeight;
  const at = ([u, y, v]: Point) =>
    point(x + u, y + floor, z + v)
      .map((n) => n.toFixed(2))
      .join(",");
  const line = (samples: Point[]) => "M" + samples.map(at).join(" ");
  function border(sample: PatchPoint, rows = 8, cols = 8) {
    return (
      line([
        ...stations(rows, (u) => sample(u, 0)),
        ...stations(cols, (v) => sample(1, v)),
        ...stations(rows, (u) => sample(1 - u, 1)),
        ...stations(cols, (v) => sample(0, 1 - v)),
      ]) + "Z"
    );
  }
  const mirror = (sign: number) => {
    const {
      center: [u, y, v],
    } = p.mirror(sign);
    return pos(x + u, floor + y, z + v);
  };
  const cover = (a: number, b: number) => border((u, v) => p.deck(mix(a, b, u), 2 * v - 1), 24, 12);
  const across = (u: number, v: number) => p.face(1, 2 * u - 1, v);
  const pane = (u: number, v: number) => p.windowAt(1, mix(p.rear, p.front, u), v);
  const shoulder = (u: number, v: number) => p.side(1, 2 * u - 1, v);
  const face = border(across, 16, 8);
  const doors = border(shoulder, 48, 16);
  const hood = cover(p.front, 1);
  const paneCover = (a: number, b: number) =>
    border((u, v) => {
      const t = mix(a, b, u);
      return p.deck(t, (v * 2 - 1) * p.glassWidth(t));
    });
  const roof = paneCover(p.roofBack, p.roofFront);
  const sideGlass = border(pane, 36, 2);
  const screen = paneCover(p.roofFront, p.front);
  const nose = fascia(p, 1);
  const panels = nose.panels.map((panel) => ({
    color: finish[panel.finish],
    path: border(panel.sample, panel.rows, panel.columns),
  }));
  const accents = nose.beads.map((bead) => ({
    color: finish[bead.finish],
    path: line(bead.points),
    width: Math.max(0.152, bead.radius * 23.6),
  }));
  const rails = p.rails ? signs.map((sign) => line(stations(12, (t) => p.rail(sign, t)))) : [];
  const connection = chargePort(plan, i);
  const divider = p.rearDivider;
  const { sillInsert, aerial, rearMarker, sail, blade, bumperSeam, repeater } = p;
  const fin = p.spoilerFin;
  const gutter = line(stations(36, (t) => pane(t, 1)));
  const { sign, outlet, plugged, active, state } = connection;
  const [stand, , faceZ] = outlet;
  const round = p.roundPort?.(sign, plugged);
  const led = ledColor(vehicleColors[state]);
  const [port, portY, portZ] = connection.socket;
  const cable = plugged
    ? "M" +
      point(...outlet) +
      "C" +
      point(stand, 0.08, 2.55) +
      " " +
      point(port + sign * 0.44, 0.2, portZ - 0.48) +
      " " +
      point(port + sign * 0.28, 0.83, portZ) +
      "Q" +
      point(port + sign * 0.23, 0.99, portZ) +
      " " +
      point(port, portY, portZ)
    : "M" + point(...outlet) + "c-4 9 3.8 8.6 1.3-.6";

  return {
    ...car,
    calipers: p.calipers,
    x,
    z,
    h,
    w,
    stand,
    faceZ,
    cable,
    face,
    doors,
    hood,
    roof,
    sideGlass,
    screen,
    panels,
    accents,
    rails,
    plugged,
    active,
    state,
    led,
    spoiler: p.spoilerStyle === "none" ? "" : border(p.spoiler, 2, 12),
    fin: fin ? border((u, v) => fin(1, u, v), 6, 2) : "",
    wheelCenters: p.axles.map(
      (offset) => side(x + w, floor + p.radius, z + offset) + " scale(" + p.radius + ")",
    ),
    spokes: p.spokes,
    machinedRim: p.machinedRim,
    darkRim: p.darkRim,
    handleStyle: p.handles,
    facets: p.facets.map(({ finish: shade, edges }) => ({
      shade: finish[shade],
      points: [
        ...edges.map(([x, y]) => [x, -y]),
        ...edges.map(([, , x, y]) => [x, -y]).reverse(),
      ].join(" "),
    })),
    farWheel: side(x - w + 0.114, floor + p.radius, z + p.axles[1]),
    radius: p.radius,
    port: side(port, portY, portZ),
    roundPort: round ? { recess: border(round.recess), cover: border(round.cover) } : undefined,
    fastback: p.fastback,
    roofStyle: p.roof,
    cladding: p.cladding,
    quarterWidth: p.quarterWidth * 21.6,
    bootLip: p.spoilerStyle === "wing" ? border(p.bootLip, 3, 16) : "",
    brightSkirt: p.rockerFinish === "alloy",
    upperBrake:
      p.spoilerStyle === "wing" ? line(stations(8, (v) => p.spoiler(1, 0.277 + 0.446 * v))) : "",
    boot: cover(-1, p.rear),
    darkHatch: p.darkHatch,
    rearMarker: rearMarker
      ? {
          bezel: border(rearMarker(1, false), 8, 4),
          reflector: border(rearMarker(1, true), 6, 2),
        }
      : undefined,
    rearLight: line(stations(4, (t) => p.rearLight(1, t))),
    bumperSeam: bumperSeam ? line(stations(8, (t) => bumperSeam(1, t))) : "",
    canopy: cover(p.rear, p.front),
    hatch: paneCover(p.rear, p.roofBack),
    steering: front(x - 0.39, floor + p.height - 0.616, z + h * p.front - 0.549),
    seats: signs.map((sign) => front(x + sign * w * 0.43, floor + p.height - 0.218, z + 0.03)),
    dashboard: border(
      (u, v) => [(2 * u - 1) * w * 0.816, p.waist(p.front) - 0.036, h * p.front - 0.39 * v],
      1,
      1,
    ),
    wipers: signs.map((sign) =>
      line(
        stations(6, (t) => p.deck(p.front - 0.05 + 0.012 * t, sign * 0.453 + 0.4 * (2 * t - 1))),
      ),
    ),
    sail: sail ? border((u, v) => sail(1, u, v), 3, 5) : "",
    rearPillar: border((u, v) => p.pillar(1, u, v), 16, 12),
    pillar: line(stations(4, (t) => p.windowAt(1, p.post - 0.028 * t, t))),
    quarter: line(stations(5, (t) => p.quarter(1, t))),
    divider: divider ? line(stations(5, (v) => divider.point(1, v))) : "",
    sill: line(stations(24, (t) => p.windowSill(1, t))),
    gutter,
    brightTrim: p.darkHatch
      ? line(stations(32, (t) => p.deck(mix(p.roofBack, p.front, t), 1)))
      : gutter,
    skirtTrim: p.skirtTrim ? line(stations(18, (u) => p.rocker(1, u, 1))) : "",
    skirt: border((u, v) => p.rocker(1, u, v), 18, 5),
    sillInsert: sillInsert ? border((u, v) => sillInsert(1, u, v), 20, 4) : "",
    aerial: aerial ? border((u, v) => aerial(u, v * 0.5), 10, 3) : p.fin ? border(p.fin, 1, 1) : "",
    blade: blade ? border((u, v) => blade(1, u, v), 12, 2) : "",
    shoulder: line(stations(27, (t) => p.shoulder(1, t))),
    swage: border((u, v) => p.swage(1, u, v), 17, 1),
    repeater: repeater ? border((u, v) => repeater(1, u, v), 2, 1) : "",
    seals: [0, 1, 2].map((i) => line(stations(13, (u) => p.seam(1, i, u)))),
    handles: [0, 1].map((i) => line(stations(4, (u) => p.handle(1, i, u)))),
    mirror: mirror(1),
    slimMirrors: p.slimMirrors,
    farMirror: mirror(-1),
    plate: front(x, nose.plate[1] + floor, z + nose.plate[2]),
    snow: p.drifts(snowCover(plan.weather)).map((drift) => border(drift, 15, 20)),
  };
}
</script>

<template>
  <g v-if="cars.length" stroke-linejoin="round" stroke-linecap="round">
    <defs>
      <linearGradient :id="id + 'sheen'" x1=".2" y1=".15" x2=".82" y2=".84">
        <stop stop-color="#f8ffff" stop-opacity=".07" />
        <stop offset=".328" stop-color="#e4faff" stop-opacity=".26" />
        <stop offset=".329" stop-color="#a8cfeb" stop-opacity=".02" />
        <stop offset="1" stop-color="#0b172b" stop-opacity=".4" />
      </linearGradient>
      <linearGradient :id="id + 'glass'" x2=".28" y2="1">
        <stop :stop-color="plan.night ? '#385371' : '#63849b'" />
        <stop offset=".52" :stop-color="plan.night ? '#19304e' : '#34526a'" />
        <stop offset="1" :stop-color="plan.night ? '#091627' : '#17283c'" />
      </linearGradient>
      <linearGradient :id="id + 'tint'" x2=".5" y2="1">
        <stop :stop-color="plan.night ? '#354e6b' : '#4a6577'" />
        <stop offset="1" :stop-color="plan.night ? '#0c1826' : '#16283c'" />
      </linearGradient>
      <linearGradient :id="id + 'shade'" x1=".42" y1=".36" x2=".59" y2=".68">
        <stop stop-color="#102435" :stop-opacity="plan.night ? 0.46 : 0.19" />
        <stop
          offset=".38"
          :stop-color="plan.night ? '#162739' : '#f8ffff'"
          :stop-opacity="plan.night ? 0.24 : 0.13"
        />
        <stop offset="1" stop-color="#0b1c2f" :stop-opacity="plan.night ? 0.62 : 0.39" />
      </linearGradient>
      <linearGradient :id="id + 'metal'" x2=".65" y2=".92">
        <stop :stop-color="plan.night ? '#23375b' : '#f4ffff'" stop-opacity=".48" />
        <stop offset=".58" :stop-color="plan.night ? '#243554' : '#f4ffff'" stop-opacity=".14" />
        <stop offset="1" :stop-color="plan.night ? '#1f3554' : '#92aabc'" stop-opacity=".13" />
      </linearGradient>
      <radialGradient :id="id + 'tyre'">
        <stop stop-color="#64717d" />
        <stop offset=".63" stop-color="#313a49" />
        <stop offset=".75" stop-color="#111923" />
        <stop offset=".92" stop-color="#252e39" />
        <stop offset="1" stop-color="#101823" />
      </radialGradient>
      <g v-for="(c, i) in cars" :id="id + 'blade' + i" :key="c.vehicle_id">
        <polygon v-for="f in c.facets" :key="f.points" :points="f.points" :fill="f.shade" />
      </g>
      <radialGradient v-for="(c, i) in cars" :id="id + 'charge' + i" :key="c.vehicle_id">
        <stop :stop-color="c.led" stop-opacity=".91" />
        <stop offset="1" :stop-color="c.led" stop-opacity="0" />
      </radialGradient>
      <g :id="id + 'seat'">
        <rect x="-.224" width=".448" y=".158" height=".57" rx=".105" fill="#98a5ac" />
        <rect x="-.122" width=".244" height=".184" rx=".056" fill="#c6cec9" />
      </g>
      <clipPath v-for="(c, i) in cars" :id="id + 'cabin' + i" :key="c.vehicle_id">
        <path :d="c.screen" />
        <path :d="c.sideGlass" />
        <path v-if="c.roofStyle === 'glass'" :d="c.roof" />
      </clipPath>
      <clipPath v-for="(c, i) in cars" :id="id + 'body' + i" :key="c.vehicle_id">
        <path :d="c.face" />
        <path :d="c.hood" />
        <path :d="c.doors" />
      </clipPath>
      <g :id="id + 'stand'">
        <rect x="-.143" y="1.73" width=".286" height=".103" rx=".024" fill="#83919b" />
        <path d="M-.085 .589H.085V1.75H-.085Z" fill="#1c2f40" />
        <rect
          x="-.248"
          width=".498"
          height=".721"
          rx=".089"
          fill="#f3f5ef"
          stroke="#8595a3"
          stroke-width=".023"
        />
        <rect x="-.185" y=".153" width=".37" height=".211" rx=".038" fill="#1c2f40" />
        <path d="M-.084 .52H.084" stroke="#9ca9b0" stroke-width=".033" />
      </g>
    </defs>
    <g
      v-for="(c, i) in cars"
      :key="c.vehicle_id"
      data-part="car"
      :data-body="c.body"
      :data-connected="c.plugged"
      :data-state="c.state"
    >
      <g :transform="top(c.x, 0.066, c.z)">
        <rect
          :x="-c.w - 0.122"
          :y="-c.h - 0.045"
          :width="2 * c.w + 0.37"
          :height="2 * c.h + 0.31"
          rx=".49"
          fill="#132839"
          opacity=".19"
        />
        <rect
          :x="-c.w + 0.053"
          :y="-c.h + 0.135"
          :width="2 * c.w - 0.031"
          :height="2 * c.h - 0.131"
          rx=".36"
          fill="#132839"
          opacity=".34"
        />
      </g>
      <g data-part="charger">
        <rect
          :transform="side(c.stand + 0.23, 1.864, c.faceZ)"
          width=".238"
          height=".686"
          rx=".048"
          fill="#a2b3be"
        />
        <g :transform="front(c.stand, chargerMount.centerY + chargerMount.height / 2, c.faceZ)">
          <use :href="'#' + id + 'stand'" />
          <path d="M-.096 .254H.096" :stroke="c.led" stroke-width=".074" />
          <ellipse v-if="c.active" cy=".254" rx=".38" ry=".3" :fill="fill('charge' + i)" />
        </g>
        <path
          v-if="i === 0 || !c.plugged"
          :d="c.cable"
          fill="none"
          stroke="#192634"
          stroke-width=".731"
        />
      </g>
      <circle :transform="c.farWheel" :r="c.radius" fill="#111923" />
      <ellipse
        :transform="c.farMirror"
        rx="1.55"
        ry=".98"
        :fill="c.paint"
        stroke="#263949"
        stroke-width=".24"
      />
      <g :fill="c.paint" stroke="#203142" stroke-opacity=".46" stroke-width=".28">
        <path :d="c.boot" :fill="c.darkHatch ? '#192838' : c.paint" />
        <path :d="c.doors" />
        <path :d="c.face" stroke="none" />
        <path :d="c.hood" />
      </g>
      <path :d="c.doors" :fill="fill('shade')" />
      <path :d="c.face" fill="#122434" :opacity="plan.night ? 0.36 : 0.113" />
      <path :d="c.hood" :fill="fill('metal')" />
      <path :d="c.hood" :fill="fill('sheen')" opacity=".31" />
      <path :d="c.swage" fill="#ecfaff" :opacity="plan.night ? 0.055 : 0.163" />
      <path :d="c.shoulder" fill="none" stroke="#f6fbff" stroke-width=".239" opacity=".42" />
      <path v-if="c.repeater" :d="c.repeater" fill="#192838" />
      <g stroke="#203547" fill="none">
        <path v-for="d in c.seals" :key="d" :d="d" stroke-width=".262" opacity=".67" />
        <path
          v-for="d in c.handles"
          :key="d"
          :d="d"
          :stroke-width="c.handleStyle === 'recessed' ? 0.764 : 0.576"
        />
        <path
          v-for="d in c.handleStyle === 'black' ? [] : c.handles"
          :key="d + 'inset'"
          :d="d"
          :stroke="c.handleStyle !== 'alloy' ? c.paint : '#dee8e9'"
          :transform="c.handleStyle === 'recessed' ? 'translate(0 -.152)' : undefined"
          :stroke-width="c.handleStyle === 'flush' ? 0.28 : 0.188"
        />
        <path v-if="c.sillInsert" :d="c.sillInsert" fill="#536372" stroke-width=".14" />
        <path :d="c.skirt" :fill="c.brightSkirt ? '#c3cbd2' : '#192838'" stroke-width=".14" />
        <path v-if="c.blade" :d="c.blade" fill="#75889a" stroke="none" />
        <path v-if="c.skirtTrim" :d="c.skirtTrim" stroke="#b5c3ca" stroke-width=".26" />
        <path v-if="c.bumperSeam" :d="c.bumperSeam" stroke-width=".161" opacity=".61" />
        <g v-if="c.rearMarker" stroke="none">
          <path :d="c.rearMarker.bezel" fill="#171d27" />
          <path :d="c.rearMarker.reflector" fill="#e72f44" />
        </g>
        <path v-else :d="c.rearLight" stroke="#af2339" stroke-width=".61" />
      </g>
      <g v-for="(wheel, axle) in c.wheelCenters" :key="wheel" :transform="wheel">
        <path
          d="M-.962 .534Q-1.09 .341-1.09 0A1.09 1.09 0 0 1 1.09 0Q1.09 .341.962 .534"
          fill="#0c141e"
          :stroke="c.cladding ? '#222b38' : c.paint"
          :stroke-width="c.cladding ? 0.155 : 0.074"
        />
        <path
          d="M-.995 .46Q-1.11 .26-1.11 0A1.11 1.11 0 0 1 1.11 0"
          fill="none"
          stroke="#edf9ff"
          stroke-width=".046"
          opacity=".53"
        />
        <circle cx="-.193" r=".958" fill="#111923" />
        <circle r="1" :fill="fill('tyre')" />
        <circle
          :r="c.machinedRim ? 0.73 : 0.686"
          :stroke="c.darkRim ? '#526373' : '#b1c1ce'"
          :stroke-width="c.machinedRim ? 0.047 : 0.059"
          fill="#111a24"
        />
        <g v-if="c.calipers" :transform="axle ? undefined : 'scale(-1 1)'">
          <circle r=".52" fill="#536372" />
          <circle r=".31" fill="#1d2732" />
          <path d="M.309-.128L.523-.216A.566.566 0 0 1 .523.216L.309.128Z" fill="#2353a7" />
        </g>
        <use
          v-for="n in c.spokes"
          :key="n"
          :href="'#' + id + 'blade' + i"
          :transform="'rotate(' + (360 * n) / c.spokes + ')'"
        />
        <circle r=".118" fill="#2b3441" stroke="#879aaa" stroke-width=".023" />
      </g>
      <path :d="c.canopy" :fill="c.paint" />
      <path :d="c.hatch" :fill="fill('glass')" />
      <path v-if="c.bootLip" :d="c.bootLip" fill="#142331" />
      <path v-if="c.spoiler" :d="c.spoiler" fill="#253646" stroke="#112337" stroke-width=".34" />
      <path v-if="c.upperBrake" :d="c.upperBrake" stroke="#dd3441" stroke-width=".32" />

      <path
        :d="c.roof"
        :fill="
          c.roofStyle === 'glass' ? fill('tint') : c.roofStyle === 'paint' ? c.paint : '#1f3143'
        "
        stroke="#162b40"
        stroke-width=".293"
      />
      <path :d="c.screen" :fill="fill('glass')" stroke="#132839" stroke-width=".393" />
      <path :d="c.sideGlass" :fill="fill('tint')" stroke="#203347" stroke-width=".321" />
      <g :clip-path="fill('cabin' + i)" opacity=".187">
        <use v-for="seat in c.seats" :key="seat" :href="'#' + id + 'seat'" :transform="seat" />
        <path :d="c.dashboard" fill="#101b29" />
        <g :transform="c.steering" stroke="#081524" stroke-width=".047" fill="none">
          <circle r=".15" />
          <path d="M-.15 0H.15M0 0V.15" />
        </g>
      </g>
      <path :d="c.screen" :fill="fill('sheen')" opacity=".72" />
      <path :d="c.sideGlass" :fill="fill('sheen')" opacity=".55" />
      <path :d="c.roof" :fill="fill('sheen')" opacity=".35" />
      <path v-if="c.aerial" :d="c.aerial" fill="#1d2732" stroke="#142331" stroke-width=".12" />
      <path
        v-for="wiper in c.wipers"
        :key="wiper"
        :d="wiper"
        fill="none"
        stroke="#102231"
        stroke-width=".26"
      />
      <path :d="c.rearPillar" :fill="c.paint" />
      <path v-if="c.sail" :d="c.sail" fill="#192735" />
      <path :d="c.rearPillar" :fill="fill('shade')" />
      <path v-if="c.fin" :d="c.fin" fill="#192838" />
      <g fill="none">
        <path :d="c.pillar" stroke="#162434" stroke-width=".878" />
        <path :d="c.quarter" stroke="#152736" :stroke-width="c.quarterWidth" />
        <path v-if="c.divider" :d="c.divider" stroke="#162434" stroke-width=".306" />
        <path :d="c.sill" stroke="#142230" stroke-width=".395" />
        <path :d="c.gutter" :stroke="c.fastback ? c.paint : '#172535'" stroke-width=".78" />
        <path
          :d="c.brightTrim"
          stroke="#e9f4f9"
          opacity=".65"
          :stroke-width="c.fastback ? 0.162 : 0.425"
        />
        <g v-for="d in c.rails" :key="d">
          <path :d="d" stroke="#33485c" stroke-width=".65" />
          <path :d="d" stroke="#d3dee6" stroke-width=".42" transform="translate(0 -.16)" />
        </g>
      </g>
      <g :transform="c.mirror">
        <path d="M-1.01 .42Q-.35 .66 .29 0" stroke="#1b2b3c" stroke-width=".681" />
        <path d="M-1.43-.13Q-1.29.78-.05.95Q1.44 1.17 1.56-.19L.3-.89Z" fill="#192633" />
        <path
          d="M-1.43-.13Q-1.57-1.15-.33-.99L1.22-.68Q1.66-.51 1.54-.1Q.68.44-.42.17Z"
          :fill="c.paint"
          stroke="#152330"
          stroke-width=".261"
        />
        <path
          v-if="c.slimMirrors"
          d="M-1.05.26L.79.68L1.16.58"
          stroke="#192637"
          stroke-width=".33"
        />
        <path v-else d="M-.87 .018Q.39 .39 1.39-.025" stroke="#eaf9fa" stroke-width=".261" />
      </g>
      <g :clip-path="fill('body' + i)">
        <path v-for="panel in c.panels" :key="panel.path" :d="panel.path" :fill="panel.color" />
        <path
          v-for="a in c.accents"
          :key="a.path"
          :d="a.path"
          :stroke="a.color"
          :stroke-width="a.width"
          fill="none"
        />
      </g>
      <g :transform="c.plate">
        <rect
          x="-.269"
          y="-.066"
          width=".538"
          height=".132"
          rx=".025"
          fill="#eef2ef"
          stroke="#142233"
          stroke-width=".03"
        />
        <rect x="-.255" y="-.047" width=".062" height=".094" fill="#3968ba" />
      </g>
      <path
        v-for="d in c.snow"
        :key="d"
        :d="d"
        fill="#eef7ff"
        stroke="#cedfe9"
        stroke-width=".25"
      />
      <g v-if="i === 1">
        <g v-if="c.roundPort" stroke="#172434" stroke-width=".138">
          <path :d="c.roundPort.recess" fill="#172434" />
          <path :d="c.roundPort.cover" :fill="c.paint" />
        </g>
        <g v-else :transform="c.port">
          <rect
            x="-.09"
            y="-.08"
            width=".18"
            height=".16"
            rx=".033"
            :fill="c.plugged ? '#172434' : c.paint"
            stroke="#172434"
            stroke-width=".014"
          />
          <path
            v-if="c.plugged"
            d="M-.09-.08L-.036-.166H.144L.09-.08Z"
            :fill="c.paint"
            stroke="#1b2b3c"
            stroke-width=".014"
          />
        </g>
        <g v-if="c.plugged" fill="none">
          <path :d="c.cable" stroke="#192634" stroke-width=".731" />
          <path :transform="c.port" d="M0 0L.186.153" stroke="#202937" stroke-width=".122" />
          <path :transform="c.port" d="M.122.105L.138.113" :stroke="c.led" stroke-width=".105" />
          <circle
            v-if="c.active"
            :transform="c.port"
            cx=".116"
            cy=".113"
            r=".244"
            :fill="fill('charge' + i)"
          />
        </g>
      </g>
    </g>
  </g>
</template>
