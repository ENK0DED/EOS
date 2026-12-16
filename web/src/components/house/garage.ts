/** Street-facing bays. Each stall, door leaf and charge point shares the driveway's coordinates. */
import { CylinderGeometry, ExtrudeGeometry, Group, Path, Shape, type Material } from "three/webgpu";
import { box, group, mesh, warmLight } from "./parts";
import { garagePitch, garageRidge, type Layout } from "./layout";
import { exposed, snowCover } from "./weather";
import { detail, gravel, surface } from "./materials";
import { ashlar as sandstone } from "./fortress";
import { siding } from "./residences";
import { iron, limestone, chestnut, oak, chalk, red } from "./facades";

const metal = surface(0x5a6775);
const slate = detail(surface(0x354151), "tile");

const frost = surface(0xedf6fc);
const timber = [
  chestnut,
  detail(surface(0x8e4523), "wood"),
  detail(surface(0x9f4f29), "wood"),
  detail(surface(0x824029), "wood"),
];

const bayDepth = 6.06;

function flatRoof(wing: Group, plan: Layout, glass: Material) {
  const { shape, width } = plan;
  const modern = shape === "villa" || shape === "bungalow";
  const overhang = modern ? 0.76 : 0.36;
  const skylights = shape === "house" || modern;
  const deck = (span: number, depth: number, thickness: number, top: number, finish: Material) => {
    if (!skylights) {
      box(wing, finish, [span, thickness, depth], [0, top - thickness / 2, 0]);
      return;
    }
    const slab = new Shape();
    slab.moveTo(-span / 2, -depth / 2);
    slab.lineTo(span / 2, -depth / 2);
    slab.lineTo(span / 2, depth / 2);
    slab.lineTo(-span / 2, depth / 2);
    slab.closePath();
    for (const z of [-1.22, 1.22]) {
      const light = new Path();
      light.moveTo(-0.56, z - 0.73);
      light.lineTo(-0.56, z + 0.73);
      light.lineTo(0.56, z + 0.73);
      light.lineTo(0.56, z - 0.73);
      light.closePath();
      slab.holes.push(light);
    }
    mesh(wing, new ExtrudeGeometry(slab, { depth: thickness, bevelEnabled: false }), finish, [
      0,
      top - thickness,
      0,
    ]).rotation.x = -Math.PI / 2;
  };
  deck(width + overhang, 6.32 + overhang, 0.245, 3.185, shape === "villa" ? chalk : iron);
  deck(width + overhang + 0.03, 6.35 + overhang, 0.065, 3.23, metal);
  deck(width + 0.14, 6.23, 0.045, 3.265, gravel());
  const snow = snowCover(plan.weather);
  if (snow > 0) deck(width + 0.18, 6.27, 0.1 * snow, 3.267 + 0.1 * snow, frost);
  if (skylights && plan.night) {
    const workbench = detail(surface(0xc98950), "wood");
    box(wing, workbench, [width - 0.44, 0.12, 0.78], [0, 0.96, -2.36]);
    warmLight(wing, [0, 2.14, -1.34], 6);
  }
  if (skylights)
    for (const z of [-1.22, 1.22]) {
      for (const sign of [-1, 1]) {
        box(wing, iron, [1.32, 0.16, 0.1], [0, 3.33, z + sign * 0.78]);
        box(wing, iron, [0.1, 0.16, 1.66], [sign * 0.61, 3.33, z]);
      }
      box(wing, glass, [1.18, 0.032, 1.52], [0, 3.41, z]).castShadow = false;
    }
  if (shape === "apartment" || shape === "bungalow") {
    for (let i = 0; i < 34; i++)
      box(wing, oak, [0.085, 2.77, 0.075], [width / 2 + 0.033, 1.55, i * 0.18 - 2.97]);
  }
  if (shape === "row") {
    box(wing, chalk, [width + 0.13, 0.14, 6.21], [0, 2.85, 0]);
    box(wing, red, [width + 0.07, 0.32, 6.13], [0, 0.18, 0]);
  }
  if (shape === "villa") {
    for (let i = 0; i < 5; i++)
      box(wing, red, [0.058, 2.96, 0.14], [width / 2 + 0.13, 1.49, 2.96 - 0.19 * i]);
  }
}

// A slate gatehouse or a low log barn with a projecting timber verge.
function pitchedRoof(wing: Group, plan: Layout, facade: Material) {
  const stone = plan.shape === "castle";
  const half = plan.width / 2;
  const ridge = garageRidge(plan),
    pitch = garagePitch(plan);
  const reach = half + (stone ? 0.18 : 0.4);
  const run = reach * Math.hypot(1, pitch);
  const triangle = new Shape();
  triangle.moveTo(-half, 0);
  triangle.lineTo(0, ridge - 3);
  triangle.lineTo(half, 0);
  triangle.closePath();
  mesh(wing, new ExtrudeGeometry(triangle, { depth: bayDepth, bevelEnabled: false }), facade, [
    0,
    3,
    -bayDepth / 2,
  ]);
  const roof = exposed(detail(surface(stone ? 0x324257 : 0x233541), "tile"), plan.weather);
  const snow = snowCover(plan.weather);
  for (const sign of [-1, 1]) {
    const slope = group(wing, [0, ridge, 0]);
    slope.rotation.z = -sign * Math.atan(pitch);
    box(slope, roof, [run + 0.05, 0.16, 6.96], [(sign * run) / 2, 0.016, 0]);
    box(slope, stone ? iron : chestnut, [run + 0.07, 0.25, 0.13], [(sign * run) / 2, -0.024, 3.47]);
    box(slope, metal, [0.13, 0.14, 7], [sign * run, 0, 0]);
    if (stone) {
      for (let i = 1; i < 12; i++)
        box(slope, slate, [0.06, 0.023, 6.93], [(sign * run * i) / 12, 0.098, 0]);
    } else {
      for (let i = -6; i <= 6; i++)
        box(slope, iron, [run, 0.052, 0.044], [(sign * run) / 2, 0.105, i * 0.53]);
      for (let i = 1; i <= 3; i++)
        box(slope, chestnut, [0.135, 0.19, 0.54], [(sign * run * i) / 4, -0.17, 3.21]);
    }
    if (snow > 0)
      box(slope, frost, [run, 0.11 * snow, 6.93], [(sign * run) / 2, 0.106 + snow * 0.05, 0]);
  }
  box(wing, slate, [0.27, 0.18, 7.08], [0, ridge + 0.08, 0]);
  if (stone) {
    box(wing, sandstone, [0.51, 0.91, 0.11], [0, 3.82, 3.07]);
    box(wing, iron, [0.19, 0.67, 0.06], [0, 3.82, 3.14]);
    for (let i = 0; i < 7; i++)
      box(wing, limestone, [0.15, 0.42, 0.49], [half + 0.034, 0.24 + 0.433 * i, 2.8]);
  } else {
    const log = new CylinderGeometry(0.138, 0.138, 6.5, 12);
    const end = new CylinderGeometry(0.105, 0.105, 0.017, 12);
    for (let i = 0; i < 12; i++) {
      const y = 0.18 + 0.246 * i;
      mesh(wing, log, timber[i % 4], [half, y, 0]).rotation.x = Math.PI / 2;
      mesh(wing, end, oak, [half, y, 3.25]).rotation.x = Math.PI / 2;
    }
    for (let i = -9; i <= 9; i++) {
      const x = (half * i) / 10,
        height = ridge - pitch * Math.abs(x) - 3;
      box(wing, timber[(i + 9) % 4], [half / 10 - 0.012, height, 0.075], [x, 3 + height / 2, 3.06]);
    }
    box(wing, chestnut, [plan.width, 0.19, 0.19], [0, 3, 3.18]);
  }
}

function woodenGate(door: Group, stone: boolean, span: number) {
  const radius = span / 2;
  const spring = 1.6;
  for (let i = 0; i < 16; i++) {
    const x = ((i - 7.5) * span) / 16;
    const h = stone ? spring + Math.sqrt(radius ** 2 - x ** 2) : 2.53;
    box(door, timber[i % 4], [span / 16 - 0.012, h, 0.138], [x, h / 2, 0.08]);
  }
  for (const sign of [-1, 1]) {
    for (const y of [0.46, 1.62]) {
      box(
        door,
        stone ? iron : chestnut,
        [radius - 0.07, 0.095, 0.07],
        [(sign * radius) / 2, y, 0.173],
      );
      for (const inset of [0.21, 0.78])
        box(door, metal, [0.048, 0.048, 0.03], [sign * radius * inset, y, 0.218]);
    }
    box(door, iron, [0.07, 0.24, 0.085], [sign * 0.15, 1.05, 0.19]);
    if (stone) {
      for (let i = 0; i < 5; i++)
        box(
          door,
          i % 2 ? limestone : sandstone,
          [0.23, 0.307, 0.26],
          [sign * (radius + 0.097), 0.157 + i * 0.32, 0.113],
        );
    } else {
      box(door, chestnut, [0.105, 1.65, 0.057], [(sign * radius) / 2, 1.04, 0.18]).rotation.z =
        sign * Math.atan((radius - 0.09) / 1.16);
      box(door, chestnut, [0.14, 2.57, 0.25], [sign * (radius + 0.06), 1.295, 0.1]);
    }
  }
  if (!stone) return;
  // Radial voussoirs follow the arched double doors, with a deeper keystone.
  const n = 17;
  for (let i = 0; i < n; i++) {
    const angle = ((i + 0.5) * Math.PI) / n;
    box(
      door,
      i % 2 ? sandstone : limestone,
      [((radius + 0.08) * Math.PI) / n, i === 8 ? 0.35 : 0.23, 0.28],
      [(radius + 0.093) * Math.cos(angle), spring + (radius + 0.093) * Math.sin(angle), 0.13],
    ).rotation.z = angle - Math.PI / 2;
  }
}

export function garage(scene: Group, light: Material, glass: Material, plan: Layout) {
  const { shape, driveX, width, double } = plan;
  const wing = group(scene, [driveX, 0, -1.55]);
  const facade = siding(shape);
  const pitched = shape === "castle" || shape === "cabin";
  const wood = shape === "bungalow" || shape === "villa";
  const windows = !pitched && !wood;
  const span = double ? 2.69 : 3.17;
  if (windows) {
    box(wing, facade, [width, 0.39, 0.16], [0, 2.81, 2.95]);
    if (double) box(wing, facade, [width / 2 - span, 2.64, 0.16], [0, 1.32, 2.95]);
    if (plan.night) {
      warmLight(wing, [0, 2.51, 1.49], 8);
      for (const x of plan.stalls) {
        box(wing, light, [1.78, 0.08, 0.23], [x - driveX, 2.76, 1.28]);
        box(wing, oak, [2.72, 1.67, 0.055], [x - driveX, 1.46, 2.39]);
        box(wing, light, [2.66, 0.28, 0.028], [x - driveX, 1.91, 2.44]);
      }
    }
  }
  box(wing, limestone, [width, 0.14, bayDepth], [0, 0, 0]);
  for (const sign of [-1, 1]) {
    if (sign < 0 || !windows) box(wing, facade, [width, 3.01, 0.16], [0, 1.5, sign * 2.95]);
    if (windows) {
      const strip = (width / plan.stalls.length - span) / 2;
      box(wing, facade, [strip, 2.64, 0.16], [(sign * (width - strip)) / 2, 1.32, 2.95]);
    }
    box(wing, facade, [0.16, 3.01, bayDepth], [sign * (width / 2 - 0.08), 1.5, 0]);
    const lantern = group(wing, [sign * (width / 2 - 0.135), 2.29, 3.18]);
    box(lantern, iron, [0.13, 0.49, 0.19], [0, 0, 0]);
    box(lantern, light, [0.14, 0.32, 0.16], [0, 0, 0.065]);
    if (plan.night) warmLight(lantern, [0, 0, 0.38], 1.46);
  }
  if (plan.inspect) {
    const door = group(wing, [width * 0.19, 0, -3.04]);
    door.rotation.y = Math.PI;
    box(door, iron, [1.09, 2.29, 0.07], [0, 1.15, 0]);
    for (let i = 0; i < 8; i++) {
      const board = pitched || wood ? timber[i % timber.length] : metal;
      box(door, board, [0.115, 2.14, 0.058], [(i - 3.5) * 0.121, 1.13, 0.06]);
    }
    box(door, iron, [0.21, 0.056, 0.138], [0.29, 1.07, 0.13]);
    box(door, limestone, [1.24, 0.09, 0.48], [0, 0.08, 0.16]);
    box(door, pitched ? chestnut : iron, [1.46, 0.13, 0.58], [0, 2.34, 0.24]);
    const vent = group(wing, [-width * 0.18, 2.18, -3.06]);
    box(vent, iron, [0.79, 0.44, 0.069], [0, 0, 0]);
    for (let i = -2; i <= 2; i++)
      box(
        vent,
        wood || pitched ? oak : metal,
        [0.73, 0.042, 0.093],
        [0, i * 0.071, -0.05],
      ).rotation.x = 0.4;
  }
  if (pitched) pitchedRoof(wing, plan, facade);
  else flatRoof(wing, plan, glass);
  for (const x of plan.stalls) {
    const door = group(wing, [x - driveX, 0, 3.038]);
    if (pitched) {
      woodenGate(door, shape === "castle", shape === "castle" ? 2.49 : double ? 2.65 : 3.01);
      continue;
    }
    for (const sign of [-1, 1])
      box(door, iron, [0.05, 2.63, 0.11], [(sign * (span - 0.05)) / 2, 1.32, 0.022]);
    const count = wood ? 17 : 9;
    const finish = wood ? oak : shape === "row" ? red : metal;
    const step = 2.49 / count;
    for (let i = 0; i < count; i++) {
      const y = 0.078 + (i + 0.5) * step;
      if (!windows || i !== 7) {
        box(door, finish, [span - 0.087, step - 0.016, 0.104], [0, y, 0.085]);
        box(door, iron, [span - 0.087, step, 0.045], [0, y, 0.01]);
        continue;
      }
      box(door, glass, [span - 0.19, 0.19, 0.027], [0, y, 0.087]).castShadow = false;
      for (const sign of [-1, 1]) {
        box(
          door,
          iron,
          [span - 0.087, (step - 0.18) / 2, 0.12],
          [0, y + (sign * (step + 0.18)) / 4, 0.08],
        );
        box(door, iron, [span * 0.088, 0.19, 0.12], [sign * span * 0.145, y, 0.08]);
        box(door, iron, [span * 0.107, 0.19, 0.12], [sign * span * 0.437, y, 0.08]);
      }
    }
    box(door, iron, [0.36, 0.055, 0.092], [0, 0.66, 0.148]);
  }
}
