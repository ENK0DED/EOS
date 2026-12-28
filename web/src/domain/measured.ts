/**
 * Measured values over a time window.
 *
 * Meter readings (`measurement.*_emr_keys`) are cumulative counters in kWh: the mean power of a
 * window is the energy between the readings, spread linearly over the time between them, divided
 * by the time covered. Power samples [W] are averaged. A state of charge is read as a factor
 * 0…1. Resource statuses (`GET /v1/resource/status`) give the power of a resource now.
 */
import { Number as Num } from "effect";
import { at, epoch, finite, list, record, text, type Point } from "./wire";

/** Configured freshness for a single observation, in seconds. */
export function measurementAgeSeconds(config: unknown) {
  return finite(at(config, "optimization", "measurement_max_age_seconds")) ?? 900;
}

/** Largest permitted interval between cumulative meter readings, in milliseconds. */
export function counterGapMs(config: unknown) {
  return (finite(at(config, "measurement", "emr_max_gap_seconds")) ?? 10800) * 1000;
}

/** Charge measurements are fractions, including both empty and full. */
export function validCharge(value: number | null): value is number {
  return value !== null && value >= 0 && value <= 1;
}

/** The planner accepts a sample exactly at observation time or the age limit. */
export function freshCharge(at: number, now: number, seconds: number) {
  return seconds > 0 && at <= now && now - at <= seconds * 1000;
}

/** Latest observation through now, without borrowing from the next slot. */
export function liveCharge(points: readonly Point[], now: number, seconds: number) {
  const index = firstFrom(points, now);
  const point = points[index]?.at === now ? points[index] : points[index - 1];
  return point && validCharge(point.value) && freshCharge(point.at, now, seconds) ? point : null;
}

/** Weighted mean of states of charge [factor], weights the capacities when all are known. */
export function combinedSoc(
  socs: ReadonlyArray<number | null>,
  capacities: ReadonlyArray<number | null>,
): number | null {
  if (!socs.length || socs.some((soc) => soc === null)) return null;
  const values = socs as readonly number[];
  if (capacities.every((capacity): capacity is number => capacity !== null && capacity > 0)) {
    const total = Num.sumAll(capacities as readonly number[]);
    return Num.sumAll(values.map((soc, index) => soc * capacities[index]!)) / total;
  }
  return Num.sumAll(values) / values.length;
}

/** Share of a window that readings must cover to count as measured. */
const COVERAGE = 0.5;

/** Index of the first point at or after `time` in points sorted by time. */
function firstFrom(points: readonly Point[], time: number): number {
  let low = 0;
  let high = points.length;
  while (low < high) {
    const middle = (low + high) >>> 1;
    if (points[middle]!.at < time) low = middle + 1;
    else high = middle;
  }
  return low;
}

/**
 * Mean power of cumulative kWh counters in a window [kW].
 *
 * @param points - Readings of one counter, sorted by time.
 * @param start - Start of the window [epoch ms].
 * @param end - End of the window [epoch ms].
 * @param maxGap - Longest time between two readings that still counts [ms].
 * @returns The mean power, or null when the readings cover less than half of the window.
 */
export function counterPower(
  points: readonly Point[],
  start: number,
  end: number,
  maxGap: number,
): number | null {
  let energy = 0;
  let covered = 0;
  for (let index = Math.max(1, firstFrom(points, start)); index < points.length; index++) {
    const before = points[index - 1]!;
    const after = points[index]!;
    if (after.at <= start) continue;
    if (before.at >= end) break;
    const span = after.at - before.at;
    const delta = after.value - before.value;
    // A counter that runs backwards was reset or replaced: that step says nothing.
    if (span <= 0 || span > maxGap || delta < 0) continue;
    const overlap = Math.min(end, after.at) - Math.max(start, before.at);
    if (overlap <= 0) continue;
    energy += (delta * overlap) / span;
    covered += overlap;
  }
  if (covered < COVERAGE * (end - start) || covered <= 0) return null;
  return energy / (covered / 3_600_000);
}

/** Mean of the samples in a window, or null without samples. */
export function sampleMean(points: readonly Point[], start: number, end: number): number | null {
  let total = 0;
  let count = 0;
  for (let index = firstFrom(points, start); index < points.length; index++) {
    const point = points[index]!;
    if (point.at >= end) break;
    total += point.value;
    count++;
  }
  return count ? total / count : null;
}

/** The first sample in a window, else the last before it within `maxAge`. */
export function sampleAt(
  points: readonly Point[],
  start: number,
  end: number,
  maxAge: number,
): number | null {
  const index = firstFrom(points, start);
  const inside = points[index];
  if (inside && inside.at < end) return inside.value;
  const before = points[index - 1];
  return before && start - before.at <= maxAge ? before.value : null;
}

/** Count zero readings as observed. Missing contributors make a subtotal. */
export function sumReadings(values: ReadonlyArray<number | null>) {
  const present = values.filter((value): value is number => value !== null);
  return present.length
    ? { value: Num.sumAll(present), partial: present.length !== values.length }
    : null;
}

const ELECTRIC = /^ELECTRIC\.POWER\./;

/**
 * Read a resource status.
 *
 * A `PowerMeasurement` gives the electric power: the sum of the phases L1, L2, L3, or the
 * symmetric three-phase value as the total. S2 counts consumption positive, as the domain does.
 * Actuator statuses give the active mode.
 */
export function readStatus(status: unknown): {
  power: number | null;
  mode: string | null;
  factor: number | null;
  at: number | null;
} {
  const object = record(status);
  if (!object) return { power: null, mode: null, factor: null, at: null };
  const type = text(object["type"]);
  if (type === "PowerMeasurement") {
    const watts = list(object["values"]).flatMap((value) => {
      const item = record(value);
      const quantity = text(item?.["commodity_quantity"]);
      const number = finite(item?.["value"]);
      return quantity && ELECTRIC.test(quantity) && number !== null ? [number] : [];
    });
    return {
      power: watts.length ? Num.sumAll(watts) / 1000 : null,
      mode: null,
      factor: null,
      at: epoch(object["measurement_timestamp"]),
    };
  }
  const mode = text(object["active_operation_mode_id"]);
  return {
    power: null,
    mode,
    factor: finite(object["operation_mode_factor"]),
    at: epoch(object["transition_timestamp"]),
  };
}
