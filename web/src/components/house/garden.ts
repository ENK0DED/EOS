/** Landscape, pedestrian access and parking. World distances are in metres. */
import {
  CylinderGeometry,
  DodecahedronGeometry,
  Group,
  Vector3,
  type Material,
} from "three/webgpu";
import { detail, gravel, paint, randomSequence, surface } from "./materials";
import { box, mesh, warmLight } from "./parts";
import type { Layout, Motion } from "./layout";
import { flowerBeds, planting, turfColor, type Tree } from "./planting";
import { exposed, snowCover } from "./weather";
import { foliage, type Bed } from "./foliage";
import { leafFall, wildlife } from "./life";
export { gardenActive } from "./life";

const walkStart = 3.55;
const driveStart = 1.5;

function lawn(plan: Layout, beds: Bed[], trees: Tree[]) {
  const size = 512;
  const snow = snowCover(plan.weather);
  const wooded = plan.shape === "cabin";
  const [red, green, blue] = turfColor(plan);
  const grass = paint(size, (ctx) => {
    const random = randomSequence();
    const turf = ctx.createImageData(size, size);
    for (let y = 0; y < size; y++) {
      const row = Math.sin(y / 9) * 5 + Math.cos(y / 26) * 8;
      for (let x = 0; x < size; x++) {
        const i = (y * size + x) * 4;
        const patch = Math.sin(x / 8 + row * 0.1) + Math.cos(x / 26);
        const blade = (random() - 0.5) * 53 + row + patch * 5;
        const cover = Math.min(1, snow * (1 + 0.14 * patch));
        turf.data[i] = red + (242 - red) * cover + blade;
        turf.data[i + 1] = green + (247 - green) * cover + blade;
        turf.data[i + 2] = blue + (254 - blue) * cover + blade;
        turf.data[i + 3] = 255;
      }
    }
    ctx.putImageData(turf, 0, 0);
    // Fallen needles on the woodland floor and bark chips under the borders.
    ctx.scale(size / (plan.halfX * 2), size / (plan.halfZ * 2));
    ctx.translate(plan.halfX, plan.halfZ);
    ctx.globalAlpha = (1 - snow) * 0.68;
    ctx.fillStyle = wooded ? "#4a3522" : "#6f5539";
    for (const { x, z, radius } of beds) {
      ctx.beginPath();
      ctx.ellipse(x, z, radius * 1.21, radius * 1.06, x, 0, Math.PI * 2);
      ctx.fill();
    }
    for (let i = 0; i < (wooded ? 5500 : 2100); i++) {
      const x = random() * 2 * plan.halfX - plan.halfX;
      const z = random() * 2 * plan.halfZ - plan.halfZ;
      if (!wooded && x > -7.3 && z > -6 && x < plan.right + 0.6) continue;
      ctx.fillStyle = i % 3 === 0 ? "#cb985e" : "#513927";
      ctx.fillRect(x, z, 0.03 + random() * 0.09, 0.04);
    }
    if (plan.season === "autumn" || plan.season === "spring") {
      const petals = plan.season === "spring";
      for (const tree of trees) {
        if (tree.evergreen || (petals && !tree.blossom)) continue;
        for (let i = 0; i < (petals ? 70 : 260); i++) {
          const angle = random() * 2 * Math.PI;
          const r = tree.spread * (0.32 + 1.57 * random());
          ctx.fillStyle = petals ? "#ffd9dc" : ["#b74717", "#833617", "#f7af3e"][i % 3];
          ctx.fillRect(tree.x + r * Math.cos(angle), tree.z + r * Math.sin(angle), 0.11, 0.073);
        }
      }
    }
  });
  return detail(surface(0xffffff, grass), "grass");
}

function paving(plot: Group, plan: Layout, beds: Bed[], trees: Tree[]) {
  const { weather, shape, halfX, halfZ } = plan;
  const castle = shape === "castle";
  const random = randomSequence();
  const kerb = exposed(detail(surface(castle ? 0x7d7771 : 0x9ea5a4), "stone"), weather);
  const palette = castle
    ? [0xa29a8e, 0x89837a, 0xc5bdb1, 0xb1a695]
    : shape === "row"
      ? [0x9b6551, 0xb47459, 0xad6e57, 0x995d48]
      : [0xd6d1c5, 0xccc6b8, 0xbab8b2, 0xdedbcf];
  const stones = palette.map((c) => exposed(detail(surface(c), "paving"), weather));
  const edge = halfZ - 0.05;
  box(plot, kerb, [halfX * 2, 0.37, halfZ * 2], [0, -0.32, 0]);
  box(plot, stones[0], [halfX * 2, 0.105, halfZ * 2], [0, -0.118, 0]);
  box(plot, lawn(plan, beds, trees), [halfX * 2 - 0.09, 0.1, halfZ * 2 - 0.09], [0, -0.05, 0]);

  function pave(
    center: number,
    width: number,
    start: number,
    height: number,
    slab: number,
    rows: number,
  ) {
    const columns = Math.max(1, Math.round(width / slab));
    const dx = width / columns;
    const dz = (edge - start) / rows;
    const seam = castle ? 0.022 : 0.014;
    box(plot, kerb, [width, 0.018, edge - start], [center, 0.009, (edge + start) / 2]);
    for (let i = 0; i < rows; i++) {
      // Half-length end stones keep the running bond flush with each kerb.
      const offset = columns > 1 && i % 2 ? 0.5 : 0;
      for (let j = 0; j < columns + offset; j++) {
        const left = Math.max(j - offset, 0);
        const right = Math.min(j + 1 - offset, columns);
        const material = stones[Math.floor(random() * stones.length)];
        box(
          plot,
          material,
          [(right - left) * dx - seam, height, dz - seam],
          [center + (left + right - columns) * 0.5 * dx, height / 2, start + (i + 0.5) * dz],
        );
      }
    }
  }
  if (shape === "cabin") {
    const grit = exposed(gravel(), weather, "gravel");
    box(
      plot,
      grit,
      [plan.width, 0.075, edge - driveStart],
      [plan.driveX, 0.0375, (edge + driveStart) / 2],
    );
    const boards = [0x92603e, 0x714833, 0x92694e].map((c) =>
      exposed(detail(surface(c), "wood"), weather, "wood"),
    );
    const depth = (edge - walkStart) / 30;
    for (let i = 0; i < 30; i++)
      box(
        plot,
        boards[i % 3],
        [plan.walkWidth, 0.065, depth - 0.018],
        [plan.entries[0], 0.0325, walkStart + (i + 0.5) * depth],
      );
  } else {
    pave(
      plan.driveX,
      plan.width,
      driveStart,
      0.075,
      castle ? 0.38 : shape === "row" ? 0.48 : 0.78,
      castle ? 29 : shape === "row" ? 21 : 13,
    );
    for (const x of plan.entries)
      pave(
        x,
        plan.walkWidth,
        walkStart,
        0.065,
        castle ? 0.38 : shape === "row" ? 0.43 : 1.75,
        castle ? 22 : shape === "row" ? 16 : 10,
      );
    if (castle) {
      const start = plan.entries[0] + plan.walkWidth / 2 + 0.59;
      const width = plan.left - 0.13 - start;
      pave(start + width / 2, width, 5.02, 0.057, 0.37, 17);
    }
  }
  for (const x of [plan.left - 0.07, plan.right + 0.07]) {
    box(plot, kerb, [0.13, 0.098, edge - driveStart], [x, 0.049, (edge + driveStart) / 2]);
  }
  for (const x of plan.entries)
    for (const sign of [-1, 1]) {
      const side = x + sign * (plan.walkWidth / 2 + 0.065);
      box(plot, kerb, [0.11, 0.07, edge - walkStart], [side, 0.035, (edge + walkStart) / 2]);
    }
  // The recessed row-house doors and castle gate have shallower thresholds.
  if (shape === "row" || castle) {
    for (const x of plan.entries)
      box(plot, kerb, [plan.walkWidth, 0.065, 0.16], [x, 0.0325, walkStart - 0.08]);
  }
  if (plan.pump || plan.inverter || plan.battery) {
    // Keep an accessible strip alongside the utility rack and the pump's plinth.
    const start = plan.pump ? plan.pumpZ + 1.31 : plan.serviceZ - 0.75;
    const count = Math.ceil((driveStart - start) / 0.55);
    for (let i = 0; i < count; i++) {
      const z = start + i * 0.55;
      box(plot, kerb, [0.73, 0.04, 0.45], [plan.serviceX + 1.08, 0.02, z]);
    }
  }
}

function bench(plot: Group, x: number, z: number, timber: Material, frame: Material) {
  for (const dx of [-0.78, 0.78]) {
    box(plot, frame, [0.095, 0.44, 0.47], [x + dx, 0.22, z]);
    box(plot, frame, [0.09, 0.45, 0.075], [x + dx, 0.66, z - 0.23]).rotation.x = -0.14;
  }
  for (let i = 0; i < 4; i++) box(plot, timber, [2.16, 0.065, 0.11], [x, 0.47, z - 0.2 + i * 0.13]);
  for (let i = 0; i < 2; i++)
    box(plot, timber, [2.16, 0.14, 0.065], [x, 0.7 + i * 0.16, z - 0.27 - i * 0.025]).rotation.x =
      -0.14;
}

/** A pair of low daybeds on a tiled terrace. */
function terrace(plot: Group, x: number, timber: Material, stone: Material, linen: Material) {
  for (let i = -2; i <= 2; i++) {
    for (let j = -1; j <= 1; j++)
      box(plot, stone, [0.83, 0.058, 0.87], [x + i * 0.85, 0.029, 6.46 + j * 0.89]);
  }
  for (const center of [x - 0.86, x + 0.86]) {
    for (const dx of [-0.28, 0.28]) {
      box(plot, timber, [0.089, 0.12, 1.94], [center + dx, 0.31, 6.44]);
      for (const z of [5.73, 7.15]) box(plot, timber, [0.09, 0.22, 0.09], [center + dx, 0.16, z]);
    }
    box(plot, linen, [0.75, 0.14, 1.3], [center, 0.435, 6.76]);
    box(plot, linen, [0.75, 0.14, 0.79], [center, 0.625, 5.78]).rotation.x = 0.56;
    box(plot, timber, [0.65, 0.085, 0.16], [center, 0.886, 5.61]).rotation.x = 0.56;
  }
  box(plot, timber, [0.29, 0.37, 0.29], [x, 0.23, 6.26]);
  box(plot, timber, [0.51, 0.061, 0.51], [x, 0.44, 6.26]);
}

function bicycleStands(plot: Group, x: number, stone: Material, iron: Material) {
  box(plot, stone, [2.91, 0.05, 2.67], [x, 0.025, 6.5]);
  for (let i = -1; i <= 1; i++) {
    const center = x + i * 0.89;
    box(plot, iron, [0.064, 0.067, 1.13], [center, 0.84, 6.42]);
    box(plot, iron, [0.044, 0.044, 1.08], [center, 0.44, 6.42]);
    for (const z of [5.89, 6.95]) box(plot, iron, [0.064, 0.82, 0.064], [center, 0.43, z]);
  }
}

function woodpile(plot: Group, x: number, z: number, timber: Material) {
  const log = new CylinderGeometry(1, 1, 1, 10);
  const bark = detail(surface(0x4f3427), "bark");
  for (let row = 0; row < 4; row++) {
    for (let i = 0; i < 8 - row; i++) {
      const center = x + (i - (7 - row) / 2) * 0.24;
      const y = 0.12 + row * 0.21;
      const depth = 0.56 + (i % 3) * 0.035;
      const billet = mesh(plot, log, bark, [center, y, z]);
      billet.scale.set(0.12, depth, 0.12);
      billet.rotation.x = Math.PI / 2;
      const end = mesh(plot, log, timber, [center, y, z + depth / 2]);
      end.scale.set(0.097, 0.02, 0.097);
      end.rotation.x = Math.PI / 2;
    }
  }
}

export function garden(plot: Group, plan: Layout, motions: Motion[]) {
  const { shape, weather, halfX, halfZ, entries, walkWidth, left, right, homeX, night } = plan;
  const trees = planting(plan);
  const { bush, grass, flowers, cluster, beds } = foliage(plot, plan, trees, motions);
  const random = randomSequence();
  const timber = exposed(detail(surface(0xb58055), "wood"), weather, "wood");
  const graphite = surface(0x344452);
  const granite = exposed(detail(surface(0x948f83), "stone"), weather);
  const stone = new DodecahedronGeometry();
  function rock(x: number, z: number, r: number) {
    const part = mesh(plot, stone, granite, [x, r * 0.4, z]);
    part.scale.set(r, r * 0.67, r * 0.77);
    part.rotation.set(random() * 0.35, random() * 2, random() * 0.3);
  }
  const cabin = shape === "cabin";
  const castle = shape === "castle";
  const row = shape === "row";
  const flower = shape === "villa" ? 0xffe6a1 : shape === "bungalow" ? 0xf67799 : 0xb193fa;
  const accent = cabin ? 0xffbc2c : row ? 0xf08452 : 0xe75d89;
  const bedX = (entries[entries.length - 1] + walkWidth / 2 + left) / 2;

  leafFall(plot, plan, trees, motions);
  wildlife(plot, plan, motions);
  if (cabin) woodpile(plot, bedX, 5.65, timber);
  for (let i = 0; i < 12; i++) {
    const x = -halfX + 0.87 + random() * 0.78;
    const z = -halfZ + 1.06 + i * 1.45;
    bush(x, z, 0.43 + random() * 0.29, i % 3 === 0 ? flower : 0);
    if (cabin || castle) rock(x + 0.67, z + 0.52, 0.35 + random() * 0.54);
    grass(x + 0.31, z + 0.5, 1.45);
  }
  for (let i = 0; i < 9; i++) {
    const x = right + 0.85 + random() * (plan.double ? 0.41 : 0.78);
    const z = 1.84 + i * 0.9 + random() * 0.25;
    bush(x, z, 0.32 + random() * 0.31, i % 3 === 1 ? flower : 0);
    grass(x - 0.27, z + 0.31, 1.21);
    grass(x + 0.55, z - 0.3);
    grass(x + 0.38, z + 0.26, 0.72);
    if (i % 3 === 2) {
      if (cabin || castle) rock(x + 0.3, z - 0.33, 0.51);
      else bush(x + 0.37, z - 0.4, 0.33, flower, 0.3);
    }
  }
  for (let i = 0; i < 10; i++)
    bush(-4.46 + i * 1.34, -6.87 + random() * 0.44, 0.46 + random() * 0.27);
  if (!plan.design.garage) {
    for (let i = 0; i < 6; i++) bush(right + 0.36, -5.93 + i * 0.94, 0.34 + random() * 0.12);
  }
  if (row) {
    for (const x of entries) {
      for (let i = 0; i < 8; i++) {
        bush(x + 1.46, 4.98 + i * 0.61, 0.39, 0, 0.26);
      }
      for (const z of [5.4, 7.26, 9.12]) {
        box(plot, timber, [0.095, 0.81, 0.095], [x + 1.46, 0.405, z]);
      }
      for (const y of [0.36, 0.68]) box(plot, timber, [0.056, 0.086, 3.78], [x + 1.46, y, 7.26]);
    }
  } else if (castle) {
    for (const sign of [-1, 1]) {
      const x = entries[0] + sign * (walkWidth / 2 + 0.34);
      for (let i = 0; i < 9; i++) {
        const z = 5.28 + i * 0.52;
        box(plot, granite, [0.48, i === 8 ? 0.98 : 0.47, 0.5], [x, i === 8 ? 0.49 : 0.235, z]);
        box(plot, granite, [0.59, 0.094, 0.515], [x, i === 8 ? 1.026 : 0.511, z]);
      }
      if (sign < 0)
        for (let i = 0; i < 6; i++) rock(x - 0.79, 5.63 + i * 0.7, 0.32 + random() * 0.33);
    }
  } else {
    if (shape === "villa") {
      terrace(plot, bedX, timber, granite, exposed(surface(0xfcf1dc), weather));
    } else if (shape === "apartment") {
      bicycleStands(plot, bedX, granite, graphite);
      const seating = entries[0] - 3.56;
      box(plot, granite, [2.86, 0.04, 1.47], [seating, 0.02, 6.41]);
      bench(plot, seating, 6.32, timber, graphite);
    } else if (shape === "house") {
      box(plot, granite, [3.21, 0.04, 1.51], [bedX, 0.02, 6.72]);
      bench(plot, bedX, 6.55, timber, graphite);
      for (const x of [bedX - 1.43, bedX + 1.43]) {
        box(plot, graphite, [0.54, 0.45, 0.54], [x, 0.26, 6.58]);
        cluster(new Vector3(x, 0.77, 6.58), 0.41, 0.43, 120, 0.24, 0xfff0cc);
      }
    } else if (shape === "bungalow") {
      // Low flowering shrubs and boulders leave a clear view over the single storey.
      for (let i = 0; i < 12; i++) {
        const x = bedX - 1.87 + i * 0.34;
        const z = 5.94 + Math.sin(i * 0.62) * 0.49;
        bush(x, z, 0.29 + random() * 0.4, i % 2 ? flower : 0xffefd3);
        if (i % 3 === 0) rock(x, z + 0.56, 0.38 + random() * 0.41);
      }
    }
    for (let i = 0; i < 7; i++) {
      const x = bedX + (i - 3) * 0.47;
      const z = 8.61 + random() * 0.48;
      bush(x, z, 0.28 + random() * 0.22, i % 2 ? flower : 0);
      grass(x, z - 0.41);
      if (cabin || shape === "bungalow") rock(x, 7.55, 0.18 + random() * 0.28);
    }
    if (shape === "house")
      for (const x of [homeX - 3.18, homeX + 3.18]) {
        box(plot, graphite, [0.64, 0.57, 0.62], [x, 3.67, 3.93]);
        cluster(new Vector3(x, 4.16, 3.93), 0.41, 0.53, 160, 0.22, flower);
      }
  }
  for (let i = 0; i < 8; i++) {
    const x = entries[0] - walkWidth / 2 - 1.11 - random() * 0.67;
    const z = 4.94 + i * 0.58;
    if (shape === "apartment" && z > 5.34 && z < 7.72) continue;
    if (cabin || castle) rock(x - 0.33, z, 0.24 + random() * 0.34);
    bush(x, z, 0.37 + random() * 0.22, i % 2 ? flower : 0);
    grass(x + 0.27, z + 0.34);
  }
  for (const patch of flowerBeds(plan)) flowers(patch.x, patch.z, patch.accent ? accent : flower);
  // A low understorey tucks under the rightmost tree, clear of the service bay.
  for (let i = 0; i < 6; i++) {
    const x = halfX - 0.71 - 0.38 * random();
    const z = -9.14 + i * 0.72;
    bush(x, z, 0.32 + random() * 0.22, i % 3 ? 0 : flower, 0.32);
    grass(x - 0.31, z + 0.28, 1.31);
    if ((cabin || castle) && i % 2) rock(x - 0.57, z, 0.41);
  }
  if (cabin) {
    // Grass in the gaps between trunks along the woodland edge.
    for (let i = 0; i < 28; i++) {
      const x = -9.75 + i * 0.69;
      const z = -9.44 + random() * 1.74;
      grass(x, z, 0.71 + random() * 0.64);
      if (i % 5 === 0) rock(x + 0.32, z + 0.22, 0.17 + random() * 0.26);
    }
  }
  paving(plot, plan, beds, trees);
  const lamp = surface(0xfdf4e0);
  if (night) {
    lamp.emissive.set(0xffb74b);
    lamp.emissiveIntensity = 2.4;
  }
  function bollard(x: number, z: number, base: number, inward: number, intensity: number) {
    box(plot, graphite, [0.26, 0.073, 0.26], [x, base + 0.036, z]);
    box(plot, cabin ? timber : graphite, [0.13, 0.54, 0.13], [x, base + 0.27, z]);
    box(plot, graphite, [0.197, 0.042, 0.197], [x, base + 0.52, z]);
    box(plot, lamp, [0.17, 0.145, 0.17], [x, base + 0.61, z]);
    box(plot, graphite, [0.22, 0.045, 0.22], [x, base + 0.7, z]);
    if (night) warmLight(plot, [x + inward, base + 0.6, z], intensity);
  }
  for (const x of entries)
    for (const sign of [-1, 1])
      bollard(
        x + sign * (walkWidth / 2 + 0.34),
        8.34,
        castle ? 0.57 : 0,
        -sign * 0.14,
        castle ? 4.3 : 2.45,
      );
  bollard(right + 0.32, 8.77, 0, -0.18, 1.64);
}
