/**
 * Time axis in the time zone of the home.
 *
 * Instants are epoch milliseconds. Slots step by their fixed length; their boundaries are
 * aligned to the wall clock of the home, so that hourly slots start at full local hours also
 * in zones with half-hour offsets, and days with a change of the clock have 23 or 25 hours.
 */

const formatters = new Map<string, Intl.DateTimeFormat | null>();

function formatter(zone: string): Intl.DateTimeFormat | null {
  if (!formatters.has(zone)) {
    try {
      formatters.set(
        zone,
        new Intl.DateTimeFormat("en-US", {
          timeZone: zone,
          hourCycle: "h23",
          year: "numeric",
          month: "2-digit",
          day: "2-digit",
          hour: "2-digit",
          minute: "2-digit",
          second: "2-digit",
        }),
      );
    } catch {
      formatters.set(zone, null);
    }
  }
  return formatters.get(zone) ?? null;
}

/** Wall-clock fields of an instant in a zone; UTC for an unknown zone. */
export function wallClock(
  instant: number,
  zone: string,
): { year: number; month: number; day: number; hour: number; minute: number; second: number } {
  const format = formatter(zone);
  if (!format) {
    const date = new Date(instant);
    return {
      year: date.getUTCFullYear(),
      month: date.getUTCMonth() + 1,
      day: date.getUTCDate(),
      hour: date.getUTCHours(),
      minute: date.getUTCMinutes(),
      second: date.getUTCSeconds(),
    };
  }
  const parts: Record<string, number> = {};
  for (const part of format.formatToParts(instant)) {
    if (part.type !== "literal") parts[part.type] = Number(part.value);
  }
  return {
    year: parts["year"] ?? 1970,
    month: parts["month"] ?? 1,
    day: parts["day"] ?? 1,
    hour: (parts["hour"] ?? 0) % 24,
    minute: parts["minute"] ?? 0,
    second: parts["second"] ?? 0,
  };
}

/** Offset of the zone from UTC at an instant [ms]. */
export function zoneOffset(instant: number, zone: string): number {
  const wall = wallClock(instant, zone);
  const local = Date.UTC(wall.year, wall.month - 1, wall.day, wall.hour, wall.minute, wall.second);
  return local - Math.floor(instant / 1000) * 1000;
}

/** The local calendar day of an instant as `YYYY-MM-DD`. */
export function dayKey(instant: number, zone: string): string {
  const wall = wallClock(instant, zone);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${wall.year}-${pad(wall.month)}-${pad(wall.day)}`;
}

/** The start of the slot of length `interval` that holds `instant`, on the local wall clock. */
export function alignStart(instant: number, interval: number, zone: string): number {
  if (!(interval > 0)) return instant;
  const offset = zoneOffset(instant, zone);
  const start = Math.floor((instant + offset) / interval) * interval - offset;
  // Past a change of the clock the floored local time may lie in the other offset.
  return start > instant ? start - interval : start;
}

/** Slot windows of fixed length from the slot holding `from` up to `to`. */
export function windows(
  from: number,
  to: number,
  interval: number,
  zone: string,
): ReadonlyArray<readonly [number, number]> {
  if (!(interval > 0) || !(to > from)) return [];
  const result: Array<readonly [number, number]> = [];
  // Guard against runaway loops: at most 60 days of 1-minute slots.
  for (
    let start = alignStart(from, interval, zone);
    start < to && result.length < 86400;
    start += interval
  ) {
    result.push([start, start + interval]);
  }
  return result;
}
