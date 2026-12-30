import { describe, it, expect } from "vitest";
import { chart, niceScale, origin, value } from "./chart";
import type { Slot } from "@/domain";

const slot = (i: number, price: number | null): Slot => ({
  start: i * 900000,
  end: (i + 1) * 900000,
  price,
  tariff: null,
  load: null,
  solar: null,
  grid: -1.3,
  heat: null,
  battery: null,
  vehicle: null,
  soc: null,
  cost: null,
  revenue: null,
  sources: { grid: "measured" },
});

describe("forecast scales", () => {
  it("draws interval prices as steps and breaks lines at gaps", () => {
    const p = chart([slot(0, -0.1), slot(1, 0.2), slot(2, null), slot(3, 0)], "prices");
    expect(p.series[0]?.segments).toHaveLength(2);
    expect(p.series[0]?.segments[0]?.line).toMatch(/H25V.*H50$/);
    expect(p.y(-0.1)).toBeGreaterThan(p.y(0));
    expect(p.x(2700000)).toEqual(75);
  });
  it("keeps the zero line visible with all negative, zero or absent values", () => {
    for (const price of [-0.12, 0, null]) {
      const p = chart([slot(0, price)], "prices");
      expect(p.y(0)).toBeGreaterThanOrEqual(0);
      expect(p.y(0)).toBeLessThanOrEqual(100);
      expect(p.empty).toBe(price === null);
    }
  });
  it.each([
    [0, 100, 20],
    [0, 41.5, 10],
    [0, 7.3, 2],
    [-0.1, 0.2, 0.1],
    [0, 0, 0.2],
  ])("holds %d to %d in a few round steps", (bottom, top, step) => {
    const scale = niceScale(bottom, top);
    expect(scale.step).toBeCloseTo(step);
    expect(scale.low).toBeLessThanOrEqual(bottom);
    expect(scale.high).toBeGreaterThanOrEqual(top);
    expect(scale.high - scale.low).toBeLessThanOrEqual(Math.max(5 * step, 2 * (top - bottom)));
  });
  it("splits import from export without losing the source", () => {
    const s = slot(0, null);
    expect(value(s, "import")).toBe(0);
    expect(value(s, "export")).toBe(1.3);
    expect(origin(s, "export")).toBe("measured");
  });
});

it.each(["2026-03-29T00:30:00Z", "2026-10-25T00:30:00Z"])(
  "selects by elapsed time through the Berlin clock change on %s",
  (start) => {
    const offset = Date.parse(start);
    const slots = Array.from({ length: 6 }, (_, i) => ({
      ...slot(i, null),
      start: offset + i * 900000,
      end: offset + (i + 1) * 900000,
      solar: i === 3 ? null : 2,
      sources: { solar: i < 2 ? ("measured" as const) : ("planned" as const) },
    }));
    const plot = chart(slots, "power");
    expect(plot.series[0]?.segments.map((segment) => segment.source)).toEqual([
      "measured",
      "planned",
      "planned",
    ]);
    expect(plot.indexAt(offset + 3600000)).toBe(4);
    expect(plot.indexAt(slots[1]!.end)).toBe(2);
    expect(plot.indexAt(plot.end)).toBe(5);
    expect(plot.x(slots[3]!.start)).toBe(50);
    expect(origin(slots[3]!, "solar")).toBe("noData");
  },
);
