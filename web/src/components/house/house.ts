/** Gabled home with a recessed timber facade and a flat-roofed garage. */
import { CylinderGeometry, ExtrudeGeometry, Group, Path, Shape, type Material } from "three/webgpu";
import { detail, glazing, photovoltaicGlass, surface } from "./materials";
import { box, group, mesh, warmLight, type Point } from "./parts";
import { panelSnow } from "./snow";
import { garage } from "./garage";
import { moveCurtains } from "./details";
import { balcony, residence } from "./residences";
import { homeZ, type Layout, type Motion } from "./layout";
import { interior, gardenWall } from "./facades";
import { rooms } from "./rooms";
import type { Weather } from "@/domain/weather";
import { exposed, snowCover } from "./weather";

const plaster = detail(surface(0xf6f5f1), "plaster");
const trim = surface(0x1e2b3a);
const metal = surface(0x566370);
const zinc = surface(0xa6b1b8);
const stone = detail(surface(0xc2bdb2), "stone");
const cedar = [0xbe7541, 0xd5985b, 0xc4814b, 0xb37043, 0xd38d53].map((c) =>
  detail(surface(c), "wood"),
);

function windowFrame(
  parent: Group,
  glass: Material,
  at: Point,
  width: number,
  height: number,
  panes: number,
) {
  const frame = group(parent, at);
  for (const sign of [-1, 1]) {
    box(frame, trim, [0.09, height, 0.22], [(sign * (width - 0.09)) / 2, 0, 0]);
    box(frame, trim, [width, 0.09, 0.22], [0, (sign * (height - 0.09)) / 2, 0]);
  }
  box(frame, glass, [width - 0.16, height - 0.16, 0.025], [0, 0, 0.05]).castShadow = false;
  for (let i = 1; i < panes; i++) {
    box(frame, trim, [0.075, height, 0.1], [width * (i / panes - 0.5), 0, 0.09]);
  }
  box(frame, stone, [width + 0.12, 0.085, 0.29], [0, -height / 2, 0.045]);
}

function roof(home: Group, weather: Weather, solar: boolean) {
  const angle = Math.atan(0.7);
  const ridge = group(home, [0, 8.84, 0]);
  const covering = exposed(detail(surface(0x394659), "tile"), weather, "metal");
  const snow = snowCover(weather);
  const drift = surface(0xedf6fc);
  const array = new Group();
  for (const sign of [-1, 1]) {
    const slope = group(ridge, [0, 0, 0]);
    slope.rotation.z = -sign * angle;
    box(slope, covering, [5.82, 0.19, 10.96], [sign * 2.88, 0, 0]);
    for (let i = -10; i <= 10; i++) {
      box(slope, metal, [5.76, 0.055, 0.045], [sign * 2.88, 0.11, i * 0.52]);
    }
    // Deep verge and a fine folded edge above the shadow line.
    box(slope, trim, [5.83, 0.29, 0.16], [sign * 2.875, -0.02, 5.48]);
    box(slope, metal, [5.83, 0.05, 0.18], [sign * 2.875, 0.12, 5.48]);
    box(slope, trim, [0.19, 0.2, 11.04], [sign * 5.79, 0, 0]);
    if (snow > 0)
      box(slope, drift, [0.09 + 0.33 * snow, 0.12 * snow, 10.94], [sign * 5.56, 0.151, 0]);
    if (sign === 1) slope.add(array);
  }
  box(ridge, metal, [0.27, 0.17, 11.12], [0, 0.09, 0]);
  if (solar) {
    // Raised mounting rails, aluminium frames and two rows of eight modules.
    const cells = photovoltaicGlass();
    for (const x of [1.32, 2.44, 3.48, 4.6]) {
      box(array, trim, [0.12, 0.12, 9.26], [x, 0.19, 0]);
    }
    for (const x of [1.87, 4.05]) {
      for (let i = 0; i < 8; i++) {
        const module = group(array, [x, 0.26, (i - 3.5) * 1.18]);
        module.rotation.y = Math.PI / 2;
        box(module, zinc, [1.15, 0.09, 2.14], [0, 0, 0]);
        box(module, cells, [1.1, 0.015, 2.08], [0, 0.05, 0]);
        if (snow > 0) panelSnow(module, snow, x - i * 1.18, 1.12, 2.11, 0.058);
      }
    }
  }
  const flue = group(ridge, [-1.6, 0, -2.94]);
  box(flue, plaster, [0.92, 3.2, 0.78], [0, -1.02, 0]);
  box(flue, trim, [1.07, 0.13, 0.93], [0, 0.63, 0]);
  box(flue, metal, [0.74, 0.24, 0.59], [0, 0.8, 0]);
  box(flue, trim, [1.01, 0.08, 0.87], [0, 0.96, 0]);
}

function entrance(home: Group, night: boolean, light: Material, glass: Material) {
  const front = group(home, [0, 0, 4.1]);
  // Vertical cedar battens follow the gable up to the soffit.
  for (let i = -21; i <= 21; i++) {
    const x = i * 0.176;
    const h = 8.48 - Math.abs(x) * 0.7;
    const batten = (base: number, top: number) => {
      if (top > base)
        box(
          front,
          cedar[(i + 21) % cedar.length],
          [0.17, top - base, 0.2],
          [x, (base + top) / 2, 0],
        );
    };
    if ((x >= -0.75 && x <= 3.08) || (x > -3.1 && x < -1.4)) {
      batten(0, 0.36);
      batten(2.74, 3.44);
    } else batten(0, 3.44);
    batten(Math.abs(x) < 2.7 ? 7.72 - Math.abs(x) * 0.7 : 3.44, h + 0.14);
  }
  for (const sign of [-1, 1]) {
    box(front, plaster, [0.48, 5.79, 0.99], [sign * 3.96, 2.9, 0.48]);
  }
  windowFrame(front, glass, [-2.26, 1.53, 0.12], 1.66, 2.52, 1);
  box(front, metal, [1.08, 2.33, 0.09], [-2.44, 1.53, 0.22]);
  box(front, zinc, [0.055, 1.04, 0.09], [-2.07, 1.49, 0.31]);
  for (const x of [-3.34, -1.1, 3.37]) {
    box(front, trim, [0.14, 0.37, 0.15], [x, 2.05, 0.18]);
    box(front, light, [0.13, 0.09, 0.14], [x, 1.86, 0.18]);
    if (night) warmLight(front, [x, 1.63, 0.57], 1.55);
  }
  windowFrame(front, glass, [1.17, 1.55, 0.17], 3.72, 2.45, 3);
  windowFrame(front, glass, [0, 4.61, 0.17], 5.42, 2.39, 4);
  // Upper clerestory set between the two rafters.
  const clerestory = new Shape();
  clerestory.moveTo(-2.71, 0);
  clerestory.lineTo(2.71, 0);
  clerestory.lineTo(0, 1.89);
  clerestory.closePath();
  mesh(
    front,
    new ExtrudeGeometry(clerestory, { depth: 0.09, bevelEnabled: false }),
    glass,
    [0, 5.85, 0.13],
  ).castShadow = false;
  for (const x of [-1.355, 0, 1.355]) {
    const h = 1.95 - Math.abs(x) * 0.7;
    box(front, trim, [0.09, h, 0.13], [x, 5.8 + h / 2, 0.21]);
  }
  for (const sign of [-1, 1]) {
    box(front, trim, [3.4, 0.12, 0.14], [sign * 1.35, 6.81, 0.21]).rotation.z =
      -sign * Math.atan(0.7);
  }

  box(front, trim, [8.52, 0.1, 1.47], [0, 3.04, 0.73]);
  box(front, plaster, [8.56, 0.26, 1.5], [0, 3.2, 0.74]);
  box(front, stone, [7.6, 0.06, 1.34], [0, 3.36, 0.71]);
  box(front, glass, [7.92, 0.91, 0.025], [0, 3.85, 1.34]).castShadow = false;
  for (let i = -3; i <= 3; i++) {
    box(front, metal, [0.05, 1.02, 0.05], [i * 1.32, 3.86, 1.35]);
  }
  box(front, trim, [8, 0.075, 0.08], [0, 4.37, 1.35]);
  for (const x of [-3.96, 3.96]) box(front, trim, [0.08, 0.075, 0.48], [x, 4.37, 1.14]);
  box(front, stone, [8.5, 0.32, 1.76], [0, 0.16, 0.82]);
  for (let i = 0; i < 10; i++) {
    box(front, stone, [0.836, 0.08, 1.82], [0.854 * (i - 4.5), 0.31, 0.82]);
  }
  box(front, stone, [2.56, 0.16, 0.49], [-2.26, 0.08, 1.97]);
}

function opening(wall: Shape, x: number, y: number, width: number, height: number) {
  const hole = new Path();
  hole.moveTo(x - width / 2, y - height / 2);
  hole.lineTo(x - width / 2, y + height / 2);
  hole.lineTo(x + width / 2, y + height / 2);
  hole.lineTo(x + width / 2, y - height / 2);
  hole.closePath();
  wall.holes.push(hole);
}

function gabled(home: Group, glass: Material, light: Material, plan: Layout) {
  const { weather, night } = plan;
  const gable = new Shape();
  if (plan.inspect) {
    const decor = interior(plan, glass);
    gardenWall(home, decor, [0, 0, -4.9], 8.4, 5.8, plaster);
    gardenWall(home, decor, [-4.1, 0, -0.45], 9.1, 5.8, plaster, true);
    box(home, trim, [1.35, 0.78, 0.075], [0, 7.01, -5.04]);
    for (let i = 0; i < 6; i++)
      box(
        home,
        cedar[i % cedar.length],
        [1.39, 0.076, 0.12],
        [0, 6.68 + i * 0.13, -5.09],
      ).rotation.x = 0.28;
    gable.moveTo(-4.2, 5.8);
  } else {
    gable.moveTo(-4.2, 0);
    gable.lineTo(4.2, 0);
  }
  gable.lineTo(4.2, 5.8);
  gable.lineTo(0, 8.74);
  gable.lineTo(-4.2, 5.8);
  gable.closePath();
  mesh(home, new ExtrudeGeometry(gable, { depth: 0.2, bevelEnabled: false }), plaster, [0, 0, -5]);
  if (!plan.inspect) box(home, plaster, [0.2, 5.8, 9.1], [-4.1, 2.9, -0.45]);
  rooms(home, plan);
  entrance(home, night, light, glass);
  const side = group(home, [4.2, 0, 0]);
  side.rotation.y = Math.PI / 2;
  const wall = new Shape();
  wall.moveTo(-5.1, 0);
  wall.lineTo(5, 0);
  wall.lineTo(5, 5.8);
  wall.lineTo(-5.1, 5.8);
  wall.closePath();
  for (const x of [-3.19, -0.08, 3.03]) {
    opening(wall, x, 4.45, 2, 1.53);
    windowFrame(side, glass, [x, 4.45, 0.06], 2.11, 1.64, 2);
  }
  opening(wall, -3.25, 1.47, 1.08, 1.98);
  mesh(
    side,
    new ExtrudeGeometry(wall, { depth: 0.18, bevelEnabled: false }),
    plaster,
    [0, 0, -0.18],
  );
  windowFrame(side, glass, [-3.25, 1.47, 0.07], 1.19, 2.09, 1);
  for (const x of [-4.56, 4.55]) {
    mesh(side, new CylinderGeometry(0.072, 0.072, 5.46, 10), metal, [x, 3.03, 0.09]);
    box(side, metal, [0.16, 0.15, 0.61], [x, 5.61, 0.29]);
  }

  roof(home, weather, plan.roofSolar);
}

export function buildHouse(scene: Group, plan: Layout, motions: Motion[]) {
  const home = group(scene, [plan.homeX, 0, homeZ]);
  const glass = glazing();
  if (plan.weather.icy) glass.roughness = 0.23;
  const light = surface(0xffefd3);
  if (plan.night) light.emissive.set(0xffca74);
  if (plan.shape === "house") gabled(home, glass, light, plan);
  else residence(home, plan, glass);
  balcony(home, plan, glass);
  if (plan.design.garage) garage(scene, light, glass, plan);
  moveCurtains(home, plan, motions);
  return glass;
}
