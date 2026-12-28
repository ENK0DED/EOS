import { expect, it } from "vitest";
import { countProblem, modulesPower, wattsProblem } from "./modules";

it("computes the power of the modules and refuses numbers out of range", () => {
  expect(modulesPower(12, 440.5)).toBe(5.286);
  expect(modulesPower(1, 2000)).toBe(2);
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
