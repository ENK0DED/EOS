/** Dates with a time in the time zone of the home. */
const parts = new Map<string, Intl.DateTimeFormat>();
/** The time zone if the browser knows it. */
export function knownZone(name: unknown): string | null {
  if (typeof name !== "string" || name === "") return null;
  try {
    formatOf(name);
    return name;
  } catch {
    return null;
  }
}
function formatOf(timeZone: string): Intl.DateTimeFormat {
  let format = parts.get(timeZone);
  if (!format) {
    format = new Intl.DateTimeFormat("sv-SE", {
      timeZone,
      dateStyle: "short",
      timeStyle: "medium",
    });
    parts.set(timeZone, format);
  }
  return format;
}
const hasOffset = (text: string) => /(?:Z|[+-]\d{2}:?\d{2})$/i.test(text.slice(10));

/** The local date and time ("2026-07-16T07:00") of a stored moment, empty if it has none. */
export function localOf(value: unknown, timeZone: string): string {
  if (typeof value !== "string" || Number.isNaN(Date.parse(value))) return "";
  // Without an offset it is local time at home already.
  if (!hasOffset(value)) return value.replace(" ", "T").slice(0, 16);
  return formatOf(timeZone).format(new Date(value)).replace(" ", "T").slice(0, 16);
}

/** Minutes the local clock is ahead of UTC. */
const offsetAt = (instant: number, timeZone: string) =>
  Math.round(
    (Date.parse(`${formatOf(timeZone).format(instant).replace(" ", "T")}Z`) - instant) / 60_000,
  );

/**
 * A local date and time as the configuration stores it: with the offset of the home at that time,
 * or bare where its partner is stored bare. The backend refuses a mix of both.
 *
 * @param before - The stored moment. It is kept when the minute is the same.
 */
export function storedMoment(
  local: string,
  timeZone: string,
  before: unknown,
  partner?: unknown,
): string {
  if (typeof before === "string" && localOf(before, timeZone) === local.slice(0, 16)) return before;
  const text = local.length === 16 ? `${local}:00` : local;
  if (typeof partner === "string" && partner && !hasOffset(partner)) return text;
  const wall = Date.parse(`${text}Z`);
  // The first of two passes only fails within hours of a clock change.
  const guess = offsetAt(wall, timeZone);
  const offset = offsetAt(wall - guess * 60_000, timeZone);
  const size = Math.abs(offset);
  const two = (value: number) => String(Math.floor(value)).padStart(2, "0");
  return `${text}${offset < 0 ? "-" : "+"}${two(size / 60)}:${two(size % 60)}`;
}
