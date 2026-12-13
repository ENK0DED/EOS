/**
 * Group the entries of a device into runs of the same mode, for plan lists.
 */
import type { Entry } from "./types";

/** Consecutive entries of one mode and factor. */
export interface Segment {
  readonly start: number;
  readonly end: number;
  readonly mode: string;
  readonly code: string;
  readonly factor: number | null;
  /** State of charge at the start and at the end [%], where known. */
  readonly socStart: number | null;
  readonly socEnd: number | null;
  /** Energy of the run [kWh], null when any entry lacks it. */
  readonly energy: number | null;
  /** Highest power of the run [kW] by magnitude, keeping its sign. */
  readonly peak: number | null;
}

/**
 * Merge adjacent entries with the same mode and factor.
 *
 * @param entries - Entries of one device, sorted by start.
 * @param byFactor - Whether a change of the factor starts a new run.
 */
export function segments(entries: readonly Entry[], byFactor = false): readonly Segment[] {
  const result: Segment[] = [];
  for (const entry of entries) {
    const last = result.at(-1);
    const same =
      last !== undefined &&
      last.end === entry.start &&
      last.mode === entry.mode &&
      (!byFactor || last.factor === entry.factor);
    if (same) {
      const peak =
        entry.power === null
          ? last.peak
          : last.peak === null || Math.abs(entry.power) > Math.abs(last.peak)
            ? entry.power
            : last.peak;
      result[result.length - 1] = {
        ...last,
        end: entry.end,
        socEnd: entry.soc ?? last.socEnd,
        energy: last.energy === null || entry.energy === null ? null : last.energy + entry.energy,
        peak,
      };
    } else {
      result.push({
        start: entry.start,
        end: entry.end,
        mode: entry.mode,
        code: entry.code,
        factor: entry.factor,
        socStart: entry.soc,
        socEnd: entry.soc,
        energy: entry.energy,
        peak: entry.power,
      });
    }
  }
  return result;
}
