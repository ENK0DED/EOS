import { describe, expect, it } from "vitest";
import { Group, InstancedMesh, Matrix4, Vector3 } from "three/webgpu";
import { appearance, parkedCar, shapes } from "@/domain/appearance";
import { conditions } from "@/domain/weather";
import { foliage } from "./foliage";
import { layout, type Motion } from "./layout";
import { gardenActive, leafFall, wildlife } from "./life";
import { flowerBeds, planting } from "./planting";

const cabin = layout({
  design: { ...appearance(), shape: "cabin" },
  solar: true,
  vehicle: true,
  cars: [0, 1].map((i) => ({ ...parkedCar(String(i), i), state: "parked" as const })),
  season: "summer",
});

describe("seasonal gardens", () => {
  it("keeps all seven species in place as the woodland blossoms and loses leaves", () => {
    const spring = planting({ ...cabin, season: "spring" });
    const autumn = planting({ ...cabin, season: "autumn" });
    expect(new Set(spring.map((tree) => tree.species))).toEqual(
      new Set(["birch", "maple", "oak", "cherry", "spruce", "fir", "pine"]),
    );
    for (const [i, tree] of spring.entries()) {
      expect(tree.blossom).toBe(tree.species === "cherry");
      expect(autumn[i]).toMatchObject({
        species: tree.species,
        x: tree.x,
        z: tree.z,
        blossom: false,
      });
      expect(autumn[i].hue === tree.hue).toBe(tree.evergreen);
    }
  });

  it.each(shapes)("leaves every entrance and both parking bays clear at the %s", (shape) => {
    const plan = layout({ ...cabin, design: { ...cabin.design, shape } });
    for (const { x, z } of flowerBeds(plan)) {
      expect(Math.abs(x) + 0.3).toBeLessThan(plan.halfX);
      expect(Math.abs(z) + 0.3).toBeLessThan(plan.halfZ);
      expect(Math.abs(x - plan.driveX)).toBeGreaterThan(plan.width / 2 + 0.3);
      for (const door of plan.entries)
        expect(Math.abs(x - door)).toBeGreaterThan(plan.walkWidth / 2 + 0.3);
    }
  });

  it("anchors the roots through a wind reversal without rewriting the leaves", () => {
    const plot = new Group();
    const motions: Motion[] = [];
    const { flowers } = foliage(plot, cabin, planting(cabin), motions);
    flowers(0, 0, 0xffffff);
    for (const direction of [270, 90]) {
      const wind = conditions({ direction, wind: 65 });
      for (const move of motions) move(1.2, wind);
      for (const layer of plot.children) {
        if (!(layer instanceof InstancedMesh) || !layer.count) continue;
        const tip = new Vector3(0, 1, 0).applyMatrix4(layer.matrix);
        expect(tip.x * (direction === 270 ? 1 : -1)).toBeGreaterThan(0);
        expect(new Vector3().applyMatrix4(layer.matrix).length()).toBe(0);
        expect(layer.instanceMatrix.version).toBe(0);
        expect(layer.count).toBeLessThanOrEqual(layer.instanceMatrix.count);
      }
    }
  });

  it("settles leaves on the lawn, drive and roof in autumn and buries them under snow", () => {
    const plan = { ...cabin, season: "autumn" as const };
    const bare = new Group();
    const covered = new Group();
    leafFall(bare, plan, planting(plan), []);
    leafFall(covered, { ...plan, weather: conditions({ condition: "snow" }) }, planting(plan), []);
    const positions: Vector3[] = [];
    const matrix = new Matrix4();
    for (const layer of bare.children) {
      if (!(layer instanceof InstancedMesh) || !layer.receiveShadow) continue;
      for (let i = 0; i < layer.count; i++) {
        layer.getMatrixAt(i, matrix);
        positions.push(new Vector3().setFromMatrixPosition(matrix));
      }
    }
    expect(positions.some(({ x, y }) => x < -7 && y < 0.06)).toBe(true);
    expect(positions.some(({ x, z }) => x > plan.left && x < plan.right && z > 8)).toBe(true);
    expect(positions.some(({ y }) => y > 3)).toBe(true);
    expect(covered.children).toHaveLength(0);
  });

  it("only wakes a quiet scene while birds or summer butterflies are passing", () => {
    const plot = new Group();
    const motions: Motion[] = [];
    wildlife(plot, cabin, motions);
    for (const time of [2, 10, 19]) {
      for (const move of motions) move(time);
      expect(plot.children.some((part) => part.visible)).toBe(gardenActive(time, cabin));
    }
    const spring = { ...cabin, season: "spring" as const };
    expect(gardenActive(2, cabin)).toBe(true);
    expect(gardenActive(2, spring)).toBe(false);
    expect(gardenActive(10, spring)).toBe(true);
    expect(gardenActive(19, cabin)).toBe(false);
    expect(gardenActive(10, { ...cabin, night: true })).toBe(false);
    expect(gardenActive(10, { ...cabin, weather: conditions({ condition: "rain" }) })).toBe(false);
    expect(gardenActive(2, { ...cabin, weather: conditions({ wind: 65 }) })).toBe(false);
  });
});
