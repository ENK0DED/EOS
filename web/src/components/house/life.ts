/** Season-dependent details that move on the house renderer's shared clock. */
import { Color, Group, InstancedMesh, Object3D, OctahedronGeometry } from "three/webgpu";
import { cabinPitch, snowCover, type Layout, type Motion } from "./layout";
import { leafDrifts, type Tree } from "./planting";
import { randomSequence, surface } from "./materials";
import { downwind, gust, gustDistance } from "./wind";

const autumnColors = [0xe16820, 0xffb339, 0xb43520, 0x983f1a];

function settledLeaves(plot: Group, plan: Layout) {
  const { shape, homeX, right } = plan;
  const random = randomSequence();
  const drifts = leafDrifts(plan);
  const scatter = new InstancedMesh(
    new OctahedronGeometry(),
    surface(0xffffff),
    (drifts.length + 3) * 32,
  );
  scatter.count = 0;
  scatter.receiveShadow = true;
  const leaf = new Object3D();
  const color = new Color();
  function patch(x: number, z: number, rx: number, rz: number, y: number, pitch = 0) {
    for (let i = 0; i < 32; i++) {
      const t = i * 2.4;
      const r = random() ** 0.74;
      const dx = Math.cos(t) * r * rx;
      const size = 0.067 + random() * 0.079;
      leaf.position.set(
        x + dx,
        y - dx * pitch + 0.024 + random() * 0.022 * (1 - r),
        z + Math.sin(t) * r * rz,
      );
      leaf.rotation.set(random() * 0.34, t, -Math.atan(pitch), "ZYX");
      leaf.scale.set(size * 0.71, size * 0.18, size);
      leaf.updateMatrix();
      scatter.setMatrixAt(scatter.count, leaf.matrix);
      scatter.setColorAt(scatter.count++, color.setHex(autumnColors[i % 4]));
    }
  }

  for (const [x, z, rx, rz, y] of drifts) patch(x, z, rx, rz, y);
  // Leaves catch at the eaves below the modules and on flat decks, keeping
  // the garage skylights clear. The angled patches follow the roof skin.
  if (shape === "cabin" || shape === "house") {
    const cabin = shape === "cabin";
    const pitch = cabin ? cabinPitch : 0.7;
    const run = cabin ? 4.14 : 4.52;
    const height =
      (cabin ? 7.3 : 8.84) + (cabin ? 0.102 : 0.095) * Math.hypot(1, pitch) - run * pitch;
    patch(homeX + run, 2.93, 0.12, 1.08, height, pitch);
    patch(homeX + run, -4.18, 0.12, 1.74, height, pitch);
  } else if (shape !== "castle" && shape !== "apartment") {
    const height = shape === "villa" ? 6.23 : shape === "row" ? 5.83 : 3.38;
    patch(homeX - 3.57, -1.71, 0.32, 1.26, height);
  }
  if (plan.design.garage && shape !== "cabin" && shape !== "castle")
    patch(right - 0.54, -3.1, 0.39, 1.27, 3.265);
  plot.add(scatter);
}

export function leafFall(plot: Group, plan: Layout, trees: Tree[], motions: Motion[]) {
  const petals = plan.season === "spring";
  if ((!petals && plan.season !== "autumn") || snowCover(plan.weather) >= 0.21) return;
  if (!petals) settledLeaves(plot, plan);
  const sources = trees.filter((tree) => !tree.evergreen && (!petals || tree.blossom));
  if (!sources.length) return;
  const falling = sources.length * 7;
  const wind = downwind(plan.weather);
  const count = falling + (!petals && plan.weather.wind > 0.12 ? 12 : 0);
  const drift = new InstancedMesh(new OctahedronGeometry(), surface(0xffffff), count);
  drift.frustumCulled = false;
  const shades = petals ? [0xffd0db, 0xffeee0, 0xffafb8] : autumnColors;
  for (let i = 0; i < count; i++) drift.setColorAt(i, new Color(shades[i % shades.length]));
  plot.add(drift);
  const leaf = new Object3D();
  function move(t: number, current = plan.weather) {
    const flow = current === plan.weather ? wind : downwind(current);
    const travel = gustDistance(t);
    const strength = gust(t);
    for (let i = 0; i < count; i++) {
      const skimming = i >= falling;
      const span = (skimming ? 3 : 7) + (i % 3);
      const age = (t / span + i * 0.618) % 1;
      const angle = i * 2.4 + age * 5;
      const distance = (travel - gustDistance(t - age * span)) * (skimming ? 0.74 : 0.51);
      const tree = sources[i % sources.length];
      const radius = tree.spread * (0.78 + 0.22 * Math.cos(i + age * 10));
      const x =
        (skimming ? plan.driveX + Math.sin(i) * 1.27 : tree.x + Math.sin(angle) * radius) +
        flow.x * distance;
      const z =
        (skimming ? 8.79 + Math.cos(i) * 0.72 : tree.z + Math.cos(angle) * radius) +
        flow.z * distance;
      const y = skimming
        ? 0.13 + Math.abs(Math.sin(angle * 2)) * strength * current.wind * 0.33
        : tree.height * (0.56 + (i % 3) * 0.09) * (1 - age) + 0.04;
      const fade = Math.max(
        0,
        Math.min(
          1,
          age * 9,
          (1 - age) * 8,
          (plan.halfX - Math.abs(x)) * 2,
          (plan.halfZ - Math.abs(z)) * 2,
        ),
      );
      const size = (petals ? 0.094 : 0.14) * fade;
      leaf.position.set(x, y, z);
      leaf.rotation.set(Math.sin(angle * 3), angle * 2, angle);
      leaf.scale.set(size * 0.69, size * 0.21, size);
      leaf.updateMatrix();
      drift.setMatrixAt(i, leaf.matrix);
    }
    drift.instanceMatrix.needsUpdate = true;
  }
  move(0);
  motions.push(move);
}

function flyable(plan: Layout) {
  const { night, weather } = plan;
  return (
    !night &&
    weather.precipitation === "none" &&
    weather.fog < 0.52 &&
    weather.wind < 0.57 &&
    !snowCover(weather)
  );
}

const birdTime = (t: number) => (t + 39) % 47;
const butterflyTime = (t: number) => t % 31;

/** Wake a calm scene for a short flight, then return to the idle frame rate. */
export function gardenActive(t: number, plan: Layout) {
  return flyable(plan) && (birdTime(t) < 6 || (plan.season === "summer" && butterflyTime(t) < 11));
}

export function wildlife(plot: Group, plan: Layout, motions: Motion[]) {
  if (!flyable(plan)) return;
  const flock = new InstancedMesh(new OctahedronGeometry(), surface(0xffffff), 48);
  flock.frustumCulled = false;
  flock.visible = false;
  plot.add(flock);
  const body = new Object3D();
  const part = new Object3D();
  const color = new Color();
  function piece(
    tone: number,
    x: number,
    y: number,
    z: number,
    length: number,
    width: number,
    depth: number,
    roll = 0,
  ) {
    part.position.set(x, y, z);
    part.scale.set(length, width, depth);
    part.rotation.z = roll;
    part.updateMatrix();
    flock.setMatrixAt(flock.count, part.matrix.premultiply(body.matrix));
    flock.setColorAt(flock.count++, color.setHex(tone));
  }
  motions.push((t) => {
    flock.visible = gardenActive(t, plan);
    if (!flock.visible) return;
    flock.count = 0;
    for (let i = 0; i < 2; i++) {
      const age = (birdTime(t) - i * 0.73) / 5.2;
      if (age <= 0 || age >= 1) continue;
      const arc = Math.sin(age * Math.PI);
      const forward = Math.floor((t + 39) / 47) % 2 ? 1 : -1;
      body.position.set(forward * (age - 0.5) * 21, 6.13 + 1.73 * arc - i * 0.5, 6.43 + arc + i);
      body.rotation.y = forward * 1.57;
      body.scale.setScalar(Math.min(1, arc * 4));
      body.updateMatrix();
      const flap = 0.12 + Math.sin(t * 19 + i) * 0.81 * Math.max(0, Math.cos(t * 2.1));
      piece(0x243342, 0, 0, 0, 0.081, 0.075, 0.267);
      piece(0x253343, 0, 0.034, 0.18, 0.069, 0.074, 0.106);
      for (const sign of [-1, 1]) {
        const elbow = Math.cos(flap) * 0.282;
        const lift = Math.sin(flap) * 0.282;
        piece(0x344459, sign * elbow * 0.5, lift * 0.5, 0, 0.174, 0.044, 0.14, sign * flap);
        piece(
          0x213040,
          sign * (elbow + 0.116),
          lift - 0.02,
          -0.054,
          0.169,
          0.031,
          0.083,
          -sign * 0.19,
        );
        piece(0x213040, sign * 0.043, 0, -0.241, 0.046, 0.027, 0.14);
      }
    }
    if (plan.season === "summer" && butterflyTime(t) < 11) {
      for (let i = 0; i < 2; i++) {
        const a = t * 1.86 + i * 1.43;
        const x = i ? plan.right + 0.8 : plan.entries[0] - plan.walkWidth / 2 - 0.92;
        body.position.set(
          x + 0.5 * Math.sin(a),
          1.12 + 0.42 * Math.sin(2 * a),
          7.43 + 1.29 * Math.sin(a * 0.41),
        );
        body.rotation.y = a;
        body.scale.setScalar(Math.min(1.15, (11 - butterflyTime(t)) * 2, butterflyTime(t) * 2));
        body.updateMatrix();
        const flap = 0.56 + 0.71 * Math.sin(29 * t + i);
        piece(0x472019, 0, 0, 0, 0.021, 0.024, 0.1);
        for (const sign of [-1, 1]) {
          const x = Math.cos(flap) * sign * 0.073;
          const y = Math.sin(flap) * 0.073;
          piece(0x371c19, x, y, 0.03, 0.098, 0.018, 0.088, sign * flap);
          piece(i ? 0xffaa0e : 0xffe379, x, y + 0.006, 0.03, 0.079, 0.021, 0.071, sign * flap);
          piece(
            i ? 0xff6515 : 0xffce44,
            x * 0.78,
            y * 0.78,
            -0.047,
            0.064,
            0.023,
            0.052,
            sign * flap,
          );
        }
      }
    }
    flock.instanceMatrix.needsUpdate = true;
    if (flock.instanceColor) flock.instanceColor.needsUpdate = true;
  });
}
