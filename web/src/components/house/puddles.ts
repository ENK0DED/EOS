/** Thin water over the paving. Reflections come from the scene's sky and garden probe. */
import {
  BufferGeometry,
  Float32BufferAttribute,
  Mesh,
  MeshPhysicalNodeMaterial,
  type Group,
} from "three/webgpu";
import {
  attribute,
  cameraViewMatrix,
  materialOpacity,
  smoothstep,
  uniform,
  uv,
  vec2,
  vec4,
} from "three/tsl";
import type { Weather } from "@/domain/weather";
import type { Layout, Motion } from "./layout";
import { pools } from "./pools";

export interface Impact {
  x: number;
  z: number;
  y: number;
  start: number;
  extent?: number;
}

// Shared by the CPU splash particles and the reflection shader.
export const splash = { turn: 2.4, offset: 0.32, waveRadius: 0.74 };

export function impactRate(weather: Weather) {
  return weather.precipitation === "hail" ? 1.3 : 0.8 + 1.3 * weather.intensity;
}

export function puddles(plot: Group, plan: Layout, motions: Motion[], sites: Impact[]) {
  const { weather } = plan;
  const patches = pools(plan);
  if (!patches.length) return;
  const vertices: number[] = [];
  const offsets: number[] = [];
  const ripples: number[] = [];
  const indices: number[] = [];
  for (const patch of patches) {
    const { x, y, z, start, bank, extent } = patch;
    sites.push({ x, y, z, start, extent });
    const center = vertices.length / 3;
    vertices.push(x, y, z);
    offsets.push(0, 0);
    ripples.push(start, extent, 0);
    for (let i = 0; i < bank.length; i++) {
      const [px, pz] = bank[i];
      vertices.push(px, y, pz);
      offsets.push(px - x, pz - z);
      ripples.push(start, extent, 1);
      indices.push(center, center + 1 + ((i + 1) % bank.length), center + i + 1);
    }
  }
  const geometry = new BufferGeometry();
  geometry.setAttribute("position", new Float32BufferAttribute(vertices, 3));
  geometry.setAttribute("uv", new Float32BufferAttribute(offsets, 2));
  geometry.setAttribute("ripple", new Float32BufferAttribute(ripples, 3));
  geometry.setIndex(indices);
  geometry.computeVertexNormals();
  const water = new MeshPhysicalNodeMaterial({
    color: 0x353c3e,
    ior: 1.333,
    roughness: 0.042,
    transparent: true,
    opacity: 0.78,
    depthWrite: false,
    envMapIntensity: plan.night ? 1.65 : weather.clouds > 0.65 ? 0.94 : 0.75,
  });
  // The lens curves at its contact with the paving. Let the slab texture and
  // seams show through where the film becomes very thin.
  const ripple = attribute("ripple", "vec3");
  const edge = smoothstep(0.57, 1, ripple.z);
  water.opacityNode = materialOpacity.mul(edge.mul(0.53).oneMinus());
  water.roughnessNode = edge.mul(0.21).add(0.042);
  const radius = uv().length();
  const radial = uv().div(radius.max(0.01));
  let slope = radial.mul(edge.mul(0.29));
  if (weather.precipitation !== "none") {
    // Deform the actual reflection normal as a wave travels out from each splash.
    const time = uniform(0);
    const cycle = time.add(ripple.x);
    const age = cycle.fract();
    const turn = cycle.floor().add(ripple.x).mul(splash.turn);
    const offset = vec2(turn.cos(), turn.sin()).mul(ripple.y).mul(splash.offset);
    const direction = uv().sub(offset);
    const distance = direction.length();
    const wave = distance.sub(age.mul(splash.waveRadius));
    const envelope = wave.mul(wave).mul(-96).exp().mul(age.oneMinus());
    slope = slope.add(
      direction.div(distance.max(0.01)).mul(wave.mul(55).sin()).mul(envelope).mul(0.35),
    );
    const rate = impactRate(weather);
    motions.push((seconds) => {
      time.value = seconds * rate;
    });
  }
  water.normalNode = cameraViewMatrix.mul(vec4(slope.x, 1, slope.y, 0)).xyz.normalize();
  const film = new Mesh(geometry, water);
  film.receiveShadow = true;
  plot.add(film);
  return water;
}
