/** Six street elevations sharing fitted solar modules, interior finishes and glazing. */
import { ExtrudeGeometry, Group, IcosahedronGeometry, Shape, type Material } from "three/webgpu";
import { box, group, mesh, type Point } from "./parts";
import { detail, photovoltaicGlass, surface } from "./materials";
import { cabinPitch, type Layout } from "./layout";
import { exposed, snowCover } from "./weather";
import { panelSnow } from "./snow";
import {
  ceilingLight,
  chalk,
  chestnut,
  elevation,
  gardenWall,
  interior,
  iron,
  limestone,
  oak,
  red,
  type Interior,
} from "./facades";
import { cabin } from "./cabin";
import { fortress, masonry } from "./fortress";

const stucco = [0x79a3ae, 0xcb7655, 0xe9bd77].map((c) => detail(surface(c), "plaster"));
const sage = detail(surface(0xacc2b3), "plaster");
const pine = detail(surface(0xd3a56e), "wood");
const aluminium = surface(0xabb7bb);
const topiary = new IcosahedronGeometry(1);
const boxwood = surface(0x57743a);
const newGrowth = surface(0x819750);

export function siding(shape: Layout["shape"]) {
  switch (shape) {
    case "cabin":
      return oak;
    case "castle":
      return masonry();
    case "row":
      return stucco[2];
    case "apartment":
      return pine;
    case "bungalow":
      return sage;
    default:
      return chalk;
  }
}

/** Panel coordinates have +Y normal to the cells and +Z downhill, including on railings. */
function modulePanel(
  parent: Group,
  cells: Material,
  snow: number,
  offset: number,
  width: number,
  length: number,
) {
  box(parent, aluminium, [width, 0.075, length], [0, 0, 0]);
  box(parent, cells, [width - 0.05, 0.027, length - 0.05], [0, 0.046, 0]);
  panelSnow(parent, snow, offset, width - 0.02, length - 0.02, 0.06);
}

/** Bank of tilted panels on a ballasted frame or parallel to the cabin roof. */
function rooftop(home: Group, plan: Layout) {
  if (!plan.roofSolar) return;
  const cells = photovoltaicGlass(),
    snow = snowCover(plan.weather);
  const bank = (at: Point, count: number) => {
    const roof = group(home, at);
    const pitched = plan.shape === "cabin";
    if (pitched) roof.rotation.y = Math.PI / 2;
    const array = group(roof, [0, pitched ? 0.19 : 0.4, 0]);
    array.rotation.x = pitched ? Math.atan(cabinPitch) : 0.15;
    for (let i = 0; i < count; i++) {
      const x = 1.12 * (i - (count - 1) / 2);
      box(array, iron, [0.069, 0.12, 3.54], [x, -0.09, 0]);
      if (!pitched)
        for (const z of [-1.51, 1.51]) {
          const support = 0.37 - z * Math.tan(0.15);
          box(roof, iron, [0.078, support, 0.09], [x, support / 2 - 0.06, z]);
          box(roof, limestone, [0.41, 0.11, 0.24], [x, -0.04, z]);
        }
      for (const row of [-1, 1]) {
        const panel = group(array, [x, 0, row * 0.93]);
        modulePanel(panel, cells, snow, x + at[0] + row, 1.1, 1.83);
      }
    }
  };
  for (const [x, y, z, count] of plan.arrays) bank([x, y, z], count);
}

function glassRail(parent: Group, glass: Material, at: Point, width: number, angle = 0) {
  const rail = group(parent, at);
  rail.rotation.y = angle;
  box(rail, glass, [width, 0.83, 0.03], [0, 0.46, 0]).castShadow = false;
  box(rail, iron, [width + 0.06, 0.058, 0.068], [0, 0.9, 0]);
  const count = Math.ceil(width / 1.49);
  for (let i = 0; i <= count; i++)
    box(rail, iron, [0.047, 0.91, 0.057], [width * (i / count - 0.5), 0.45, 0]);
}

/** The panel count only changes the illustration, never system capacity. */
export function balcony(home: Group, plan: Layout, glass: Material) {
  if (!plan.balconyPanels) return;
  const [x, y, z] = plan.balconyMount;
  if (plan.shape === "row") {
    box(home, chalk, [5.28, 0.17, 1.44], [x, y - 0.095, z - 0.67]);
    glassRail(home, glass, [x, y, z], 5.17);
    for (const sign of [-1, 1]) {
      glassRail(home, glass, [sign * 2.58, y, z - 0.66], 1.32, Math.PI / 2);
      box(home, iron, [0.09, 0.11, 1.54], [sign * 2.34, y - 0.28, z - 0.67]);
    }
  }
  const cells = photovoltaicGlass(),
    snow = snowCover(plan.weather);
  for (let i = 0; i < plan.balconyPanels; i++) {
    const offset = 1.22 * (i - (plan.balconyPanels - 1) / 2);
    const panel = group(home, [x + offset, y + 0.49, z + 0.16]);
    panel.rotation.x = Math.PI / 2 - 0.21;
    modulePanel(panel, cells, snow, offset, 1.2, 0.96);
    for (const dx of [-0.42, 0.42])
      box(home, iron, [0.05, 0.75, 0.08], [x + offset + dx, y + 0.5, z + 0.04]);
  }
}

/** Close the rear and shaded side without putting opaque walls behind the street glazing. */
function shell(
  home: Group,
  decor: Interior,
  finish: Material,
  x: number,
  width: number,
  front: number,
  height: number,
  rear = -4.06,
) {
  if (decor.plan.inspect) gardenWall(home, decor, [x, 0, rear], width, height, finish);
  else box(home, finish, [width, height, 0.19], [x, height / 2, rear]);
  if (decor.plan.inspect && x - width / 2 < -4)
    gardenWall(
      home,
      decor,
      [x - width / 2 + 0.09, 0, (front + rear) / 2],
      front - rear,
      height,
      finish,
      true,
    );
  else
    box(
      home,
      finish,
      [0.18, height, front - rear],
      [x - width / 2 + 0.09, height / 2, (front + rear) / 2],
    );
  box(home, limestone, [width, 0.19, front - rear + 0.15], [x, 0.055, (front + rear) / 2]);
}

/** A recessed weathered deck with coping stones on the exposed edges. */
function parapet(
  home: Group,
  decor: Interior,
  finish: Material,
  at: Point,
  width: number,
  depth: number,
) {
  const roof = group(home, at);
  const deck = exposed(detail(surface(0x858e91), "stone"), decor.plan.weather);
  box(roof, deck, [width, 0.18, depth], [0, -0.21, 0]);
  for (const sign of [-1, 1]) {
    const z = (sign * (depth - 0.13)) / 2;
    box(roof, finish, [width, 0.32, 0.13], [0, -0.19, z]);
    box(roof, iron, [width + 0.04, 0.049, 0.18], [0, -0.026, z]);
    const x = (sign * (width - 0.13)) / 2;
    box(roof, finish, [0.13, 0.32, depth - 0.26], [x, -0.19, 0]);
    box(roof, iron, [0.18, 0.049, depth - 0.31], [x, -0.026, 0]);
  }
}

function row(home: Group, decor: Interior) {
  const { plan } = decor;
  for (const [unit, x] of [-2.8, 0, 2.8].entries()) {
    const finish = stucco[unit];
    const front = [3.75, 4.2, 3.8][unit],
      top = unit === 1 ? 6.4 : 5.95;
    const height = (top - 0.24) / 2;
    shell(home, decor, finish, x, 2.8, front, top - 0.2);
    if (unit !== 2)
      box(
        home,
        finish,
        [0.15, top - 0.2, front + 4.05],
        [x + 1.32, (top - 0.2) / 2, (front - 4.05) / 2],
      );
    for (const floor of [0, 1]) {
      const y = floor * height;
      elevation(home, decor, {
        at: [x, y, front],
        width: 2.8,
        height,
        count: floor ? 1 : 2,
        seed: unit + floor * 3,
        doorIndex: floor ? undefined : 0,
        finish,
        frenchWindows: floor === 1 && unit === 1 && !!plan.balconyPanels,
      });
      if (unit === 2)
        elevation(home, decor, {
          at: [4.1, y, (front - 4.06) / 2],
          side: true,
          width: front + 4.06,
          height,
          count: 3,
          seed: floor * 3 + 5,
          finish,
        });
      if (unit === 1) ceilingLight(home, [x, y + height - 0.61, front - 1], plan.lamps[floor]);
    }
    for (const sign of [-1, 1]) {
      box(
        home,
        chalk,
        [0.12, top - 0.32, 0.18],
        [x + sign * 1.325, (top - 0.32) / 2, front + 0.09],
      );
    }
    box(home, chalk, [2.84, 0.14, 0.33], [x, top - 0.4, front + 0.1]);
    box(home, chalk, [2.82, 0.095, 0.34], [x, height, front + 0.1]);
    box(home, limestone, [1.52, 0.23, 0.27], [x + 0.67, 0.115, front + 0.06]);
    parapet(home, decor, finish, [x, top, (front - 4.06) / 2], 2.8, front + 4.44);
    const flue = group(home, [x - 0.6, top, -2.62]);
    box(flue, finish, [0.68, 0.74, 0.61], [0, 0.22, 0]);
    box(flue, iron, [0.78, 0.09, 0.69], [0, 0.6, 0]);
    for (const dx of [-0.15, 0.15]) box(flue, red, [0.171, 0.28, 0.18], [dx, 0.78, 0]);
    box(home, iron, [0.077, top - 0.28, 0.095], [x + 1.29, (top - 0.28) / 2, front + 0.21]);
  }
}

function bungalow(home: Group, decor: Interior) {
  const { glass, plan } = decor;
  for (const wing of [true, false]) {
    const x = wing ? -2.8 : 1.4,
      width = wing ? 2.8 : 5.6,
      front = wing ? 4.2 : 2.45,
      top = wing ? 3.5 : 3.15;
    const height = top - 0.21,
      finish = wing ? sage : chalk;
    shell(home, decor, finish, x, width, front, height);
    elevation(home, decor, {
      at: [x, 0, front],
      width,
      height,
      count: wing ? 1 : 2,
      seed: wing ? 2 : 0,
      doorIndex: wing ? 0 : undefined,
      finish,
      frenchWindows: !wing,
    });
    if (wing) {
      box(home, sage, [0.17, height, front + 4.06], [-1.475, height / 2, (front - 4.06) / 2]);
      for (const dx of [-1.03, 1.03])
        for (let i = 0; i < 18; i++)
          box(home, chalk, [0.67, 0.022, 0.059], [x + dx, 0.26 + i * 0.16, front + 0.115]);
    } else {
      elevation(home, decor, {
        at: [4.1, 0, (front - 4.06) / 2],
        width: front + 4.06,
        height,
        count: 3,
        side: true,
        seed: 2,
        finish,
      });
    }
    parapet(home, decor, chalk, [x, top, (front - 3.85) / 2], width + 0.09, front + 4.82);
    box(home, iron, [width + 0.08, 0.097, 0.58], [x, top - 0.36, front + 0.18]);
  }
  // Sunken patio below the single-storey garden wing, with a timber brise-soleil.
  box(home, chestnut, [5.69, 0.2, 2.93], [1.4, 0.064, 3.89]);
  for (let i = 0; i < 16; i++) box(home, oak, [5.66, 0.044, 0.165], [1.4, 0.18, 2.55 + i * 0.18]);
  for (const x of [-1.24, 4.04]) {
    box(home, iron, [0.117, 2.65, 0.12], [x, 1.49, 5.08]);
    box(home, iron, [0.118, 0.17, 2.83], [x, 2.71, 3.8]);
  }
  for (let i = 0; i < 12; i++) box(home, oak, [0.112, 0.13, 2.74], [-1.14 + i * 0.46, 2.85, 3.91]);
  box(home, iron, [5.68, 0.12, 0.1], [1.4, 2.7, 5.11]);
  glassRail(home, glass, [1.4, 0.2, 5.18], 5.38);
  glassRail(home, glass, [4.09, 0.2, 3.83], 2.7, Math.PI / 2);
  box(home, iron, [1.08, 0.085, 0.56], [1.88, 0.84, 3.86]);
  for (const dx of [-0.71, 0.71]) {
    box(home, chestnut, [0.51, 0.56, 0.52], [1.88 + dx, 0.48, 3.86]);
    box(home, sage, [0.52, 0.086, 0.51], [1.88 + dx, 0.79, 3.86]);
    box(home, iron, [0.075, 0.63, 0.1], [1.88 + dx * 0.53, 0.51, 3.86]);
  }
  ceilingLight(home, [0.46, 2.41, 1.4], plan.lamps[0]);
}

/** Potted evergreens just inside the railing. Share one low-poly leaf cluster. */
function planter(parent: Group, at: Point, plan: Layout) {
  const pot = group(parent, at);
  box(pot, limestone, [0.78, 0.44, 0.374], [0, 0.224, 0]);
  box(pot, iron, [0.808, 0.061, 0.4], [0, 0.438, 0]);
  const snow = snowCover(plan.weather);
  for (let i = 0; i < 5; i++) {
    const x = (i - 2) * 0.16;
    const y = 0.548 + 0.117 * (i % 2);
    const leaf = mesh(pot, topiary, i % 2 ? boxwood : newGrowth, [x, y, 0]);
    leaf.scale.set(0.202, 0.254, 0.198);
    leaf.rotation.y = i * 1.41;
    if (snow > 0)
      mesh(pot, topiary, chalk, [x, y + 0.194, 0]).scale.set(0.174, 0.113 * snow, 0.168);
  }
}

/** Streamlined white cantilever with a circular return at the garden corner. */
function villa(home: Group, decor: Interior) {
  for (const floor of [0, 1]) {
    const y = floor * 3.1,
      front = floor ? 3.02 : 3.85,
      width = floor ? 7.34 : 8.4;
    const x = (width - 8.4) / 2;
    shell(group(home, [0, y, 0]), decor, chalk, x, width, front, 3.08);
    elevation(home, decor, {
      at: [x, y, front],
      width,
      height: 3.1,
      count: 3,
      seed: floor * 4,
      doorIndex: floor ? undefined : 0,
      finish: chalk,
      frenchWindows: !!floor,
    });
    elevation(home, decor, {
      at: [width - 4.3, y, (front - 4.06) / 2],
      width: front + 4.06,
      height: 3.1,
      count: floor ? 2 : 3,
      side: true,
      seed: floor + 3,
      finish: chalk,
    });
    ceilingLight(home, [x, y + 2.46, front - 0.9], decor.plan.lamps[floor]);
  }
  parapet(home, decor, chalk, [-0.34, 6.35, -0.28], 8.21, 8.52);
  // Extrude the footprint flat in X,-Z, then turn its thickness into the floor height.
  const shape = new Shape();
  shape.moveTo(-4.38, 4.22);
  shape.lineTo(-4.38, -5.27);
  shape.lineTo(3, -5.27);
  shape.absarc(3, -3.84, 1.43, -Math.PI / 2, 0, false);
  shape.lineTo(4.43, 4.22);
  shape.closePath();
  const slab = new ExtrudeGeometry(shape, { depth: 0.34, bevelEnabled: false, curveSegments: 8 });
  mesh(home, slab, chalk, [0, 2.76, 0]).rotation.x = -Math.PI / 2;
  for (const x of [-3.93, 2.55]) box(home, red, [0.166, 2.79, 0.16], [x, 1.39, 4.86]);
  // The handrail follows the curved slab with narrow uprights on each tangent.
  for (let i = 0; i <= 10; i++)
    box(home, iron, [0.048, 0.91, 0.058], [-4.28 + i * 0.726, 3.55, 5.21]);
  for (let i = 0; i <= 8; i++) {
    const angle = (i * Math.PI) / 16;
    box(
      home,
      iron,
      [0.046, 0.91, 0.051],
      [3 + 1.37 * Math.sin(angle), 3.55, 3.84 + 1.37 * Math.cos(angle)],
    );
  }
  for (let i = 0; i < 10; i++) box(home, iron, [0.045, 0.91, 0.045], [4.37, 3.55, 3.2 - 0.81 * i]);
  for (const y of [3.27, 3.62, 4]) {
    box(home, iron, [7.34, 0.056, 0.058], [-0.66, y, 5.21]);
    box(home, iron, [0.052, 0.056, 8], [4.37, y, -0.15]);
    for (let i = 0; i < 8; i++) {
      const angle = ((i + 0.5) * Math.PI) / 16;
      box(
        home,
        iron,
        [0.28, 0.056, 0.058],
        [3 + 1.37 * Math.sin(angle), y, 3.84 + 1.37 * Math.cos(angle)],
      ).rotation.y = angle;
    }
  }
  for (let i = 0; i < 8; i++) box(home, oak, [0.087, 2.72, 0.24], [3.32, 4.47, -3.87 + i * 0.24]);
  for (const x of [-3.6, 2.77]) planter(home, [x, 3.105, 4.76], decor.plan);
  box(home, red, [0.94, 0.76, 0.68], [-2.8, 6.57, -2.8]);
  box(home, iron, [1.08, 0.075, 0.82], [-2.8, 6.98, -2.8]);
}

function terrace(parent: Group, decor: Interior, at: Point, width: number, angle = 0) {
  const { plan, glass } = decor;
  const deck = group(parent, at);
  deck.rotation.y = angle;
  box(deck, chalk, [width, 0.18, 1.31], [0, -0.092, -0.54]);
  planter(deck, [Math.sign(at[0]) * (width / 2 - 0.65), 0, -0.344], plan);
  glassRail(deck, glass, [0, 0, 0], width - 0.11);
  for (const sign of [-1, 1]) {
    const x = (sign * (width - 0.11)) / 2;
    glassRail(deck, glass, [x, 0, -0.54], 1.08, Math.PI / 2);
    box(deck, iron, [0.1, 0.09, 1.18], [x, -0.194, -0.54]);
  }
}

function apartment(home: Group, decor: Interior) {
  const { plan } = decor;
  shell(home, decor, pine, 0, 8.4, 4.07, 9.98);
  for (let floor = 0; floor < 4; floor++) {
    const y = floor * 2.49;
    for (const side of [false, true]) {
      const width = side ? 8.14 : 8.4;
      const doors = side ? [[], [], [1], [2]][floor] : [[], [1, 2], [0, 1], [2, 3]][floor];
      const wall = elevation(home, decor, {
        at: side ? [4.1, y, 0] : [0, y, 4.07],
        side,
        width,
        height: 2.49,
        count: 4,
        doorIndex: floor === 0 && !side ? 1 : undefined,
        seed: floor * 3 + (side ? 5 : 0),
        finish: pine,
        frenchWindows: doors,
      });
      // Deep continuous spandrels and closely spaced horizontal larch boards.
      for (let i = 0; i < 3; i++)
        box(wall, i % 2 ? pine : oak, [width, 0.098, 0.079], [0, 2.16 + i * 0.113, 0.129]);
      for (let i = 0; i <= 4; i++)
        box(wall, oak, [0.12, 2.49, 0.104], [width * (i / 4 - 0.5), 1.245, 0.121]);
      for (let i = 0; i < 4; i++) {
        if (doors.includes(i) || (!side && !floor && i === 1)) continue;
        for (let course = 0; course < 4; course++)
          box(
            wall,
            course % 2 ? pine : oak,
            [width / 4 - 0.12, 0.105, 0.068],
            [((i - 1.5) * width) / 4, 0.077 + 0.124 * course, 0.126],
          );
      }
    }
    if (floor)
      terrace(
        home,
        decor,
        [[0, 0.86, -1.78, 1.56][floor], y + 0.06, 5.17],
        floor === 1 ? 5.53 : 4.29,
      );
    if (floor >= 2)
      terrace(home, decor, [5.2, y + 0.06, floor === 2 ? 1.57 : -1.71], 4.24, Math.PI / 2);
    ceilingLight(home, [floor % 2 ? -1.03 : 1.03, y + 1.9, 3.01], plan.lamps[floor % 3]);
  }
  parapet(home, decor, iron, [0, 10.18, 0], 8.68, 8.67);
  box(home, limestone, [2.17, 0.77, 1.65], [-1.96, 10.41, -2.41]);
  box(home, iron, [2.29, 0.115, 1.77], [-1.96, 10.84, -2.41]);
  for (let i = 0; i < 4; i++)
    box(home, iron, [1.32, 0.052, 0.045], [-1.93, 10.26 + i * 0.1, -1.565]);
}

export function residence(home: Group, plan: Layout, glass: Material) {
  const decor = interior(plan, glass);
  switch (plan.shape) {
    case "row":
      row(home, decor);
      break;
    case "bungalow":
      bungalow(home, decor);
      break;
    case "villa":
      villa(home, decor);
      break;
    case "apartment":
      apartment(home, decor);
      break;
    case "cabin":
      cabin(home, decor);
      break;
    case "castle":
      fortress(home, decor);
      break;
  }
  rooftop(home, plan);
}
