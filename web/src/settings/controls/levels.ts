/** Directions of the compass, tilts, and shade around the horizon. */
export const directions = [
  "N",
  "NNE",
  "NE",
  "ENE",
  "E",
  "ESE",
  "SE",
  "SSE",
  "S",
  "SSW",
  "SW",
  "WSW",
  "W",
  "WNW",
  "NW",
  "NNW",
] as const;
export type Direction = (typeof directions)[number];

/** The nearest of 16 directions for degrees clockwise from north. */
export const directionOf = (degrees: number): Direction =>
  directions[Math.round((((degrees % 360) + 360) % 360) / 22.5) % 16]!;
export const degreesOf = (direction: string): number =>
  directions.indexOf(direction as Direction) * 22.5;

/** What a tilt looks like. */
export const tiltKind = (degrees: number) =>
  degrees < 5
    ? "flat"
    : degrees < 20
      ? "slight"
      : degrees <= 50
        ? "roof"
        : degrees < 80
          ? "steep"
          : "wall";

/**
 * Shade for another number of directions, read off the line between the known ones. The first is
 * north, the others follow clockwise at equal distances, as in the forecast.
 */
export function resample(heights: readonly number[], count: number): number[] {
  if (heights.length === 0) return Array.from({ length: count }, () => 0);
  return Array.from({ length: count }, (_, index) => {
    const at = (index / count) * heights.length;
    const before = heights[Math.floor(at)]!;
    const after = heights[(Math.floor(at) + 1) % heights.length]!;
    return Math.round((before + (after - before) * (at % 1)) * 10) / 10;
  });
}
