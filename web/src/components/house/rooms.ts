/** Two furnished levels behind the front and return glazing. */
import { CylinderGeometry, Group, PointLight, SphereGeometry } from "three/webgpu";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { box, group, mesh, type Point } from "./parts";
import { curtain } from "./details";
import { detail, surface } from "./materials";

import type { Layout } from "./layout";
export function rooms(home: Group, plan: Layout) {
  const plaster = detail(surface(0xf6f5f1), "plaster");
  const oak = detail(surface(0xcba478), "wood");
  const linen = surface(0xe8dfce);
  const walnut = detail(surface(0x754331), "wood");
  const teal = surface(0x327070);
  const charcoal = surface(0x242c38);
  const persimmon = surface(0xc35835);
  const sage = surface(0x859e85);
  const midnight = surface(0x455172);
  const brass = surface(0xb67835);
  brass.metalness = 0.68;
  brass.roughness = 0.31;
  function pendant(parent: Group, at: Point, length: number, power: number, zone: number) {
    const strength = plan.lamps[zone];
    const bulb = surface(0xffefcd);
    bulb.emissive.set(0xffdd9b).multiplyScalar(3 * strength);
    const lamp = group(parent, at);
    box(lamp, charcoal, [0.026, length, 0.026], [0, length / 2, 0]);
    mesh(lamp, new CylinderGeometry(0.13, 0.31, 0.27, 20), brass, [0, 0.13, 0]);
    mesh(lamp, new SphereGeometry(0.14, 16, 10), bulb, [0, 0, 0]);
    if (strength > 0) {
      const light = new PointLight(0xffb969, power * 1.35 * strength, 5.2);
      light.position.y = -0.16;
      lamp.add(light);
    }
  }

  function sofa(parent: Group, at: Point) {
    const seat = group(parent, at);
    const cushion = new RoundedBoxGeometry(0.88, 0.28, 0.82, 2, 0.105);
    box(seat, walnut, [2.82, 0.23, 0.92], [0, 0.22, 0]);
    for (const x of [-0.9, 0, 0.9]) {
      mesh(seat, cushion, linen, [x, 0.46, 0.05]);
      mesh(seat, cushion, linen, [x, 0.76, -0.33]).rotation.x = 1.36;
    }
    for (const sign of [-1, 1]) {
      box(seat, linen, [0.2, 0.6, 0.95], [sign * 1.41, 0.5, 0]);
      const pillow = mesh(seat, cushion, sign === 1 ? teal : oak, [sign * 0.99, 0.83, 0.04]);
      pillow.scale.set(0.61, 0.66, 0.61);
      pillow.rotation.set(1.19, sign * 0.24, sign * 0.18);
    }
  }

  function bookcase(parent: Group, at: Point) {
    const shelf = group(parent, at);
    const colors = [teal, linen, walnut, brass];
    box(shelf, walnut, [1.74, 2.1, 0.31], [0, 1.05, 0]);
    for (let i = 0; i < 4; i++) {
      box(shelf, oak, [1.78, 0.06, 0.4], [0, 0.08 + i * 0.5, 0.03]);
      for (let j = 0; j < 8; j++) {
        const height = 0.25 + ((i * 3 + j) % 4) * 0.051;
        box(
          shelf,
          colors[(i + j) % 4],
          [0.12, height, 0.22],
          [-0.7 + j * 0.15, 0.11 + i * 0.5 + height / 2, 0.14],
        );
      }
    }
    return shelf;
  }

  function bedroom(room: Group) {
    const bed = group(room, [-0.95, 0, 2.25]);
    box(bed, midnight, [2.82, 0.028, 2.44], [0, 0.016, 0.28]);
    box(bed, walnut, [2.08, 0.31, 2.24], [0, 0.24, 0]);
    mesh(bed, new RoundedBoxGeometry(2.16, 1.22, 0.16, 2, 0.073), teal, [0, 0.64, -1.16]);
    mesh(bed, new RoundedBoxGeometry(2.09, 0.32, 2.21, 2, 0.085), linen, [0, 0.53, 0.025]);
    mesh(bed, new RoundedBoxGeometry(2.18, 0.21, 1.56, 2, 0.093), sage, [0, 0.68, 0.44]);
    box(bed, persimmon, [2.19, 0.084, 0.39], [0, 0.79, 0.78]);
    const pillow = new RoundedBoxGeometry(0.89, 0.22, 0.52, 2, 0.109);
    for (const sign of [-1, 1]) {
      mesh(bed, pillow, plaster, [sign * 0.487, 0.795, -0.69]).rotation.x = 0.22;
      box(bed, oak, [0.53, 0.61, 0.47], [sign * 1.41, 0.335, -0.84]);
      mesh(bed, new CylinderGeometry(0.123, 0.177, 0.26, 12), linen, [sign * 1.41, 0.94, -0.84]);
      box(bed, brass, [0.064, 0.19, 0.064], [sign * 1.41, 0.743, -0.84]);
    }
    for (let i = 0; i < 3; i++) {
      const x = -1.87 + i * 0.92;
      box(room, walnut, [0.79, 1.15, 0.064], [x, 1.61, 0.21]);
      box(room, linen, [0.71, 1.07, 0.024], [x, 1.61, 0.25]);
      box(room, [persimmon, sage, midnight][i], [0.52, 0.38 + 0.15 * i, 0.016], [x, 1.61, 0.27]);
    }
  }

  for (const [floor, height] of [
    [0.35, 2.68],
    [3.36, 2.43],
  ]) {
    const room = group(home, [0, floor, 0]);
    box(room, oak, [8.22, 0.18, 9.1], [0, -0.09, -0.43]);
    if (!plan.inspect) box(room, plaster, [0.14, height, 9], [-3.97, height / 2, -0.45]);
    if (!plan.inspect) box(room, plaster, [7.94, height, 0.14], [0, height / 2, -4.88]);
    box(room, floor < 1 ? sage : midnight, [6.06, height, 0.13], [-0.96, height / 2, 0.1]);
    // Folded linen panels frame the opening, leaving a clear view down into the room.
    const edge = floor < 1 ? 1.67 : 2.45;
    for (const sign of [-1, 1]) {
      const panel = curtain(room, [0, 2.36, 3.98]);
      for (let i = 0; i < 5; i++) {
        const x = (floor < 1 ? 1.17 : 0) + sign * (edge - i * 0.075);
        box(panel, floor < 1 ? linen : sage, [0.074, 2.34, 0.11], [x, -1.17, 0 - (i % 2) * 0.072]);
      }
    }
    if (plan.radiator)
      for (let i = 0; i < 11; i++)
        box(room, linen, [0.079, 0.6, 0.15], [1.26 + i * 0.102, 0.34, 3.83]);
    if (floor < 1) {
      sofa(room, [-0.02, 0, 2.49]);
      box(room, teal, [2.84, 0.03, 1.24], [0.4, 0.018, 3.27]);
      mesh(room, new CylinderGeometry(0.46, 0.46, 0.09, 24), walnut, [0.23, 0.43, 3.36]);
      box(room, brass, [0.14, 0.4, 0.14], [0.23, 0.21, 3.36]);
      bookcase(room, [2.82, 0, 1.3]).rotation.y = Math.PI / 2;
    } else bedroom(room);
    pendant(
      room,
      [floor < 1 ? 0.61 : -1.26, 1.68, 3.81],
      floor < 1 ? 1.12 : 2.92,
      14,
      floor < 1 ? 0 : 1,
    );
    if (floor > 1) {
      for (const z of [-3.02, 0.05, 3.1]) {
        box(
          room,
          z < 0 ? sage : z > 1 ? plaster : persimmon,
          [2.6, height, 0.09],
          [2.78, height / 2, z - 1.49],
        );
        if (z > 0 && z < 1) {
          bookcase(room, [3.36, 0, z - 0.64]).rotation.y = Math.PI / 2;
          continue;
        }
        if (z < 0) {
          // A writing desk, chair and monitor in the rear study.
          box(room, walnut, [0.85, 0.092, 2.09], [3.57, 0.79, z]);
          for (const dz of [-0.88, 0.88]) box(room, oak, [0.59, 0.78, 0.09], [3.58, 0.41, z + dz]);
          box(room, midnight, [0.089, 0.62, 1.05], [3.65, 1.24, z]);
          box(room, charcoal, [0.08, 0.21, 0.08], [3.63, 0.93, z]);
          box(room, persimmon, [0.68, 0.17, 0.69], [2.74, 0.47, z]);
          box(room, persimmon, [0.15, 0.71, 0.67], [2.43, 0.79, z]);
          box(room, charcoal, [0.11, 0.48, 0.11], [2.74, 0.25, z]);
          pendant(room, [3.57, 1.68, z + 0.71], 0.82, 5.6, 2);
          continue;
        }
        box(room, oak, [1.44, 0.79, 1.34], [3.08, 0.4, z - 0.27]);
        box(room, linen, [1.5, 0.08, 1.4], [3.08, 0.84, z - 0.27]);
        mesh(room, new CylinderGeometry(0.13, 0.1, 0.24, 10), brass, [3.71, 1, z - 0.07]);
        mesh(room, new SphereGeometry(0.23, 10, 8), teal, [3.71, 1.28, z - 0.07]);
        pendant(room, [3.66, 1.36, z - 1.08], 1.54, 5.2, 2);
      }
    }
  }
}
