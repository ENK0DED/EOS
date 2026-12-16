/** Atmospheric scattering in the existing WebGPU composite, including transparent pixels. */
import {
  Color,
  Data3DTexture,
  LinearFilter,
  RedFormat,
  RepeatWrapping,
  Vector3,
  type Node,
  type PerspectiveCamera,
} from "three/webgpu";
import {
  Fn,
  If,
  float,
  mix,
  getViewPosition,
  screenUV,
  smoothstep,
  texture3D,
  uniform,
  vec3,
  vec4,
} from "three/tsl";
import type { Layout } from "./layout";
import { strike } from "./lightning";
import { randomSequence } from "./materials";
import { downwind, gustDistance } from "./wind";

/** Rounded edges on weather alone. Keep the plot and its shadows fully opaque. */
export function perimeter(start = 0.53) {
  const d = screenUV.mul(2).sub(1);
  const squared = d.mul(d);
  return smoothstep(start, 1, d.dot(d).mul(0.67).add(squared.dot(squared).mul(0.33))).oneMinus();
}

/** One repeating 32 KiB field, sampled with trilinear filtering at two scales. */
function turbulence() {
  const size = 32;
  const random = randomSequence();
  const data = Uint8Array.from({ length: size ** 3 }, () => random() * 256);
  const field = new Data3DTexture(data, size, size, size);
  field.format = RedFormat;
  field.magFilter = field.minFilter = LinearFilter;
  field.wrapS = field.wrapT = field.wrapR = RepeatWrapping;
  field.needsUpdate = true;
  return field;
}

export function createAtmosphere(
  color: Node<"vec4">,
  depth: Node<"vec4">,
  camera: PerspectiveCamera,
  live: boolean,
) {
  const field = turbulence();
  const projection = uniform(camera.projectionMatrixInverse);
  const world = uniform(camera.matrixWorld);
  const eye = uniform(camera.position);
  const drift = uniform(new Vector3());
  const density = uniform(0);
  const tint = uniform(new Color());
  const storm = uniform(0);
  const flash = uniform(0);
  const cloud = uniform(new Vector3());
  const output = Fn(() => {
    const result = color.toVar();
    If(density.add(storm).greaterThan(0), () => {
      // Unproject the actual offset viewport. Distances below are camera-space Z,
      // so the same slab stays around the plot at every zoom and azimuth.
      const surface = getViewPosition(screenUV, depth.r, projection);
      const end = surface.z.negate();
      const ray = world.mul(vec4(surface.div(end), 0)).xyz;
      const front = eye.length().sub(17).max(0);
      const thickness = float(0).toVar();
      const light = float(0).toVar();
      const vapor = float(0).toVar();
      for (let i = 0; i < 7; i++) {
        const distance = front.add(i * 5 + 2.5);
        // Only integrate the part of each slice in front of the nearest solid surface.
        const visible = end.sub(distance).mul(0.2).add(0.5).clamp();
        const point = eye.add(ray.mul(distance));
        const uv = point.sub(drift).mul(vec3(0.0048, 0.014, 0.0048));
        const low = texture3D(field, uv, 0).r;
        const high = texture3D(field, uv.mul(3.9).add(drift.mul(0.005)), 0).r;
        const billow = low.mul(0.69).add(high.mul(0.31));
        const banks = smoothstep(0.32, 0.74, billow).mul(visible);
        const nearGround = point.y.sub(2).abs().mul(0.078).oneMinus().clamp();
        const mist = banks.add(visible.mul(0.12)).mul(nearGround.mul(0.7).add(0.3));
        thickness.addAssign(mist);
        // High clouds are lit from inside, around the origin of the current bolt.
        const highCloud = smoothstep(6, 14, point.y).mul(banks.add(visible.mul(0.08)));
        vapor.addAssign(highCloud);
        const separation = point.sub(cloud);
        light.addAssign(highCloud.div(separation.dot(separation).mul(0.17).add(1)));
      }
      const fog = thickness.mul(density).mul(0.46);
      const rainCloud = vapor.mul(storm).mul(0.44);
      const amount = fog.add(rainCloud);
      const opacity = amount.negate().exp().oneMinus().mul(perimeter(0.29));
      const ambient = tint.rgb.mul(fog.add(rainCloud.mul(0.32))).div(amount.max(0.001));
      const scattered = ambient.add(vec3(0.59, 0.76, 1).mul(light).mul(flash).mul(2.4));
      result.assign(mix(result, vec4(scattered, 1), opacity));
    });
    return result;
  })();
  let last: number | undefined;
  return {
    output,
    update(plan: Layout, seconds: number) {
      const { weather, night } = plan;
      density.value = weather.fog;
      if (last !== undefined && last > seconds) {
        drift.value.set(0, 0, 0);
        last = undefined;
      }
      const elapsed = seconds - (last ?? 0);
      const target = weather.storm ? weather.intensity : 0;
      if (!live || last === undefined) storm.value = target;
      else storm.value += (target - storm.value) * (1 - Math.exp(-elapsed * 2.1));
      const travel = gustDistance(seconds) - gustDistance(last ?? 0);
      last = seconds;
      if (storm.value < 0.001) storm.value = 0;
      if (!density.value && !storm.value) return;
      tint.value.setHex(night ? 0x8299b6 : 0xc3d2e0);
      const wind = downwind(weather);
      drift.value.addScaledVector(wind, 2.1 * travel);
      // Slight convection keeps still air moving, including when wind data is absent.
      drift.value.x += elapsed * 0.21;
      drift.value.y = seconds * 0.038;
      if (weather.storm) {
        const arc = strike(weather, seconds, live);
        flash.value = arc.energy;
        cloud.value.copy(arc.start);
      } else flash.value = 0;
    },
    dispose: () => field.dispose(),
  };
}
