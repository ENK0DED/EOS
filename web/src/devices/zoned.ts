/**
 * Wall-clock values of the home's time zone for `datetime-local` inputs.
 *
 * The inputs show the time of the home (`general.timezone`), not of the browser. The values
 * sent to the server are exact instants in UTC (`…Z`).
 */

const formatters = new Map<string, Intl.DateTimeFormat>();

function formatter(timeZone: string): Intl.DateTimeFormat {
  let format = formatters.get(timeZone);
  if (!format) {
    format = new Intl.DateTimeFormat("en-CA", {
      timeZone,
      hourCycle: "h23",
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
    formatters.set(timeZone, format);
  }
  return format;
}

interface Wall {
  year: number;
  month: number;
  day: number;
  hour: number;
  minute: number;
  second: number;
}

function wall(ms: number, timeZone: string): Wall {
  const parts: Record<string, number> = {};
  for (const part of formatter(timeZone).formatToParts(ms)) {
    if (part.type !== "literal") parts[part.type] = Number(part.value);
  }
  return {
    year: parts.year ?? 1970,
    month: parts.month ?? 1,
    day: parts.day ?? 1,
    hour: parts.hour ?? 0,
    minute: parts.minute ?? 0,
    second: parts.second ?? 0,
  };
}

function wallAsUtc(value: Wall): number {
  return Date.UTC(value.year, value.month - 1, value.day, value.hour, value.minute, value.second);
}

/** Offset of the zone at an instant in milliseconds (local minus UTC). */
export function zoneOffset(ms: number, timeZone: string): number {
  return wallAsUtc(wall(Math.floor(ms / 1000) * 1000, timeZone)) - Math.floor(ms / 1000) * 1000;
}

const pad = (value: number, width = 2): string => String(value).padStart(width, "0");

/** The instant as `YYYY-MM-DDTHH:mm` in the zone, for a `datetime-local` input. */
export function toLocalInput(ms: number, timeZone: string): string {
  const value = wall(ms, timeZone);
  return `${pad(value.year, 4)}-${pad(value.month)}-${pad(value.day)}T${pad(value.hour)}:${pad(value.minute)}`;
}

/**
 * The instant of a wall-clock value in the zone, or null for an invalid value.
 *
 * A time that does not exist (skipped by a change of the clock) moves forward by the gap; a
 * time that exists twice resolves to its first occurrence.
 */
export function fromLocalInput(value: string, timeZone: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?$/.exec(value.trim());
  if (!match) return null;
  const [year, month, day, hour, minute, second] = match.slice(1).map((part) => Number(part ?? 0));
  const target = Date.UTC(year!, month! - 1, day!, hour!, minute!, second ?? 0);
  if (!Number.isFinite(target)) return null;
  const check = new Date(target);
  if (check.getUTCMonth() !== month! - 1 || check.getUTCDate() !== day!) return null;
  const candidates = [
    target - zoneOffset(target - 86400000, timeZone),
    target - zoneOffset(target + 86400000, timeZone),
  ];
  const exact = candidates
    .filter((ms) => zoneOffset(ms, timeZone) === target - ms)
    .sort((a, b) => a - b);
  if (exact.length > 0) return exact[0]!;
  return Math.max(...candidates);
}

/** Start of the slot that contains `ms`, counted from local midnight of the zone. */
export function slotStart(ms: number, intervalSeconds: number, timeZone: string): number {
  const today = wall(ms, timeZone);
  const midnight =
    fromLocalInput(`${pad(today.year, 4)}-${pad(today.month)}-${pad(today.day)}T00:00`, timeZone) ??
    ms;
  const interval = intervalSeconds * 1000;
  return midnight + Math.floor((ms - midnight) / interval) * interval;
}

/** The instant as an exact ISO date-time in UTC. */
export function toIso(ms: number): string {
  return new Date(ms).toISOString();
}
