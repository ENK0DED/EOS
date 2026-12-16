import {
  CatmullRomCurve3,
  CylinderGeometry,
  Group,
  PointLight,
  TubeGeometry,
  Vector3,
  type Material,
} from "three/webgpu";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { box, group, mesh, type Point } from "./parts";
import { detail, surface } from "./materials";
import type { Layout, Motion } from "./layout";
import { vehicleColors, batteryIndicators } from "./indicators";
import { chargePort, chargerMount } from "./profiles";
import { car } from "./cars";

const chrome = surface(vehicleColors.parked);
chrome.metalness = 0.72;
chrome.roughness = 0.28;
const charcoal = surface(0x1e252d);
const white = surface(0xecefe9);
const lamps = new Map<number, ReturnType<typeof surface>>();
function indicator(color: number) {
  const cached = lamps.get(color);
  if (cached) return cached;
  const led = surface(color);
  led.emissive.set(color).multiplyScalar(1.7);
  lamps.set(color, led);
  return led;
}
const teal = indicator(vehicleColors.charging);
const chargerLights = {
  parked: chrome,
  connected: indicator(vehicleColors.connected),
  charging: teal,
  discharging: indicator(vehicleColors.discharging),
};
const unlit = surface(batteryIndicators.unknown.color);
function spill(group: Group, position: Point, color = teal) {
  const light = new PointLight(color.color, 0.42, 1.56);
  light.position.set(...position);
  group.add(light);
}
function charger(scene: Group, index: number, plan: Layout) {
  const port = chargePort(plan, index);
  const { sign, outlet, plugged, socket } = port;
  const [edge] = outlet;
  const { centerY, z, width, height, depth } = chargerMount;
  const stand = group(scene, [edge, centerY, z]);
  box(stand, charcoal, [0.33, 0.12, 0.33], [0, -1.4, 0]);
  box(stand, charcoal, [0.14, 1.51, 0.13], [0, -0.75, 0]);
  mesh(stand, new RoundedBoxGeometry(width, height, depth, 2, 0.07), white, [0, 0, 0]);
  box(stand, charcoal, [0.36, 0.19, 0.05], [0, 0.07, 0.131]);
  const led = chargerLights[port.state];
  if (plan.night && port.active) spill(stand, [0, 0.12, 0.56], led);
  box(stand, led, [0.21, 0.04, 0.06], [0, 0.08, 0.146]);
  const [socketX, , socketZ] = socket;
  const points: Point[] = plugged
    ? [
        outlet,
        [edge, 0.51, 2.55],
        [socketX + sign * 0.44, 0.29, socketZ - 0.48],
        [socketX + sign * 0.28, 0.91, socketZ],
        socket,
      ]
    : [outlet, [edge - 0.16, 0.64, 2.36], [edge + 0.16, 0.64, 2.36], [edge + 0.12, 1.34, 2.29]];
  if (plugged) {
    const handle = group(scene, socket);
    box(handle, charcoal, [0.26, 0.14, 0.13], [sign * 0.074, 0, 0]);
    box(handle, led, [0.045, 0.15, 0.14], [sign * 0.128, 0, 0]);
  }
  mesh(
    scene,
    new TubeGeometry(new CatmullRomCurve3(points.map((p) => new Vector3(...p))), 26, 0.036, 7),
    charcoal,
    [0, 0, 0],
  );
}

export function parking(scene: Group, plan: Layout, glass: Material) {
  plan.cars.forEach((_, i) => {
    car(scene, plan.stalls[i], i, plan, glass);
    charger(scene, i, plan);
  });
}

export function utilities(scene: Group, plan: Layout, motions: Motion[]) {
  if (plan.inverter || plan.battery) serviceBay(scene, plan);
  if (plan.pump) heatPump(scene, plan, motions);
}

// The rack has its own footings in the side garden without a garage.
function serviceBay(scene: Group, plan: Layout) {
  const wall = group(scene, [plan.serviceX, 0, plan.serviceZ]);
  wall.rotation.y = Math.PI / 2;
  const center = plan.battery && plan.inverter ? 0.48 : 0;
  const inverterX = plan.battery ? -0.64 : 0;
  const span = plan.battery && plan.inverter ? 2.36 : 1.45;
  if (!plan.design.garage) {
    const slats = detail(surface(0xa67247), "wood");
    for (const sign of [-1, 1])
      box(wall, charcoal, [0.09, 2.4, 0.13], [sign * (span / 2 - 0.07), 1.2, -0.12]);
    for (let i = 0; i < 15; i++)
      box(wall, slats, [span, 0.127, 0.072], [0, 0.3 + i * 0.146, -0.04]);
    box(wall, chrome, [span + 0.14, 0.06, 0.75], [0, 2.38, 0.14]);
  }
  box(wall, chrome, [span, 0.16, 0.71], [0, 0.1, 0.25]);
  if (plan.battery) {
    const pack = group(wall, [center, 0, 0]);
    mesh(pack, new RoundedBoxGeometry(1.02, 1.57, 0.38, 2, 0.055), white, [0, 1.02, 0.21]);
    for (const y of [0.6, 0.98, 1.36]) box(pack, chrome, [0.98, 0.016, 0.02], [0, y, 0.395]);
    box(pack, charcoal, [0.71, 0.12, 0.02], [0, 1.55, 0.405]);
    const { color, glow } = batteryIndicators[plan.batteryState];
    const light = plan.batteryState === "unknown" ? unlit : indicator(color);
    box(pack, light, [0.085, 0.085, 0.04], [0.41, 1.55, 0.41]);
    if (plan.night && glow) spill(pack, [0.19, 1.56, 0.79], light);
    if (plan.soc != null) {
      const width = 0.68 * Math.min(1, Math.max(0, plan.soc / 100));
      if (width) box(pack, light, [width, 0.074, 0.035], [-0.34 + width / 2, 1.55, 0.418]);
    }
    for (const x of [-0.4, 0.4]) box(pack, charcoal, [0.12, 0.1, 0.29], [x, 0.21, 0.23]);
  }
  if (plan.inverter) {
    const inverter = group(wall, [inverterX, 0, 0]);
    box(inverter, chrome, [0.72, 0.87, 0.31], [0, 1.68, 0.17]);
    box(inverter, white, [0.71, 0.68, 0.1], [0, 1.76, 0.34]);
    box(inverter, plan.producing ? teal : charcoal, [0.33, 0.08, 0.03], [0, 1.64, 0.401]);
    if (plan.producing && plan.night) spill(inverter, [0, 1.64, 0.81]);
    for (const x of [-0.16, 0.16]) {
      box(inverter, charcoal, [0.04, 1.14, 0.04], [x, 0.71, 0.15]);
      for (const y of [0.39, 0.99]) box(inverter, chrome, [0.08, 0.06, 0.2], [x, y, 0.1]);
    }
  }
}

function heatPump(scene: Group, plan: Layout, motions: Motion[]) {
  const pad = group(scene, [plan.pumpX, 0, plan.pumpZ]);
  pad.rotation.y = 1.19;
  box(pad, chrome, [1.78, 0.16, 1.09], [0, 0.1, 0]);
  for (const x of [-0.52, 0.52]) box(pad, charcoal, [0.17, 0.16, 0.79], [x, 0.24, 0]);
  const unit = group(pad, [0, 0.92, 0]);
  mesh(unit, new RoundedBoxGeometry(1.48, 1.2, 0.69, 2, 0.052), white, [0, 0, 0]);
  for (let i = 0; i < 11; i++)
    box(unit, chrome, [0.16, 0.017, 0.024], [0.58, 0.22 - i * 0.052, 0.345]);
  for (let i = 0; i < 7; i++) box(unit, charcoal, [0.02, 0.81, 0.032], [-0.74, 0, 0.24 - i * 0.08]);
  const grille = group(unit, [-0.11, 0, 0.365]);
  mesh(grille, new CylinderGeometry(0.508, 0.508, 0.08, 32), charcoal, [0, 0, 0]).rotation.x =
    Math.PI / 2;
  mesh(
    grille,
    new CylinderGeometry(0.123, 0.123, 0.064, 18),
    plan.fan ? teal : chrome,
    [0, 0, 0.128],
  ).rotation.x = Math.PI / 2;
  const fan = group(grille, [0, 0, 0.075]);
  for (let i = 0; i < 5; i++) {
    const blade = group(fan, [0, 0, 0]);
    blade.rotation.z = i * Math.PI * 0.4;
    box(blade, chrome, [0.17, 0.38, 0.04], [0, 0.24, 0]).rotation.z = 0.34;
  }
  for (let i = -5; i <= 5; i++)
    box(grille, charcoal, [Math.sqrt(1 - (i * 0.17) ** 2), 0.016, 0.018], [0, i * 0.085, 0.119]);
  if (plan.fan) {
    if (plan.night) spill(grille, [0, 0, 0.52]);
    fan.traverse((part) => {
      part.userData.moving = true;
    });
    motions.push((t) => {
      fan.rotation.z = t * 4.9;
    });
  }
}
