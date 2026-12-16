/** Street and garden elevations, including real openings and shallow furnished rooms. */
import {
  BoxGeometry,
  Color,
  CylinderGeometry,
  Group,
  InstancedMesh,
  Object3D,
  PointLight,
  type Material,
} from "three/webgpu";
import { curtain } from "./details";
import { box, group, type Point } from "./parts";
import type { Layout } from "./layout";
import { detail, surface } from "./materials";

export const iron = surface(0x263645);
export const chalk = detail(surface(0xf6f2e7), "plaster");
export const chestnut = detail(surface(0x71391e), "wood");
export const oak = detail(surface(0xc28651), "wood");
export const limestone = detail(surface(0xc3b9a5), "stone");
export const red = detail(surface(0x973b27), "wood");
const brass = surface(0xda9a4a);
const linen = surface(0xe4d9c6);
const accents = [0x257777, 0xce6841, 0x59638c, 0x66904d, 0xc38932].map((c) => surface(c));
const shutters = [0x21435a, 0xcd8727, 0x703330].map((c) => detail(surface(c), "wood"));
const logs = new CylinderGeometry(0.145, 0.145, 1, 10);
const logFinish = detail(surface(0xfdf6eb), "wood");
const pane = new BoxGeometry();

/** Group non-overlapping panes in the same wall. Railings remain separate for transmission. */
export function glazingBatch(wall: Group, glass: Material, capacity: number) {
  const windows = new InstancedMesh(pane, glass, capacity);
  windows.count = 0;
  windows.receiveShadow = true;
  const transform = new Object3D();
  return (at: Point, width: number, height: number, angle = 0) => {
    if (!windows.count) wall.add(windows);
    transform.position.set(...at);
    transform.scale.set(width, height, 0.025);
    transform.rotation.y = angle;
    transform.updateMatrix();
    windows.setMatrixAt(windows.count++, transform.matrix);
  };
}

/** Reuse the same lit plaster and lamp materials throughout one scene. */
export function interior(plan: Layout, glass: Material) {
  const rooms = [0xc9dcca, 0xf3d1ba, 0xb7c9dc, 0xf5ebca, 0xd3bcc2].map((tint, index) => {
    const strength = plan.lamps[index % plan.lamps.length];
    const plaster = detail(surface(tint), "plaster");
    plaster.emissive.set(0xffad5b).multiplyScalar(strength * 0.86);
    const lamp = surface(0xffebc3);
    lamp.emissive.set(0xffcc88).multiplyScalar(3 * strength);
    return { plaster, lamp };
  });
  return { plan, glass, rooms };
}
export type Interior = ReturnType<typeof interior>;

function furnish(
  room: Group,
  decor: Interior,
  index: number,
  span: number,
  width: number,
  sill: number,
  head: number,
) {
  const { plaster, lamp } = decor.rooms[index % decor.rooms.length];
  const fabric = accents[index % accents.length];
  const h = head - sill;
  const furniture = group(room, [0, sill, 0]);
  furniture.scale.x = width;
  // The backdrop should never stick through a perpendicular window on a corner.
  const backWidth = (span - 0.24) / width;
  box(furniture, plaster, [backWidth, h + 0.4, 0.09], [0, h * 0.5, -1.62]);
  box(furniture, oak, [backWidth, 0.1, 1.56], [0, -0.12, -0.86]);
  box(furniture, fabric, [0.88, 0.024, 0.91], [0, -0.05, -0.97]);
  // The furnishings are scaled horizontally to fit the narrow terraced homes.
  switch (index % 4) {
    case 0: // Sitting room, cushions and a walnut coffee table.
      box(furniture, fabric, [0.78, 0.37, 0.45], [0, 0.12, -1.08]);
      box(furniture, fabric, [0.8, 0.57, 0.17], [0, 0.36, -1.35]);
      for (const sign of [-1, 1]) {
        box(furniture, linen, [0.2, 0.23, 0.17], [sign * 0.22, 0.43, -1.16]).rotation.z =
          sign * 0.12;
      }
      box(furniture, chestnut, [0.4, 0.07, 0.29], [0.08, 0.22, -0.54]);
      box(furniture, brass, [0.07, 0.27, 0.12], [0.08, 0.09, -0.54]);
      break;
    case 1: // Bedroom with throw and bedside cabinet.
      box(furniture, chestnut, [0.64, 0.42, 1.15], [-0.12, 0.11, -0.95]);
      box(furniture, linen, [0.67, 0.17, 1.16], [-0.12, 0.39, -0.95]);
      box(furniture, fabric, [0.69, 0.13, 0.47], [-0.12, 0.49, -0.58]);
      box(furniture, linen, [0.52, 0.13, 0.28], [-0.12, 0.53, -1.32]);
      box(furniture, oak, [0.21, 0.56, 0.47], [0.34, 0.2, -1.28]);
      break;
    case 2: // Reading nook and bookshelves.
      for (let shelf = 0; shelf < 3; shelf++) {
        const y = 0.18 + 0.39 * shelf;
        box(furniture, chestnut, [0.87, 0.055, 0.31], [0, y, -1.41]);
        for (let i = 0; i < 6; i++) {
          const height = 0.18 + ((shelf + i) % 4) * 0.04;
          box(
            furniture,
            accents[(shelf + i) % accents.length],
            [0.09, height, 0.21],
            [i * 0.11 - 0.36, y + 0.03 + height / 2, -1.35],
          );
        }
      }
      box(furniture, fabric, [0.4, 0.48, 0.41], [0.19, 0.18, -0.64]);
      break;
    default: // Breakfast bar with a pair of stools.
      box(furniture, fabric, [0.79, 0.65, 0.38], [0, 0.23, -1.17]);
      box(furniture, linen, [0.84, 0.086, 0.51], [0, 0.58, -1.14]);
      for (const x of [-0.22, 0.22]) {
        box(furniture, brass, [0.036, 0.37, 0.07], [x, 0.13, -0.62]);
        box(furniture, chestnut, [0.2, 0.08, 0.28], [x, 0.35, -0.62]);
      }
  }
  const lampX = index % 2 ? 0.28 : -0.24;
  box(furniture, iron, [0.012, 0.33, 0.02], [lampX, h - 0.15, -0.67]);
  box(furniture, lamp, [0.18, 0.16, 0.28], [lampX, h - 0.38, -0.67]);
  if (index % 3 === 0) {
    const panel = curtain(furniture, [-0.45, h, -0.18]);
    for (let i = 0; i < 3; i++)
      box(panel, linen, [0.065, h, 0.075], [i * 0.056, -h / 2, -(i % 2) * 0.064]);
  }
  if (decor.plan.radiator)
    for (let i = 0; i < 6; i++)
      box(furniture, chalk, [0.047, 0.36, 0.12], [0.077 + i * 0.061, 0.12, -0.27]);
}

interface Opening {
  x: number;
  width: number;
  sill: number;
  head: number;
}

/** Interlocking round logs with visible ends. Each wall has one instanced draw. */
function logWall(wall: Group, width: number, height: number, openings: Opening[], side: boolean) {
  const count = Math.ceil(height / 0.25);
  const stack = new InstancedMesh(logs, logFinish, count * (openings.length + 1));
  wall.add(stack);
  stack.count = 0;
  stack.castShadow = stack.receiveShadow = true;
  const log = new Object3D(),
    colour = new Color();
  log.rotation.z = Math.PI / 2;
  for (let course = 0; course < count; course++) {
    const y = 0.125 + 0.25 * course - (side ? 0.12 : 0);
    // The top cross-log is flush at the gable so its ends fit under the slope.
    const end =
      width / 2 + (!side && course === count - 1 ? 0 : course % 2 === Number(side) ? 0.24 : 0.38);
    let start = -end;
    const run = (stop: number) => {
      if (stop <= start) return;
      log.position.set((start + stop) / 2, y, 0.116);
      log.scale.y = stop - start;
      log.updateMatrix();
      stack.setMatrixAt(stack.count, log.matrix);
      stack.setColorAt(
        stack.count++,
        colour.setHex([0xb86831, 0xb4723b, 0xc28346, 0xab5f32][course % 4]),
      );
    };
    for (const gap of openings) {
      if (y < gap.sill || y > gap.head) continue;
      run(gap.x - gap.width / 2);
      start = gap.x + gap.width / 2;
    }
    run(end);
  }
}

function door(room: Group, opening: Opening, style: Layout["shape"], index: number) {
  const { width, sill, head } = opening;
  const height = head - sill;
  const finish = style === "row" ? shutters[index % 3] : style === "apartment" ? iron : chestnut;
  const entrance = group(room, [0, sill, 0]);
  box(entrance, finish, [width, height, 0.12], [0, height / 2, 0.01]);
  for (let i = 1; i < 6; i++)
    box(entrance, iron, [0.012, height, 0.019], [width * (i / 6 - 0.5), height / 2, 0.073]);
  box(entrance, brass, [0.055, 0.46, 0.115], [width * 0.31, height * 0.48, 0.115]);
  box(entrance, iron, [width * 0.66, 0.29, 0.066], [0, height * 0.78, 0.091]);
  box(entrance, limestone, [width + 0.34, 0.16, 0.83], [0, -0.066, 0.37]);
  if (style === "row" || style === "apartment") {
    box(entrance, iron, [width + 0.37, 0.094, 0.72], [0, height + 0.13, 0.34]);
    box(entrance, chalk, [width + 0.36, 0.045, 0.71], [0, height + 0.21, 0.34]);
  }
}

interface Elevation {
  at: Point;
  width: number;
  height: number;
  count: number;
  finish: Material;
  seed: number;
  side?: boolean;
  doorIndex?: number;
  /** Full-height openings, optionally restricted to bays that lead to a balcony. */
  frenchWindows?: boolean | number[];
}

/** Assemble the opaque wall pieces around each window to leave the full sight line open. */
export function elevation(parent: Group, decor: Interior, section: Elevation) {
  const { at, width, height, finish, seed, count, side } = section;
  const wall = group(parent, at);
  if (side) wall.rotation.y = Math.PI / 2;
  const style = decor.plan.shape;
  const cabin = style === "cabin",
    castle = style === "castle";
  const picture = style === "villa" || style === "bungalow";
  const frame = cabin ? chestnut : style === "row" ? chalk : castle ? limestone : iron;
  const z = cabin ? 0.244 : 0.092;
  const openings: Opening[] = [];
  const span = width / count;
  const glaze = glazingBatch(wall, decor.glass, count);
  for (let i = 0; i < count; i++) {
    const entry = i === section.doorIndex;
    const french = Array.isArray(section.frenchWindows)
      ? section.frenchWindows.includes(i)
      : section.frenchWindows;
    const x = (i - (count - 1) / 2) * span;
    const room = group(wall, [x, 0, 0]);
    const sill = entry ? 0.14 : french ? 0.12 : picture ? 0.31 : cabin ? 0.75 : height * 0.24;
    const head = cabin ? 2.75 : height * (picture ? 0.9 : 0.84);
    const openingWidth = entry
      ? Math.min(span * 0.71, 1.12)
      : span * (picture ? 0.88 : castle ? 0.46 : cabin ? 0.69 : style === "row" ? 0.62 : 0.72);
    const opening = { x, sill, head, width: openingWidth };
    openings.push(opening);
    const gap = head - sill,
      mid = sill + gap / 2;
    const jamb = (span - openingWidth) / 2;
    for (const sign of [-1, 1]) {
      box(room, finish, [jamb, height, 0.2], [(sign * (span - jamb)) / 2, height / 2, 0]);
      box(
        room,
        frame,
        [cabin ? 0.14 : 0.088, gap + 0.08, 0.18],
        [(sign * openingWidth) / 2, mid, z],
      );
      box(room, frame, [openingWidth + 0.12, 0.099, 0.18], [0, mid + (sign * gap) / 2, z]);
    }
    box(room, finish, [openingWidth, sill, 0.2], [0, sill / 2, 0]);
    box(room, finish, [openingWidth, height - head, 0.2], [0, head + (height - head) / 2, 0]);
    if (entry) {
      door(room, opening, style, seed);
      continue;
    }
    const index = seed + i;
    glaze([x, mid, 0.052], openingWidth, gap);
    box(room, cabin ? oak : chalk, [openingWidth + 0.21, 0.083, 0.32], [0, sill - 0.055, z]);
    const panes = castle ? 1 : openingWidth > 2.65 ? 3 : 2;
    for (let j = 1; j < panes; j++)
      box(room, frame, [0.049, gap, 0.088], [openingWidth * (j / panes - 0.5), mid, z]);
    if (cabin || castle || style === "row")
      box(room, frame, [openingWidth, 0.063, 0.071], [0, mid + (castle ? 0.38 : 0.23), z]);
    furnish(room, decor, index, span, openingWidth, sill, head);
  }
  if (cabin) logWall(wall, width, height, openings, !!side);
  return wall;
}

export function ceilingLight(parent: Group, at: Point, strength: number) {
  if (strength <= 0.02) return;
  const light = new PointLight(0xffbe78, strength * 14, 4.6);
  light.position.set(...at);
  parent.add(light);
}

// Only the movable camera can see the back and the far side. Reuse the
// street wall builder there, with smaller bays and no additional doors.
export function gardenWall(
  home: Group,
  decor: Interior,
  at: Point,
  width: number,
  height: number,
  finish: Material,
  side = false,
) {
  const { plan } = decor;
  const levels = plan.shape === "villa" ? 1 : plan.levels;
  const count = plan.shape === "apartment" ? 4 : Math.max(1, Math.round(width / 2.65));
  const storey = height / levels;
  for (let floor = 0; floor < levels; floor++) {
    const wall = elevation(home, decor, {
      at: [at[0], at[1] + floor * storey, at[2]],
      width,
      height: storey,
      count,
      side,
      seed: floor * 3 + (side ? 2 : 5) + Math.round(Math.abs(at[0]) * 2),
      finish,
    });
    wall.rotation.y = side ? -Math.PI / 2 : Math.PI;
    if (plan.shape === "cabin") continue;
    const trim = plan.shape === "apartment" ? oak : plan.shape === "row" ? chalk : limestone;
    box(wall, trim, [width + 0.08, 0.13, 0.28], [0, storey - 0.085, 0.035]);
    if (plan.shape === "row" || plan.shape === "apartment") {
      for (let i = 0; i <= count; i++)
        box(
          wall,
          trim,
          [0.084, storey, 0.088],
          [(i / count - 0.5) * (width - 0.08), storey / 2, 0.111],
        );
    }
  }
}
