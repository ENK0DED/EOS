import { it, expect } from "vitest";
import { pages, ranges } from "./exchange";
it("validates the last value before returning pages", () => {
  const first = ["2026-01-01T01:00:00+01:00", 0];
  for (const bad of [
    ["2026-01-01T00:00:00Z", 2],
    ["2026-02-29T00:00:00Z", 1],
    ["2026-02-01T00:00:00", 2],
    ["2026-02-01T00:00:00Z", null],
  ])
    expect(() => pages([first, bad])).toThrow("Row 2");
  expect(pages([first, ["2026-01-02T00:00:00Z", -2]])).toHaveLength(2);
});
it("bounds both time and row count across clock changes", () => {
  const spans = ranges("2026-10-25T00:00:00+02:00", "2026-10-26T00:00:00+01:00");
  expect(spans).toHaveLength(2);
  expect(spans[0]![1]).toBe(spans[1]![0]);
  expect(
    pages(Array.from({ length: 2001 }, (_, i) => [new Date(i * 1000).toISOString(), i])).map(
      (p) => p.length,
    ),
  ).toEqual([2000, 1]);
});
