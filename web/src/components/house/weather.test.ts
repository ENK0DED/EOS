import { describe, expect, it } from "vitest";
import { Box3, Group, InstancedMesh, PointLight, RingGeometry, Vector3 } from "three/webgpu";
import { appearance, parkedCar, shapes } from "@/domain/appearance";
import { conditions, type Weather } from "@/domain/weather";
import { layout, type Motion } from "./layout";
import { strike } from "./lightning";
import { surface } from "./materials";
import { pools } from "./pools";
import { downwind, exposed, fadeWeather, precipitation } from "./weather";
import { gust, gustDistance } from "./wind";

function layer(weather: Weather, live = true) {
  const group = new Group();
  const motions: Motion[] = [];
  const plan = layout({ solar: false, vehicle: true, weather });
  const water = precipitation(group, plan, motions, live);
  return { group, motions, water };
}

describe("weather in the miniature", () => {
  it("uses the same gust speed for bending plants and carrying precipitation downwind", () => {
    const wind = downwind(conditions({ wind: 32.5, direction: 270 }));
    expect(wind.x).toBeCloseTo(0.5);
    expect(wind.z).toBeCloseTo(0);
    expect(gustDistance(0)).toBe(0);
    for (const t of [0.5, 1, 3.78, 13, 65.2]) {
      const speed = (gustDistance(t + 0.001) - gustDistance(t - 0.001)) / 0.002;
      expect(speed).toBeCloseTo(gust(t), 5);
      expect(speed).toBeGreaterThan(0);
    }
  });

  it("skips empty ripple meshes while keeping impacts on frozen paving", () => {
    for (const condition of ["freezing rain", "sleet", "hail"]) {
      const { group, motions } = layer(conditions({ condition, frost: "High" }));
      for (const move of motions) move(0.3);
      let batches = 0;
      group.traverse((part) => {
        if (!(part instanceof InstancedMesh)) return;
        expect(part.instanceMatrix.count).toBeGreaterThan(0);
        expect(part.geometry).not.toBeInstanceOf(RingGeometry);
        batches++;
      });
      expect(batches).toBeGreaterThanOrEqual(2);
    }
  });

  it("keeps shrinking reflective water after rain, without ongoing splash animation", () => {
    const clear = conditions({ condition: "0" });
    const full = layer({ ...clear, wet: 1 });
    const drying = layer({ ...clear, wet: 0.29 });
    const span = (group: Group) => new Box3().setFromObject(group).getSize(new Vector3()).x;
    expect(drying.water?.ior).toBeCloseTo(1.33);
    expect(drying.motions).toHaveLength(0);
    expect(span(drying.group)).toBeLessThan(span(full.group));
    expect(layer(clear).water).toBeUndefined();
    expect(layer({ ...clear, wet: 0.8, snow: 0.4 }).water).toBeUndefined();
    expect(layer(conditions({ condition: "freezing rain" })).water).toBeUndefined();
  });

  it("restores metal before absorbent wood and preserves dry material roughness", () => {
    const wet = { ...conditions(), wet: 0.5 };
    const wood = exposed(surface(0xffffff), wet, "wood");
    const metal = exposed(surface(0xffffff), wet, "metal");
    expect(wood.color.r).toBeLessThan(metal.color.r);
    const dry = surface(0xffffff);
    dry.roughness = 0.48;
    expect(exposed(dry, conditions()).roughness).toBe(0.48);
  });

  it("keeps every shoreline on paving with the wide drive and narrow or offset walks", () => {
    const cars = [0, 1].map((index) => ({
      ...parkedCar(String(index), index),
      state: "parked" as const,
    }));
    for (const shape of shapes) {
      const plan = layout({
        solar: false,
        vehicle: true,
        cars,
        design: { ...appearance(), shape },
        weather: { ...conditions({ condition: "65" }), wet: 1 },
      });
      const water = pools(plan);
      expect(water.length).toBeGreaterThan(plan.entries.length);
      for (const { bank } of water) {
        expect(
          bank.every(
            ([x, z]) =>
              z < plan.halfZ - 0.05 &&
              ((x >= plan.left && x <= plan.right && z > 1.5) ||
                (z > 3.55 &&
                  plan.entries.some((center) => Math.abs(x - center) < plan.walkWidth / 2))),
          ),
        ).toBe(true);
      }
    }
  });

  it("spaces individual storm pulses several seconds apart and moves their origin", () => {
    const weather = conditions({ condition: "99" });
    const mild = conditions({ condition: "95" });
    let lit = false;
    const strikes = [];
    for (let step = 0; step < 300; step++) {
      const event = strike(weather, step / 10, true);
      if (!lit && event.energy > 0) {
        strikes.push({ step, x: event.start.x });
        expect(strike(mild, step / 10, true).energy).toBeGreaterThan(0);
      }
      lit = event.energy > 0;
    }
    expect(strikes.length).toBeGreaterThan(2);
    for (let i = 1; i < strikes.length; i++) {
      expect(strikes[i].step - strikes[i - 1].step).toBeGreaterThan(50);
      expect(strikes[i].x).not.toBe(strikes[i - 1].x);
    }
  });

  it("fades the actual point light with its layer and keeps a still storm representative", () => {
    const weather = conditions({ condition: "95" });
    const { group, motions } = layer(weather);
    const light = group.getObjectByProperty("isPointLight", true);
    if (!(light instanceof PointLight)) throw new Error("Missing lightning");
    expect(light.intensity).toBe(0);
    for (const move of motions) move(2.6);
    const peak = light.intensity;
    expect(peak).toBeGreaterThan(0);
    fadeWeather(group, 0.5);
    expect(light.intensity).toBeCloseTo(peak / 2);
    for (const move of motions) move(4);
    expect(light.intensity).toBe(0);
    const still = layer(weather, false).group.getObjectByProperty("isPointLight", true);
    expect(still).toMatchObject({ intensity: peak });
  });
});
