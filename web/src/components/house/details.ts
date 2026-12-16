import {
  type Group,
  InstancedMesh,
  Matrix4,
  MeshStandardMaterial,
  SphereGeometry,
  Sprite,
  SpriteMaterial,
  Vector3,
} from "three/webgpu";
import { group, type Point } from "./parts";
import { homeZ, type Layout, type Motion } from "./layout";
import { paint } from "./materials";
import { downwind, gust } from "./wind";

export function curtain(parent: Group, at: Point) {
  const panel = group(parent, at);
  panel.userData.curtain = true;
  return panel;
}

export function moveCurtains(root: Group, plan: Layout, motions: Motion[]) {
  let index = 0;
  root.traverse((part) => {
    if (!part.userData.curtain) return;
    const phase = ++index * 1.94;
    part.traverse((child) => {
      child.userData.moving = true;
    });
    motions.push((t, weather = plan.weather) => {
      const breeze = 0.005 + 0.036 * weather.wind * gust(t);
      part.rotation.x = breeze * (1.1 + Math.cos(phase + t * 1.46));
      part.rotation.z = breeze * Math.sin(phase + t * 1.75);
    });
  });
}

// Keep roof effects with the weather that produced them, so the outgoing
// smoke and runoff survive a temperature change until their layer fades.
export function roofWeather(parent: Group, plan: Layout) {
  const cold =
    plan.weather.temperature != null
      ? plan.weather.temperature < 10
      : plan.season === "winter" || plan.weather.frost;
  const opening = cold ? chimney(plan) : undefined;
  const wet =
    ["drizzle", "rain", "sleet"].includes(plan.weather.precipitation) ||
    (plan.weather.wet ?? 0) > 0.42;
  if (!opening && !wet) return;
  const root = group(parent, [plan.homeX, 0, homeZ]);
  const smoke = opening && plume(root, plan, opening);
  const drops = wet ? runoff(root, plan) : undefined;
  return (time: number, weight: number) => {
    smoke?.(time, weight);
    drops?.(time, weight);
  };
}

function chimney(plan: Layout): Point | undefined {
  switch (plan.shape) {
    case "cabin":
      return [-1.85, 7.82, -2.16];
    case "row":
      return [-0.45, 7.32, -2.62];
    case "house":
      return [-1.6, 9.86, -2.94];
  }
}

function plume(root: Group, plan: Layout, source: Point) {
  const texture = paint(64, (ctx) => {
    const radial = ctx.createRadialGradient(32, 32, 1, 32, 32, 32);
    radial.addColorStop(0, "#fff");
    radial.addColorStop(0.45, "#ffffff8c");
    radial.addColorStop(1, "#ffffff00");
    ctx.fillStyle = radial;
    ctx.fillRect(0, 0, 64, 64);
  });
  const smoke = group(root, source);
  const puffs = Array.from({ length: 11 }, () => {
    const sprite = new Sprite(
      new SpriteMaterial({
        map: texture,
        color: plan.night ? 0xa9b8cb : 0xfdf9ed,
        transparent: true,
        depthWrite: false,
      }),
    );
    smoke.add(sprite);
    return sprite;
  });
  const wind = downwind(plan.weather);
  return (t: number, weight: number) => {
    puffs.forEach((puff, i) => {
      const age = (i / puffs.length + t * 0.235) % 1;
      const drift = 5.5 * age * Math.sqrt(age) * gust(t - age);
      puff.position.set(
        wind.x * drift + 0.21 * age * Math.sin(6 * age - t * 1.8),
        age * 2.85,
        wind.z * drift + 0.17 * age * Math.cos(8 * age - t),
      );
      puff.scale.setScalar(0.24 + age * 1.66);
      puff.material.opacity = weight * 0.44 * Math.min(1, age * 16) * (1 - age) ** 1.4;
    });
  };
}

const runoffPoints: Record<Layout["shape"], Point[]> = {
  house: [
    [4.32, 0.3, 4.56],
    [4.74, 5.46, 4.85],
    [-4.74, 5.46, 4.6],
  ],
  row: [
    [-1.51, 0.3, 4.09],
    [1.29, 0.3, 4.52],
    [4.09, 0.3, 4.14],
  ],
  villa: [
    [3.79, 6.21, 3.98],
    [-4.46, 6.21, 3.99],
  ],
  apartment: [
    [4.35, 10.07, 4.26],
    [-4.34, 10.07, 4.3],
  ],
  bungalow: [
    [4.27, 3.02, 3.1],
    [-4.21, 3.35, 4.65],
  ],
  castle: [
    [2.78, 5.97, 3.54],
    [-2.78, 5.97, 3.54],
  ],
  cabin: [
    [4.45, 3.24, 5.16],
    [-4.45, 3.24, 5.16],
    [4.45, 3.24, 1.81],
  ],
};

function runoff(root: Group, plan: Layout) {
  const { weather } = plan;

  const sources = [...runoffPoints[plan.shape]];
  if (plan.design.garage) sources.push([plan.width + 4.21, 3.08, 2.48]);
  const water = new MeshStandardMaterial({
    color: 0xb8e0f6,
    roughness: 0.065,
    transparent: true,
    depthWrite: false,
    opacity: 0.61,
  });
  const drops = new InstancedMesh(new SphereGeometry(1, 6, 4), water, sources.length * 4);
  drops.frustumCulled = false;
  root.add(drops);
  const matrix = new Matrix4();
  const pos = new Vector3();
  const wind = downwind(weather);
  return (t: number, weight: number) => {
    water.opacity = 0.61 * weight;
    const breeze = gust(t);
    sources.forEach(([x, y, z], i) => {
      const duration = Math.sqrt((y - 0.09) / 4.905);
      const cycle = duration + 0.15 + 1.6 * (1 - weather.intensity);
      for (let j = 0; j < 4; j++) {
        const age = (t + i * 0.41 + (j * cycle) / 4) % cycle;
        const radius = age > duration ? 0 : 0.018 + 0.005 * j;
        const drift = breeze * age * age * 0.91;
        pos.set(x + wind.x * drift, y - 4.905 * age * age, z + wind.z * drift);
        matrix.makeScale(radius, radius * (1.34 + 8 * age), radius).setPosition(pos);
        drops.setMatrixAt(4 * i + j, matrix);
      }
    });
    drops.instanceMatrix.needsUpdate = true;
  };
}
