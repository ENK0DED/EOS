/**
 * Tolerant readers for wire values.
 *
 * The API layer decodes the answers with Schema and keeps their shape. The domain reads them
 * structurally, so that it depends on the fields it uses only and treats every missing or
 * malformed value as missing.
 */
import { Array as Arr, Order } from "effect";

/** A JSON object as the server sends it. */
export type Wire = Readonly<Record<string, unknown>>;

/** A value with its time [epoch ms]. */
export interface Point {
  readonly at: number;
  readonly value: number;
}

/** A row of a data frame with its time [epoch ms]. */
export interface Row {
  readonly at: number;
  readonly cells: Wire;
}

const byTime = Order.mapInput(Order.Number, (item: { readonly at: number }) => item.at);

/** The value as an object, or null. */
export function record(value: unknown): Wire | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Wire)
    : null;
}

/** The value as an array, or an empty one. */
export function list(value: unknown): readonly unknown[] {
  return Array.isArray(value) ? value : [];
}

/** A finite number, or null. */
export function finite(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** A non-empty string, or null. */
export function text(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

/** Strings of an array, others dropped. */
export function texts(value: unknown): readonly string[] {
  return list(value).filter((item): item is string => typeof item === "string" && item !== "");
}

/** Follow a path of keys through nested objects. */
export function at(value: unknown, ...keys: readonly string[]): unknown {
  let current: unknown = value;
  for (const key of keys) {
    const object = record(current);
    if (!object) return undefined;
    current = object[key];
  }
  return current;
}

/**
 * Parse an ISO 8601 date-time of the server to epoch milliseconds.
 *
 * Fractions beyond milliseconds are cut, a space between date and time is accepted, and a
 * date-time without an offset is read as UTC, as pandas writes naive data in UTC.
 */
export function epoch(value: unknown): number | null {
  if (typeof value !== "string") return null;
  const match =
    /^(\d{4}-\d{2}-\d{2})[T ](\d{2}:\d{2}(?::\d{2})?)(?:\.(\d+))?(Z|[+-]\d{2}:?\d{2})?$/.exec(
      value.trim(),
    );
  if (!match) return null;
  const [, date, time, fraction, zone] = match;
  const millis = fraction ? `.${fraction.slice(0, 3).padEnd(3, "0")}` : "";
  const offset = !zone ? "Z" : zone.length === 5 ? `${zone.slice(0, 3)}:${zone.slice(3)}` : zone;
  const parsed = Date.parse(`${date}T${time}${millis}${offset}`);
  return Number.isFinite(parsed) ? parsed : null;
}

/** The rows of a `PydanticDateTimeDataFrame`, sorted by time. */
export function frameRows(frame: unknown): readonly Row[] {
  const data = record(at(frame, "data"));
  if (!data) return [];
  const rows: Row[] = [];
  for (const [key, cells] of Object.entries(data)) {
    const row = record(cells);
    const time = epoch(key) ?? epoch(row?.["date_time"]);
    if (row && time !== null) rows.push({ at: time, cells: row });
  }
  return Arr.sort(rows, byTime);
}

/** The numeric points of a `PydanticDateTimeSeries`, sorted by time. */
export function seriesPoints(series: unknown): readonly Point[] {
  const data = record(at(series, "data"));
  if (!data) return [];
  const points: Point[] = [];
  for (const [key, raw] of Object.entries(data)) {
    const time = epoch(key);
    const value = finite(raw);
    if (time !== null && value !== null) points.push({ at: time, value });
  }
  return Arr.sort(points, byTime);
}

/** The entries of a configured device collection: a map by id or a list with `device_id`. */
export function deviceEntries(value: unknown): ReadonlyArray<readonly [string, Wire, string]> {
  const object = record(value);
  if (object) {
    return Object.entries(object).flatMap(([key, item]) => {
      const settings = record(item);
      return settings ? [[text(settings["device_id"]) ?? key, settings, key] as const] : [];
    });
  }
  return list(value).flatMap((item, index) => {
    const settings = record(item);
    const id = text(settings?.["device_id"]);
    return settings && id ? [[id, settings, String(index)] as const] : [];
  });
}
