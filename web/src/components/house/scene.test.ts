import { describe, expect, it, vi } from "vitest";
import { DirectionalLight, Sprite, Texture } from "three/webgpu";
import { daylight } from "@/domain/daylight";
import { conditions } from "@/domain/weather";
import { epoch } from "@/domain/wire";
import { layout } from "./layout";
import { model } from "./scene";

// Keep the real scene graph, replacing only the textures painted on a DOM canvas.
vi.mock("./materials", async (original) => {
  const materials = await original<typeof import("./materials")>();
  return {
    ...materials,
    paint: () => new Texture(),
    gravel: () => materials.surface(0xffffff),
    photovoltaicGlass: materials.glazing,
  };
});

const view = { solar: false, vehicle: false };

describe("live scene changes", () => {
  it("moves the sun without rebuilding the house between night lighting changes", () => {
    const location = { general: { latitude: 52, longitude: 0 } };
    const at = (time: string) => {
      const lighting = daylight(location, epoch(time)!, "UTC", "S", undefined);
      return layout({ ...view, night: lighting.night, lighting });
    };
    const home = model(at("2026-12-01T01:00:00Z"), true, false);
    try {
      const sun = home.plot.children.find((part) => part instanceof DirectionalLight);
      if (!sun) throw new Error("Missing directional light");
      const position = sun.position.clone();
      const later = at("2026-12-01T01:05:00Z");
      expect(home.update(later)).toBe(true);
      expect(sun.position.equals(position)).toBe(false);
      expect(home.tick(1).lighting).toEqual(later.lighting);
      expect(home.update(at("2026-12-01T06:00:00Z"))).toBe(false);
    } finally {
      home.dispose();
    }
  });

  it("fades the previous chimney plume across the cold threshold and releases it", () => {
    const make = (temperature: number) =>
      model(layout({ ...view, weather: conditions({ temperature }) }), true, false);
    const cold = make(9);
    const warm = make(10);
    const layer = cold.layer;
    warm.crossFade(layer, 0);
    cold.dispose(warm.plot);
    try {
      const puff = layer.group.getObjectByProperty("isSprite", true);
      if (!(puff instanceof Sprite)) throw new Error("Missing chimney plume");
      layer.tick(1.6, 1);
      const opacity = puff.material.opacity;
      expect(opacity).toBeGreaterThan(0);
      warm.tick(1.6);
      expect(puff.material.opacity).toBeCloseTo(opacity / 2);
      warm.tick(3.2);
      expect(layer.group.parent).toBeNull();
      expect(warm.changing).toBe(false);
    } finally {
      warm.dispose();
    }
  });
});
