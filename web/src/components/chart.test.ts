import { describe, it, expect } from "vitest";
import { chart, origin, value } from "./chart";
import { formats } from "@/format";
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
  it("splits import from export without losing the source", () => {
    const s = slot(0, null);
    expect(value(s, "import")).toBe(0);
    expect(value(s, "export")).toBe(1.3);
    expect(origin(s, "export")).toBe("measured");
  });
});
describe("localization", () => {
  it("chooses currency by installation and formatting by language", () => {
    expect(formats("de", "America/New_York").money(12.3)).toMatch(/12,30.*\$/);
    expect(formats("en", "Europe/Berlin").money(12.3)).toContain("€12.30");
    expect(formats("en", "UTC").money(12.3)).toBe("12.30");
  });
  it("distinguishes the repeated local hour at the end of summer time", () => {
    const f = formats("de", "Europe/Berlin");
    const ms = Date.parse("2026-10-25T00:15:00Z");
    expect(f.time(ms)).toBe(f.time(ms + 3600000));
    expect(f.stamp(ms)).not.toBe(f.stamp(ms + 3600000));
  });
});
