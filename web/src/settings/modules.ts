/** Highest power of one solar module the calculation accepts [Wp]. */
const largestModule = 2000;

/** Peak power [kWp] of a number of equal solar modules, null for unusable numbers. */
export function modulesPower(count: number | null, watts: number | null): number | null {
  if (count === null || watts === null || !Number.isInteger(count) || count < 1) return null;
  if (!(watts > 0 && watts <= largestModule)) return null;
  return Math.round(count * watts) / 1000;
}
