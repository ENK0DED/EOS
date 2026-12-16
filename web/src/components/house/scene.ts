import {
  Color,
  DirectionalLight,
  Group,
  HemisphereLight,
  InstancedMesh,
  Mesh,
  MeshPhysicalMaterial,
  Sprite,
} from "three/webgpu";
import { fadeWeight } from "./surfaces";
import { batchHouse } from "./parts";
import { roofWeather } from "./details";
import { garden } from "./garden";
import { buildHouse } from "./house";
import { parking, utilities } from "./drive";
import { fadeWeather, precipitation } from "./weather";
import type { Layout, Motion } from "./layout";

type Resource = { dispose(): void };

function resources(root: Group) {
  const used = new Set<Resource>();
  root.traverse((part) => {
    if (part instanceof Mesh) {
      if (part instanceof InstancedMesh) used.add(part);
      used.add(part.geometry);
    } else if (!(part instanceof Sprite)) return;
    const finish = part.material;
    used.add(finish);
    for (const map of [finish.map, finish.normalMap, finish.roughnessMap, finish.alphaMap])
      if (map) used.add(map);
  });
  return used;
}

function release(root: Group, retained?: Group) {
  const keep = retained && resources(retained);
  for (const item of resources(root)) if (!keep?.has(item)) item.dispose();
}

function weatherLayer(plan: Layout, live: boolean) {
  const group = new Group();
  const motions: Motion[] = [];
  const water = precipitation(group, plan, motions, live);
  const roof = roofWeather(group, plan);
  roof?.(0, 1);
  function tick(t: number, weight: number) {
    for (const move of motions) move(t);
    roof?.(t, weight);
    fadeWeather(group, weight);
  }
  return { group, tick, water, weather: plan.weather };
}

function structureKey(plan: Layout) {
  return JSON.stringify([
    plan.shape,
    plan.design.garage,
    plan.roofSolar,
    plan.balconyPanels,
    plan.lamps,
    plan.season,
    plan.night,
    plan.weather,
    plan.radiator,
    plan.cars.map((car) => car.body),
    !!plan.pump,
    !!(plan.battery || plan.inverter),
  ]);
}

export function model(plan: Layout, live: boolean, inspect: boolean) {
  const { night, weather } = plan;
  const motions: Motion[] = [];
  const plot = new Group(),
    outside = new Group();
  const key = structureKey(plan);
  garden(outside, plan, motions);
  const glass = buildHouse(plot, plan, motions);
  batchHouse(outside);
  batchHouse(plot);
  const layer = weatherLayer(plan, live);
  const sun = new DirectionalLight();
  const sky = new HemisphereLight(0xe4f0ff, night ? 0x8e7a86 : 0xe9ddd2);
  const rim = new DirectionalLight(0xb9d8ff);
  let directPower = 0;

  // The moving sun changes the lights and shadow map without replacing the
  // house, its garden or the active weather. Room lamps are baked into meshes.
  function setLighting(lighting: Layout["lighting"]) {
    const day = lighting?.day ?? (night ? 0 : 1);
    const dusk = lighting ? Math.max(0, 1 - Math.abs(lighting.altitude - 4) / 14) : 0;
    directPower = night ? 0.31 : (3.05 - 1.15 * dusk) * day;
    if (night) sun.color.set(0x92b7fa);
    else sun.color.set(0xffefd7).lerp(new Color(0xff9a47), dusk);
    if (lighting) {
      const [x, y, z] = lighting.sun;
      sun.position
        .set(x, night ? 0.78 : Math.max(0.055, y), z)
        .normalize()
        .multiplyScalar(23);
    } else sun.position.set(-9, 14, 8);
    sun.shadow.needsUpdate = true;
    sky.color.set(night ? 0x9ebef8 : dusk > 0.5 ? 0xffdfc4 : 0xe4f0ff);
    sky.intensity = 0.36 + 0.44 * day;
    rim.intensity = 0.14 + 0.62 * day;
    sunlight(0, weather.clouds, weather.fog);
  }
  sun.castShadow = true;
  const mapSize = inspect ? 2048 : 1024;
  sun.shadow.mapSize.set(mapSize, mapSize);
  Object.assign(sun.shadow.camera, { left: -15, right: 15, bottom: -15, top: 15, far: 48 });
  sun.shadow.normalBias = 0.035;
  sun.shadow.radius = 2.4 + weather.clouds * 5;
  sun.shadow.autoUpdate = !live;
  rim.position.set(6, 4, -5);
  outside.add(sky, rim);
  plot.add(sun, outside, layer.group);
  function sunlight(t: number, clouds: number, fog: number) {
    const direct = (1 - 0.9 * clouds) * (1 - fog);
    const power = direct * directPower;
    sun.intensity = power * (1 + (0.012 + 0.078 * clouds) * Math.sin(t * 0.23));
  }
  setLighting(plan.lighting);

  const movingDevices: Motion[] = [];
  function replaceGroup(old: Group | undefined, build: (group: Group) => void) {
    const group = new Group();
    build(group);
    batchHouse(group);
    plot.add(group);
    if (old) {
      old.removeFromParent();
      release(old, plot);
    }
    sun.shadow.needsUpdate = true;
    return group;
  }
  let vehicles: Group | undefined;
  let equipment: Group | undefined;
  let vehicleKey = "",
    utilityKey = "";
  // Paint and tinted glazing need more reflected sky than the diffuse walls.
  // Reuse the garden probe even when just the parked vehicles are rebuilt.
  function reflectDriveway() {
    const environment = glass.envMap;
    if (!environment) return;
    vehicles?.traverse((part) => {
      if (!(part instanceof Mesh) || !(part.material instanceof MeshPhysicalMaterial)) return;
      const material = part.material;
      material.envMap = environment;
      material.envMapIntensity = material.transmission ? 0.31 : night ? 0.23 : 0.17;
    });
  }
  function replaceDevices(next: Layout) {
    const cars = JSON.stringify(next.cars);
    const gear = JSON.stringify([
      next.battery,
      next.soc,
      next.inverter,
      next.producing,
      next.batteryState,
      next.pump,
      next.fan,
    ]);
    if (vehicleKey !== cars) {
      vehicleKey = cars;
      vehicles = replaceGroup(vehicles, (group) => parking(group, next, glass));
      reflectDriveway();
    }
    if (utilityKey !== gear) {
      utilityKey = gear;
      movingDevices.length = 0;
      equipment = replaceGroup(equipment, (group) => utilities(group, next, movingDevices));
    }
  }
  replaceDevices(plan);

  let transition: { previous: ReturnType<typeof weatherLayer>; start: number } | undefined;
  function crossFade(previous: ReturnType<typeof weatherLayer>, start: number) {
    transition = { previous, start };
    plot.add(previous.group);
  }
  function tick(t: number) {
    for (const move of movingDevices) move(t);
    let current = plan;
    const weight = transition ? fadeWeight(t - transition.start, 3.2) : 1;
    layer.tick(t, weight);
    if (transition) {
      const { previous } = transition;
      previous.tick(t, 1 - weight);
      const mix = (from: number, to: number) => from + (to - from) * weight;
      current = {
        ...plan,
        weather: {
          ...weather,
          clouds: mix(previous.weather.clouds, weather.clouds),
          fog: mix(previous.weather.fog, weather.fog),
          wind: mix(previous.weather.wind, weather.wind),
          direction:
            previous.weather.direction +
            weight * (((weather.direction - previous.weather.direction + 900) % 360) - 180),
        },
      };
      if (weight === 1) {
        previous.group.removeFromParent();
        release(previous.group, plot);
        transition = undefined;
      }
    }
    for (const move of motions) move(t, current.weather);
    sunlight(t, current.weather.clouds, current.weather.fog);
    return current;
  }
  function dispose(keep?: Group) {
    sun.shadow.dispose();
    release(plot, keep);
  }
  return {
    plot,
    outside,
    glass,
    reflectDriveway,
    get plan() {
      return plan;
    },
    layer,
    tick,
    crossFade,
    dispose,
    get changing() {
      return !!transition;
    },
    update(next: Layout) {
      if (structureKey(next) !== key) return false;
      if (JSON.stringify(next.lighting) !== JSON.stringify(plan.lighting))
        setLighting(next.lighting);
      replaceDevices(next);
      plan = next;
      return true;
    },
  };
}
