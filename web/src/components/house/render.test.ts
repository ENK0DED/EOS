import { describe, expect, it } from "vitest";
import { Box3, Group, Mesh, PointLight, TubeGeometry, Vector3 } from "three/webgpu";
import { batteryStates, parkedCar } from "@/domain/appearance";
import { car } from "./cars";
import { parking, utilities } from "./drive";
import { batteryIndicators } from "./indicators";
import { layout } from "./layout";
import { parkingHeight, profile, vehicles } from "./profiles";
import { conditions } from "@/domain/weather";
import { fadeWeight, priorUV, surfaceChange } from "./surfaces";
import { FrameBudget } from "./budget";
import { drawingPosition, useOrbit } from "./orbit";
import { detail, surface, glazing } from "./materials";

describe("driveway and utility geometry", () => {
  it.each([
    ["hatchback", 4.264, 2.07, 1.564],
    ["sedan", 4.855, 2.144, 1.495],
    ["estate", 5.06, 2.156, 1.515],
    ["suv", 4.79, 2.129, 1.624],
  ] as const)(
    "fits the %s silhouette including trim and unfolded mirrors",
    (body, length, width, height) => {
      const group = new Group();
      const plan = layout({
        solar: false,
        vehicle: true,
        cars: [{ ...parkedCar("car", 0), body, state: "parked" }],
      });
      car(group, 0, 0, plan, glazing());
      const size = new Box3().setFromObject(group, true).getSize(new Vector3());
      expect(size.z).toBeCloseTo(length, 2);
      expect(size.x).toBeCloseTo(width, 2);
      expect(size.y).toBeCloseTo(height, 2);
      // Collapsed triangles at hub centres and tapered glazing produce
      // undefined illumination, which shows up in the paint reflections.
      const normal = new Vector3();
      group.traverse((part) => {
        if (!(part instanceof Mesh)) return;
        const normals = part.geometry.getAttribute("normal");
        let shortest = 1;
        for (let i = 0; i < normals.count; i++) {
          shortest = Math.min(shortest, normal.fromBufferAttribute(normals, i).lengthSq());
        }
        expect(shortest).toBeCloseTo(1, 4);
      });
    },
  );

  it("runs each live cable to the socket of its own car", () => {
    const plan = layout({
      solar: false,
      vehicle: true,
      cars: [
        { ...parkedCar("a", 0), body: "sedan", state: "charging" },
        { ...parkedCar("b", 1), body: "estate", state: "discharging" },
      ],
    });
    const group = new Group();
    parking(group, plan, glazing());
    const plugs: Vector3[] = [];
    group.traverse((part) => {
      if (part instanceof Mesh && part.geometry instanceof TubeGeometry) {
        plugs.push(part.geometry.parameters.path.getPoint(1));
      }
    });
    expect(plugs).toHaveLength(2);
    for (const [index, x] of plan.stalls.entries()) {
      // Check the physical recess independently of the cable's endpoint calculation.
      const { body } = plan.cars[index];
      const [station, height] = vehicles[body].socket;
      const surface = profile(body).sideAt(index === 0 ? -1 : 1, station, height, 0.01);
      const socket = new Vector3(x, parkingHeight, plan.carZ).add(new Vector3(...surface));
      expect(plugs.some((plug) => socket.distanceTo(plug) < 0.001)).toBe(true);
    }
  });

  it.each(batteryStates)(
    "uses the %s battery signal on its own rack after dark",
    (batteryState) => {
      const group = new Group();
      const plan = layout({
        solar: false,
        vehicle: false,
        night: true,
        battery: true,
        batteryState,
      });
      utilities(group, plan, []);
      const lights: PointLight[] = [];
      group.traverse((part) => {
        if (part instanceof PointLight) lights.push(part);
      });
      const signal = batteryIndicators[batteryState];
      expect(lights.map((light) => light.color.getHex())).toEqual(
        signal.glow ? [signal.color] : [],
      );
    },
  );
});

describe("accumulation on the plot", () => {
  it.each([2.8, 3.2])("eases the %s second transition and clamps both ends", (duration) => {
    expect(fadeWeight(-1, duration)).toBe(0);
    expect(fadeWeight(0, duration)).toBe(0);
    expect(fadeWeight(duration / 4, duration)).toBe(0.15625);
    expect(fadeWeight(duration / 2, duration)).toBe(0.5);
    expect(fadeWeight(duration, duration)).toBe(1);
    expect(fadeWeight(duration + 1, duration)).toBe(1);
  });

  it("only keeps a frame for a change in snow or surface moisture", () => {
    const dry = conditions({ condition: "0" });
    const rain = conditions({ condition: "65" });
    expect(surfaceChange(dry, conditions({ condition: "Wind" }))).toBe(false);
    expect(surfaceChange(dry, rain)).toBe(true);
    expect(surfaceChange(rain, conditions({ condition: "63" }))).toBe(false);
    expect(surfaceChange(rain, conditions({ condition: "75" }))).toBe(true);
    expect(surfaceChange({ ...dry, wet: 0.6 }, dry)).toBe(true);
  });
  it("keeps paving aligned when the weather viewport changes size and extends above the cards", () => {
    const before = { width: 500, extra: 0, above: 0 };
    const after = { width: 400, extra: 125, above: 80 };
    const uv = priorUV(before, after);
    expect((125 / 650) * uv.x + uv.z).toBeCloseTo(0);
    expect((525 / 650) * uv.x + uv.z).toBeCloseTo(1);
    expect((80 / 400) * uv.y + uv.w).toBeCloseTo(0);
    expect(uv.y + uv.w).toBeCloseTo(1);
    const reverse = priorUV(after, before);
    expect(reverse.z).toBeCloseTo(125 / 650);
    expect(reverse.w).toBeCloseTo(80 / 400);
  });
});
describe("render budget", () => {
  it("uses available frame time, keeps quiet nights slow and backs off on sustained load", () => {
    const budget = new FrameBudget();
    const active = () => budget.delay(true, false, false);
    for (let i = 0; i < 80; i++) budget.record(5);
    expect(active()).toBeCloseTo(1000 / 60);
    expect(budget.delay(false, false, true)).toBeGreaterThan(300);
    expect(budget.delay(false, true, false)).toBeGreaterThan(65);
    budget.record(90);
    expect(budget.scale).toBe(1);
    budget.record(90);
    budget.record(90);
    expect(budget.scale).toBeLessThan(1);
    expect(active()).toBeGreaterThan(90);
    for (let i = 0; i < 240; i++) budget.record(4);
    expect(active()).toBeCloseTo(1000 / 60);
    expect(budget.scale).toBe(1);
  });

  it("avoids unstable resizing and keeps the render size bounded", () => {
    const budget = new FrameBudget();
    for (let i = 0; i < 15; i++) budget.record(32);
    expect(budget.scale).toBe(1);
    for (let i = 0; i < 40; i++) budget.record(1250);
    expect(budget.scale).toBeGreaterThanOrEqual(0.55);
    expect(budget.delay(true, false, false)).toBeLessThan(1000);
  });
});

describe("house inspection", () => {
  it("limits the orbit and zoom and restores the original position", () => {
    const orbit = useOrbit(() => true);
    const start = orbit.pose.value;
    orbit.change(0.25, 4);
    orbit.zoom(9);
    expect(orbit.pose.value.bearing).not.toEqual(start.bearing);
    expect(orbit.pose.value.elevation).toBeLessThan(Math.PI / 2);
    expect(orbit.pose.value.zoom).toBe(4);
    orbit.reset();
    expect(orbit.pose.value).toEqual(start);
  });
  it("projects markers with the drawing and recentres when zoomed out", () => {
    const orbit = useOrbit(() => false);
    const center = drawingPosition(orbit.pose.value, [0, 0, 0]);
    orbit.zoom(2);
    orbit.change(0.12, 0, true);
    const moved = drawingPosition(orbit.pose.value, [0, 0, 0]);
    expect(moved[0]).toBeCloseTo(center[0] + 0.12);
    expect(moved[1]).toBeCloseTo(0.5 + (center[1] - 0.5) * 2);
    orbit.zoom(0.1);
    expect(drawingPosition(orbit.pose.value, [0, 0, 0])).toEqual(center);
  });
});
describe("material relief", () => {
  it("reuses mipmapped normals for a finish, keeping the maps distinct across materials", () => {
    const a = detail(surface(0xffffff), "bark").normalMap;
    expect(a?.generateMipmaps).toBe(true);
    expect(a).toBe(detail(surface(0x121212), "bark").normalMap);
    expect(a).not.toBe(detail(surface(0xffffff), "wood").normalMap);
  });
});
