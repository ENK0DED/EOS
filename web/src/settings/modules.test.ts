import { expect, it } from "vitest";
import { countProblem, modulesPower, wattsProblem } from "./modules";

it("computes the power of the modules and refuses numbers out of range", () => {
  expect(modulesPower(12, 440.5)).toBe(5.286);
  expect(modulesPower(1, 2000)).toBe(2);
  // Halves of a watt as Python rounds them.
  expect([3, 7].map((count) => modulesPower(count, 440.5))).toEqual([1.321, 3.083]);
  expect([1, 5].map((count) => modulesPower(count, 62.5))).toEqual([0.062, 0.312]);
  expect(modulesPower(1, 187.5)).toBe(0.188);
  expect(modulesPower(null, 440)).toBeNull();
  expect(modulesPower(2.5, 440)).toBeNull();
  expect(modulesPower(2, 2001)).toBeNull();
  expect([0, 2.5, 3].map((count) => countProblem(count)?.code)).toEqual([
    "min",
    "integer",
    undefined,
  ]);
  expect([0, 2001, 0.5].map((watts) => wattsProblem(watts)?.code)).toEqual([
    "above",
    "max",
    undefined,
  ]);
});
