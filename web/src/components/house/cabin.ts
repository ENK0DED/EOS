/** Log chalet with an open loft, standing-seam roof and covered verandah. */
import { CylinderGeometry, ExtrudeGeometry, Group, Shape } from "three/webgpu";
import { box, group, mesh, warmLight } from "./parts";
import {
  ceilingLight,
  chalk,
  chestnut,
  elevation,
  gardenWall,
  iron,
  limestone,
  oak,
  type Interior,
} from "./facades";
import { detail, surface } from "./materials";
import { cabinPitch } from "./layout";
import { exposed } from "./weather";

const ridge = 7.3;
const halfWidth = 3.73;
const eaves = ridge - cabinPitch * halfWidth;
const front = 3.65;
const rear = -4.05;
const pitch = Math.atan(cabinPitch);
const spruce = detail(surface(0xa8592c), "wood");

function loft(home: Group, decor: Interior) {
  const triangle = (half: number, depth: number) => {
    const gable = new Shape();
    gable.moveTo(-half, 0);
    gable.lineTo(0, half * cabinPitch);
    gable.lineTo(half, 0);
    gable.closePath();
    return new ExtrudeGeometry(gable, { depth, bevelEnabled: false });
  };
  mesh(home, triangle(halfWidth, 0.14), spruce, [0, eaves, rear]);
  // The loft ends at the rear wall, leaving the full glass triangle open to view.
  mesh(home, triangle(halfWidth, 0.02), decor.glass, [0, eaves, front + 0.035]).castShadow = false;
  mesh(home, triangle(halfWidth, 0.08), decor.rooms[3].plaster, [0, eaves, front - 2.28]);
  box(home, oak, [2 * halfWidth, 0.14, front - rear], [0, eaves, (front + rear) / 2]);
  for (let i = -5; i <= 5; i++) {
    const x = i * 0.595;
    const h = (halfWidth - Math.abs(x)) * cabinPitch;
    box(home, chestnut, [i % 3 === 0 ? 0.146 : 0.077, h, 0.14], [x, eaves + h / 2, front + 0.13]);
  }
  for (const sign of [-1, 1]) {
    box(
      home,
      oak,
      [halfWidth / Math.cos(pitch), 0.154, 0.19],
      [(sign * halfWidth) / 2, (ridge + eaves) / 2, front + 0.16],
    ).rotation.z = -sign * pitch;
    box(
      home,
      chestnut,
      [0.133, 2.1, 0.145],
      [sign * 0.75, eaves + 0.85, front + 0.159],
    ).rotation.z = -sign * 0.73;
    box(home, spruce, [0.49, 0.53, 0.42], [sign * 1.12, eaves + 0.27, front - 1.42]);
    box(home, decor.rooms[3].lamp, [0.34, 0.24, 0.31], [sign * 1.12, eaves + 0.81, front - 1.41]);
    box(home, iron, [0.05, 0.27, 0.05], [sign * 1.12, eaves + 0.59, front - 1.41]);
  }
  box(home, chestnut, [7.48, 0.18, 0.24], [0, eaves, front + 0.16]);
  box(home, chestnut, [1.78, 0.44, 1.43], [0, eaves + 0.29, front - 1.03]);
  box(home, chalk, [1.83, 0.21, 1.46], [0, eaves + 0.59, front - 1.03]);
  box(home, decor.rooms[2].plaster, [1.84, 0.14, 0.59], [0, eaves + 0.71, front - 0.61]);
  ceilingLight(home, [0, eaves + 1.84, front - 0.92], decor.plan.lamps[0] * 0.63);
}

function roof(home: Group, decor: Interior) {
  const finish = exposed(detail(surface(0x243b3b), "tile"), decor.plan.weather, "metal");
  const reach = 4.41;
  const length = reach / Math.cos(pitch);
  for (const sign of [-1, 1]) {
    const roof = group(home, [0, ridge, 0.16]);
    roof.rotation.z = -sign * pitch;
    box(roof, finish, [length, 0.204, 10.62], [(sign * length) / 2, 0, 0]);
    for (let i = 0; i < 21; i++) {
      const z = 0.51 * (i - 10);
      box(roof, finish, [length, 0.074, 0.042], [(sign * length) / 2, 0.119, z]);
      if (i % 2 === 0) box(roof, oak, [length, 0.156, 0.122], [(sign * length) / 2, -0.172, z]);
    }
    box(roof, chestnut, [length, 0.324, 0.132], [(sign * length) / 2, -0.065, 5.324]);
    box(roof, oak, [length, 0.101, 0.146], [(sign * length) / 2, 0.071, 5.337]);
    box(roof, iron, [0.15, 0.297, 10.72], [sign * length, -0.038, 0]);
  }
  box(home, iron, [0.28, 0.153, 10.69], [0, ridge + 0.08, 0.16]);
  const chimney = group(home, [-1.85, ridge - 1.67, -2.16]);
  box(chimney, limestone, [0.8, 2.28, 0.7], [0, 0.46, 0]);
  for (let i = 0; i < 5; i++) box(chimney, chestnut, [0.81, 0.035, 0.71], [0, i * 0.23 + 0.48, 0]);
  box(chimney, iron, [0.94, 0.11, 0.84], [0, 1.63, 0]);
  mesh(chimney, new CylinderGeometry(0.19, 0.18, 0.41, 12), iron, [0, 1.85, 0]);
  mesh(chimney, new CylinderGeometry(0.113, 0.31, 0.16, 12), iron, [0, 2.12, 0]);
}

function porch(home: Group, decor: Interior) {
  const deck = group(home, [0, 0, 5.22]);
  box(deck, chestnut, [7.84, 0.27, 1.81], [0, 0.127, -0.71]);
  for (let i = 0; i < 10; i++) box(deck, oak, [7.86, 0.064, 0.163], [0, 0.291, 0.1 - i * 0.177]);
  box(deck, limestone, [1.91, 0.146, 0.35], [-2.8, 0.072, 0.297]);
  for (const x of [-3.61, -1.92, 1.81, 3.61]) {
    const height = ridge - cabinPitch * Math.abs(x) - 0.61;
    box(deck, chestnut, [0.19, height, 0.2], [x, 0.32 + height / 2, 0]);
    box(deck, oak, [0.248, 0.19, 0.258], [x, 0.41, 0]);
    box(deck, oak, [0.252, 0.31, 0.26], [x, 1.19, 0]);
  }
  box(deck, chestnut, [7.66, 0.224, 0.19], [0, eaves - 0.35, 0]);
  for (const sign of [-1, 1]) {
    box(deck, oak, [1.28, 0.145, 0.154], [sign * 3.13, eaves - 0.78, 0]).rotation.z = -sign * 0.78;
    box(deck, chestnut, [0.142, 0.156, 1.47], [sign * 3.61, 1.22, -0.74]);
  }
  // The first bay stays open in front of the steps, the other three carry the PV railing.
  for (let bay = 0; bay < 3; bay++) {
    const x = -1.92 + (bay + 0.5) * 1.845;
    for (const angle of [-0.35, 0.35])
      box(deck, oak, [1.96, 0.098, 0.101], [x, 0.842, 0]).rotation.z = angle;
    for (const y of [0.5, 1.22]) box(deck, chestnut, [1.85, 0.119, 0.149], [x, y, 0]);
    box(deck, chestnut, [0.096, 0.76, 0.116], [x + 0.924, 0.84, 0]);
  }
  for (const x of [-2.08, 2.78]) {
    box(deck, iron, [0.21, 0.46, 0.27], [x, 2.06, -1.32]);
    box(deck, decor.rooms[0].lamp, [0.167, 0.321, 0.19], [x, 2.06, -1.221]);
    for (const y of [1.87, 2.25]) box(deck, iron, [0.265, 0.066, 0.32], [x, y, -1.25]);
    if (decor.plan.night) warmLight(deck, [x, 2.08, -0.888], 2.65);
  }
}

export function cabin(home: Group, decor: Interior) {
  const width = halfWidth * 2,
    depth = front - rear,
    z = (front + rear) / 2;
  if (decor.plan.inspect) {
    gardenWall(home, decor, [0, 0, rear], width, eaves, spruce);
    gardenWall(home, decor, [-halfWidth, 0, z], depth, eaves, spruce, true);
    for (let i = -12; i <= 12; i++) {
      const height = ridge - eaves - Math.abs(i * 0.29) * cabinPitch;
      box(
        home,
        i % 3 ? oak : spruce,
        [0.275, height, 0.055],
        [i * 0.29, eaves + height / 2, rear - 0.026],
      );
    }
    box(home, chestnut, [width + 0.28, 0.19, 0.28], [0, eaves, rear - 0.15]);
  } else {
    box(home, spruce, [width, eaves, 0.21], [0, eaves / 2, rear]);
    box(home, spruce, [0.21, eaves, depth], [-halfWidth, eaves / 2, z]);
  }
  box(home, limestone, [width + 0.32, 0.37, depth + 0.28], [0, 0.12, z]);
  elevation(home, decor, {
    at: [0, 0, front],
    width,
    height: eaves,
    count: 4,
    doorIndex: 0,
    finish: spruce,
    seed: 3,
  });
  elevation(home, decor, {
    at: [halfWidth, 0, z],
    width: depth,
    height: eaves,
    count: 3,
    side: true,
    finish: spruce,
    seed: 7,
  });
  loft(home, decor);
  roof(home, decor);
  porch(home, decor);
  ceilingLight(home, [0.53, 2.68, front - 1], decor.plan.lamps[0]);
}
