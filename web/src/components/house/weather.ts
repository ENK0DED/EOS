/** Weather in world space. Streaks, flakes and hail use the same camera and depth as the house. */
import {
  Color,
  Group,
  InstancedMesh,
  Mesh,
  MeshBasicNodeMaterial,
  MeshStandardNodeMaterial,
  Object3D,
  OctahedronGeometry,
  RingGeometry,
  type MeshStandardMaterial,
} from "three/webgpu";
import { materialOpacity, positionGeometry, uniform } from "three/tsl";
import { vehicles } from "./profiles";
import {
  snowCover,
  garageRidge,
  garagePitch,
  cabinPitch,
  castleTowers,
  homeZ,
  spireRadius,
  type Layout,
  type Motion,
} from "./layout";
import type { Weather } from "@/domain/weather";
import { randomSequence } from "./materials";
import { perimeter } from "./atmosphere";
import { lightning } from "./lightning";
import { impactRate, puddles, splash, type Impact } from "./puddles";
import { downwind, gust, gustDistance } from "./wind";

export { snowCover } from "./layout";
export { downwind } from "./wind";

// A porous finish retains moisture longer, but never becomes mirror-smooth.
const finishes = {
  stone: { drying: 0.9, darken: 0.35, roughness: 0.24 },
  wood: { drying: 0.62, darken: 0.4, roughness: 0.38 },
  metal: { drying: 1.8, darken: 0.17, roughness: 0.095 },
  gravel: { drying: 1.26, darken: 0.28, roughness: 0.55 },
};

/** Light scattered by snow or a smooth film of atmospheric water on exposed materials. */
export function exposed(
  material: MeshStandardMaterial,
  weather: Weather,
  substrate: keyof typeof finishes = "stone",
) {
  const cover = snowCover(weather);
  if (cover > 0) {
    material.color.lerp(new Color(0xf4f9ff), cover);
    material.roughness = weather.icy ? 0.09 : 0.83;
  } else if (weather.precipitation !== "none" || weather.wet) {
    const finish = finishes[substrate];
    const wet = weather.precipitation === "none" ? (weather.wet ?? 0) ** finish.drying : 1;
    material.color.multiplyScalar(1 - finish.darken * wet);
    material.roughness += (finish.roughness - material.roughness) * wet;
  }
  return material;
}

/** Upper envelope of the drive, roofs and vehicles in world coordinates. */
function surfaceHeight(plan: Layout, x: number, z: number) {
  if (x > plan.left && x < plan.right) {
    if (z < 1.6 && z > -4.7 && plan.design.garage) {
      if (plan.shape === "cabin" || plan.shape === "castle")
        return garageRidge(plan) - Math.abs(x - plan.driveX) * garagePitch(plan);
      return 3.43;
    }
    for (let i = 0; i < plan.cars.length; i++) {
      const body = vehicles[plan.cars[i].body];
      if (
        Math.abs(x - plan.stalls[i]) < body.width / 2 &&
        Math.abs(z - plan.carZ) < body.length / 2
      )
        return 0.08 + body.height * (Math.abs(z - plan.carZ) > body.length * 0.32 ? 0.6 : 1);
    }
    return 0.08;
  }
  const local = x - plan.homeX;
  const span = Math.abs(local);
  if (plan.shape === "castle") {
    // Only the tower in this quadrant can intercept the particle.
    const tower = castleTowers[(z < homeZ ? 0 : 2) + (local > 0 ? 1 : 0)];
    const distance = Math.hypot(local - tower.x, z - (homeZ + tower.z));
    if (distance < spireRadius) return tower.peak - (distance * tower.spire) / spireRadius;
  }
  if (span > 4.28 || z < -6.1 || z > 3.32) return 0.06;
  switch (plan.shape) {
    case "apartment":
      return 10.37;
    case "house":
      return 9.18 - 0.7 * span;
    case "castle":
      return 6.6;
    case "bungalow":
      return local < -1.4 ? 3.5 : z > 1.45 ? 0.18 : 3.15;
    case "cabin":
      return 7.4 - cabinPitch * span;
    case "row":
      return span < 1.4 ? 6.4 : 5.95;
    case "villa":
      return 6.35;
  }
}

const fades = new WeakMap<Group, (weight: number) => void>();

/** Uniform fades leave the underlying architecture and its materials untouched. */
export function fadeWeather(group: Group, weight: number) {
  fades.get(group)?.(weight);
}

export function precipitation(parent: Group, plan: Layout, motions: Motion[], live: boolean) {
  const { weather } = plan;
  if (weather.precipitation === "none" && !weather.wet) return;
  const plot = new Group();
  parent.add(plot);
  const sites: Impact[] = [];
  const water = puddles(plot, plan, motions, sites);
  const dim = weather.storm ? lightning(plot, weather, motions, live) : undefined;
  if (weather.precipitation !== "none") {
    falling(plot, plan, motions, live);
    if (weather.precipitation !== "snow" && weather.precipitation !== "grains") {
      splashes(plot, plan, motions, sites);
    }
  }
  const opacity = uniform(1);
  const mask = perimeter().mul(opacity);
  for (const part of plot.children) {
    if (part instanceof Mesh) {
      const { material } = part;
      material.opacityNode = (material.opacityNode ?? materialOpacity).mul(mask);
    }
  }
  fades.set(parent, (weight) => {
    opacity.value = weight;
    dim?.(weight);
  });
  return water;
}

function falling(plot: Group, plan: Layout, motions: Motion[], live: boolean) {
  const { weather } = plan;
  const { precipitation: kind, intensity, showers, storm } = weather;
  const wind = downwind(weather);
  const random = randomSequence();
  const fine = kind === "drizzle" || kind === "grains";
  const hail = kind === "hail";
  const snow = kind === "snow" || kind === "grains";
  // At the maximum portrait crop the upper ray crosses the nearest tall
  // plot corner at 30.1 m. Keep the same particle density in the taller field.
  const fallHeight = live ? 32 : 26;
  const count = Math.round(((fine ? 3150 : 2420) * intensity * fallHeight) / 26);
  const drops = new InstancedMesh(
    new OctahedronGeometry(1, snow || hail ? 1 : 0),
    new MeshBasicNodeMaterial({
      color: 0xffffff,
      transparent: true,
      opacity: snow || hail ? 0.91 : 0.64,
      depthWrite: false,
    }),
    count,
  );
  // Concentrate the water in the leading bead. The translucent trail follows
  // the drop along its local Y axis, including in the magnified view.
  if (kind === "rain" || kind === "drizzle") {
    const points = drops.geometry.attributes.position;
    for (let i = 0; i < points.count; i++) {
      if (points.getY(i) === 0) points.setY(i, -0.65);
    }
    drops.material.opacityNode = materialOpacity.mul(positionGeometry.y.mul(-0.45).add(0.75));
  }
  drops.frustumCulled = false;
  plot.add(drops);
  const p = new Object3D(),
    color = new Color();
  const width = plan.halfX * 2 + 2,
    depth = plan.halfZ * 2 + 2;
  const seeds = Array.from({ length: count }, (_, i) => {
    const flake = snow || (kind === "sleet" && random() < 0.46);
    const pellet = hail && (!storm || random() < 0.58);
    const size = (0.65 + random() * 0.7) * (fine ? 0.64 : 1);
    const radius = (flake ? 0.061 : pellet ? 0.055 + 0.024 * intensity : 0.022) * size;
    const length = flake
      ? radius * 1.14
      : pellet
        ? radius * 1.32
        : size * (0.12 + 0.17 * intensity);
    p.scale.set(radius, length, radius);
    p.updateMatrix();
    drops.setMatrixAt(i, p.matrix);
    // Ice in shade stays legible against a light dashboard above the roof.
    const ice = plan.night || i % 3 === 0 ? 0xffffff : i % 2 ? 0xb4cbe0 : 0xd5e6f4;
    drops.setColorAt(i, color.setHex(flake || pellet ? ice : i % 3 ? 0xb7d9f9 : 0x769dbb));
    return {
      x: random() * width,
      z: random() * depth,
      y: random() * fallHeight,
      speed: (flake ? 1.12 : pellet ? 7 : fine ? 4.7 : 8) * size,
      flake,
      streak: flake || pellet ? 0 : length,
    };
  });
  const matrix = drops.instanceMatrix;
  const wrap = (v: number, span: number) => (((v % span) + span) % span) - span / 2;
  const fall = (t: number) => {
    const travel = gustDistance(t);
    const speed = gust(t);
    for (let i = 0; i < seeds.length; i++) {
      const d = seeds[i],
        v = t * d.speed;
      const drift = travel * d.speed * (d.flake ? 3.12 : 1.18);
      // Spread some precipitation behind the cards along the camera’s horizontal axis.
      const spread = live && i % 5 === 0 ? (i % 2 ? 9 : -9) : 0;
      const x =
        spread +
        wrap(d.x + wind.x * drift + (d.flake ? 0.28 * Math.sin(t * 1.65 + d.z) : 0), width);
      const z = -spread + wrap(d.z + wind.z * drift, depth);
      const y = wrap(d.y - v, fallHeight) + fallHeight / 2;
      const outside =
        y < surfaceHeight(plan, x, z) ||
        (showers && Math.sin((x + z) * 0.78 + t * 0.4) < -0.45 && i % 5 !== 0);
      const offset = i * 16 + 12;
      if (d.streak) {
        // Shear the long axis along the instantaneous gust. The other columns
        // and length stay fixed, avoiding per-drop quaternion work each frame.
        matrix.array[offset - 8] = -wind.x * d.streak * speed * 1.18;
        matrix.array[offset - 6] = -wind.z * d.streak * speed * 1.18;
      }
      matrix.array[offset] = x;
      matrix.array[offset + 1] = outside ? -90 : y;
      matrix.array[offset + 2] = z;
    }
    matrix.needsUpdate = true;
  };
  fall(0);
  motions.push(fall);
}

function splashes(plot: Group, plan: Layout, motions: Motion[], sites: Impact[]) {
  const { intensity, precipitation } = plan.weather;
  const hail = precipitation === "hail";
  const rate = impactRate(plan.weather);
  const wind = downwind(plan.weather);
  const fallSpeed = hail ? 7 : precipitation === "drizzle" ? 4.7 : 8;
  const random = randomSequence();
  const pools = sites.length;
  for (let i = 0; i < Math.ceil(37 * intensity); i++) {
    const walk = i % 3 === 0;
    const x = walk
      ? plan.entries[(i / 3) % plan.entries.length] + (random() - 0.5) * plan.walkWidth * 0.78
      : plan.left + random() * plan.width;
    const z = walk ? 5.54 + random() * (plan.halfZ - 5.8) : 1.8 + random() * (plan.halfZ - 2.1);
    if (surfaceHeight(plan, x, z) > 0.2) continue;
    sites.push({ x, z, y: walk ? 0.065 : 0.075, start: random() });
  }
  if (!sites.length) return;
  const ripples = pools
    ? new InstancedMesh(
        new RingGeometry(0.92, 1, 24),
        new MeshBasicNodeMaterial({
          color: 0xe9f8ff,
          transparent: true,
          opacity: 0.51,
          depthWrite: false,
        }),
        pools,
      )
    : undefined;
  const impacts = new InstancedMesh(
    new OctahedronGeometry(1, 1),
    new MeshStandardNodeMaterial({
      color: 0xd0eeff,
      transparent: true,
      opacity: 0.91,
      depthWrite: false,
    }),
    sites.length * (hail ? 1 : 3) + pools,
  );
  impacts.frustumCulled = false;
  plot.add(impacts);
  if (ripples) {
    ripples.frustumCulled = false;
    plot.add(ripples);
  }
  const p = new Object3D();
  p.rotation.set(-Math.PI / 2, 0, 0);
  const bounce = (t: number) => {
    impacts.count = 0;
    if (ripples) ripples.count = 0;
    const travel = gustDistance(t);
    for (let i = 0; i < sites.length; i++) {
      const { y, start, extent = 0 } = sites[i];
      const cycle = t * rate + start;
      const phase = cycle % 1;
      const turn = (Math.floor(cycle) + start) * splash.turn;
      const offset = extent * splash.offset;
      const x = sites[i].x + offset * Math.cos(turn);
      const z = sites[i].z + offset * Math.sin(turn);
      const radius = 0.024 + splash.waveRadius * phase;
      // Trace the final part of the next drop's trajectory backwards from its
      // impact so even at close range a ripple starts where the bead lands.
      const remaining = (1 - phase) / rate;
      if (extent && remaining < 0.2) {
        const drift = (gustDistance(t + remaining) - travel) * fallSpeed * 1.18;
        const next = turn + splash.turn;
        const px = sites[i].x + offset * Math.cos(next) - wind.x * drift;
        const pz = sites[i].z + offset * Math.sin(next) - wind.z * drift;
        const py = y + remaining * fallSpeed;
        if (py > surfaceHeight(plan, px, pz)) {
          p.position.set(px, py, pz);
          p.scale.setScalar(hail ? 0.054 : 0.027);
          p.updateMatrix();
          impacts.setMatrixAt(impacts.count++, p.matrix);
        }
      }
      if (ripples && phase < 0.45 && radius < extent - offset) {
        p.scale.setScalar(radius);
        p.position.set(x, y + 0.006, z);
        p.updateMatrix();
        ripples.setMatrixAt(ripples.count++, p.matrix);
      }
      for (let j = 0; j < (hail ? 1 : 3); j++) {
        const angle = j * 2.094 + turn;
        const arc = phase * (1 - phase);
        p.position.set(
          x + Math.cos(angle) * phase * 0.22,
          y + arc * (hail ? 1.38 : 0.41),
          z + Math.sin(angle) * phase * 0.22,
        );
        p.scale.setScalar(hail ? 0.054 : 0.029 * (1 - phase));
        p.updateMatrix();
        impacts.setMatrixAt(impacts.count++, p.matrix);
      }
    }
    impacts.instanceMatrix.needsUpdate = true;
    if (ripples) ripples.instanceMatrix.needsUpdate = true;
  };
  bounce(0);
  motions.push(bounce);
}
