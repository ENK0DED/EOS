import type { Problem } from "./schema";

/** Highest power of one solar module the calculation accepts [Wp]. */
const largestModule = 2000;

/** What is wrong with the number of modules, null for a usable or no number. */
export function countProblem(count: number | null): Problem | null {
  if (count === null) return null;
  if (count < 1) return { code: "min", limit: 1 };
  return Number.isInteger(count) ? null : { code: "integer" };
}

/** What is wrong with the power [Wp] of one module, null for a usable or no number. */
export function wattsProblem(watts: number | null): Problem | null {
  if (watts === null) return null;
  if (watts <= 0) return { code: "above", limit: 0 };
  return watts > largestModule ? { code: "max", limit: largestModule } : null;
}

/** Peak power [kWp] of a number of equal solar modules, null for unusable numbers. */
export function modulesPower(count: number | null, watts: number | null): number | null {
  if (count === null || watts === null || countProblem(count) || wattsProblem(watts)) return null;
  return Math.round(count * watts) / 1000;
}
