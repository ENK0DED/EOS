/** A single discharge lights the clouds and nearby surfaces. No repeated rapid pulses. */
import {
  CylinderGeometry,
  InstancedMesh,
  MeshBasicNodeMaterial,
  Object3D,
  PointLight,
  Vector3,
  type Group,
} from "three/webgpu";
import type { Weather } from "@/domain/weather";
import type { Motion } from "./layout";
import { randomSequence } from "./materials";

/** Deterministic timing shared with the volume shader, including a representative still at zero. */
export function strike(weather: Weather, seconds: number, live: boolean) {
  // All storm strengths share one clock so changing forecasts cannot cause
  // additional flashes during a crossfade.
  const period = 8.3;
  const elapsed = live ? seconds - 2.6 : 0;
  const index = Math.max(0, Math.floor(elapsed / period));
  const phase = elapsed - period * index - (index ? 1 + Math.sin(index * 2.45) : 0);
  const side = index % 2 ? 1 : -1;
  const start = new Vector3(
    side * (5.9 + 1.15 * Math.sin(index * 5.3)),
    12.35 + Math.sin(index * 1.83),
    -side * (5.8 + 0.95 * Math.sin(index * 4.7)),
  );
  const duration = 0.68 + weather.intensity * 0.19;
  const energy = phase < 0 ? 0 : Math.max(0, 1 - phase / duration) ** 2;
  return { index, side, start, energy, phase };
}

export function lightning(plot: Group, weather: Weather, motions: Motion[], live: boolean) {
  const flash = new PointLight(0xc0d9ff, 0, 17);
  plot.add(flash);
  const random = randomSequence();
  const geometry = new CylinderGeometry(0.94, 1, 1, 5);
  const layers = [
    { color: 0x5586fa, width: 5.4, opacity: 0.1 },
    { color: 0x79a9ff, width: 2.4, opacity: 0.41 },
    { color: 0xf3fbff, width: 1, opacity: 1 },
  ].map((layer, i) => {
    const material = new MeshBasicNodeMaterial({
      color: layer.color,
      transparent: true,
      depthWrite: false,
    });
    // 64 core segments + four 16-segment forks with two 4-segment tips each.
    const mesh = new InstancedMesh(geometry, material, 160);
    mesh.frustumCulled = false;
    mesh.renderOrder = 2 + i;
    plot.add(mesh);
    return { ...layer, mesh };
  });
  const piece = new Object3D();
  const up = new Vector3(0, 1, 0);

  // Recursively displace the midpoint. Each fork carries less current, and
  // therefore thins towards its tip. All filaments share three draw calls.
  function branch(a: Vector3, b: Vector3, levels: number, radius: number, main = false) {
    if (levels) {
      const n = a.distanceTo(b) * (levels === 6 ? 0.31 : 0.54);
      const mid = a
        .clone()
        .lerp(b, 0.5)
        .add(
          new Vector3(random() - 0.5, (random() - 0.5) * 0.59, random() - 0.5).multiplyScalar(n),
        );
      branch(a, mid, levels - 1, radius, main);
      // Branch outward on the long runs, subdivide into finer tips.
      if ((main && levels === 4) || (!main && levels === 3)) {
        const reach = main ? 2.3 + random() * 2.5 : 0.9 + random();
        const tip = mid
          .clone()
          .add(
            new Vector3(
              (random() > 0.5 ? 1 : -1) * reach,
              -reach * random(),
              (random() - 0.5) * reach,
            ),
          );
        tip.y = Math.max(0.35, tip.y);
        branch(mid, tip, main ? 4 : 2, radius * 0.54);
      }
      branch(mid, b, levels - 1, radius * (main ? 0.98 : 0.78), main);
      return;
    }
    const delta = b.clone().sub(a);
    const length = delta.length();
    piece.position.lerpVectors(a, b, 0.5);
    piece.quaternion.setFromUnitVectors(up, delta.normalize());
    for (const { mesh, width } of layers) {
      const size = radius * width;
      piece.scale.set(size, length + size, size);
      piece.updateMatrix();
      mesh.setMatrixAt(mesh.count++, piece.matrix);
    }
  }

  let previous = -1;
  let brightness = 0;
  let weight = 1;
  function illuminate(time: number) {
    const { index, side, start, phase, energy } = strike(weather, time, live);
    if (previous !== index && energy > 0) {
      for (const { mesh } of layers) mesh.count = 0;
      const end = new Vector3(side * (6.8 + random() * 1.4), 0.22, -side * (7.5 + random() * 1.35));
      branch(start, end, 6, 0.045 + 0.015 * weather.intensity, true);
      for (const { mesh } of layers) mesh.instanceMatrix.needsUpdate = true;
      flash.position.lerpVectors(start, end, 0.33);
      flash.color.setHex(index % 3 ? 0xbad5ff : 0xd5dcff);
      previous = index;
    }
    for (const { mesh, opacity } of layers) {
      mesh.visible = phase >= 0 && phase < 0.55;
      mesh.material.opacity = opacity * Math.min(1, Math.max(0, 1 - phase / 0.55) * 1.6);
    }
    brightness = (78 + 84 * weather.intensity) * energy;
    flash.intensity = brightness * weight;
  }
  illuminate(0);
  motions.push(illuminate);
  return (value: number) => {
    weight = value;
    flash.intensity = brightness * weight;
  };
}
