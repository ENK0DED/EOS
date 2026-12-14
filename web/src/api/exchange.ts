import { Effect } from "effect";
/** Numeric UTC interchange. Dates are normalized before sorting or splitting. */
const day = 86_400_000;
export const fileLimit = 16 * 1024 * 1024;
export const rowLimit = 200_000;
export function instant(text: unknown): number {
  if (
    typeof text === "string" &&
    /^\d{4}-\d\d-\d\dT(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.0+)?(?:Z|[+-]\d\d:\d\d)$/.test(text)
  ) {
    const value = Date.parse(text);
    if (
      Number.isFinite(value) &&
      new Date(text.slice(0, 10)).toISOString().startsWith(text.slice(0, 10))
    )
      return value;
  }
  throw new Error(
    "Use a real ISO date with whole seconds and an offset, e.g. 2026-03-01T12:00:00Z.",
  );
}
export function ranges(start: string, end: string) {
  const first = instant(start),
    stop = instant(end);
  if (stop <= first || stop - first > 366 * day)
    throw new Error("End must follow start by at most 366 days. Try one month.");
  const pages = [];
  for (let at = first; at < stop; at += day)
    pages.push([
      new Date(at).toISOString(),
      new Date(Math.min(stop, at + day)).toISOString(),
    ] as const);
  return pages;
}
export type Row = readonly [string, number];
export function pages(input: unknown): Row[][] {
  if (!Array.isArray(input) || !input.length || input.length > rowLimit)
    throw new Error("Expected 1–200,000 rows. Split larger files by month.");
  const groups: Row[][] = [];
  let previous = -Infinity,
    first = -Infinity;
  for (const [i, row] of input.entries()) {
    try {
      if (
        !Array.isArray(row) ||
        row.length !== 2 ||
        typeof row[1] !== "number" ||
        !Number.isFinite(row[1])
      )
        throw new Error("Expected [timestamp, finite numeric value].");
      const at = instant(row[0]);
      if (at <= previous) throw new Error("Timestamps must be unique and increasing.");
      if (at - first >= day || groups.at(-1)?.length === 2000) {
        groups.push([]);
        first = at;
      }
      groups.at(-1)!.push([new Date(at).toISOString(), row[1]]);
      previous = at;
    } catch (error) {
      throw new Error("Row " + (i + 1) + " · " + String(error));
    }
  }
  return groups;
}

/** Stop at the first unconfirmed page. A lost reply can follow an applied write. */
export async function transfer(
  batches: readonly Row[][],
  send: (rows: Row[]) => Effect.Effect<unknown, import("./errors").ApiError>,
  execute: (
    program: Effect.Effect<boolean, import("./errors").ApiError>,
    action: string,
  ) => Promise<boolean | undefined>,
  progress: (count: number) => void,
) {
  let confirmed = 0;
  let started = false;
  await execute(
    Effect.gen(function* () {
      for (const page of batches) {
        started = true;
        yield* send(page);
        progress(++confirmed);
      }
      return true;
    }),
    "import",
  );
  const uncertain = started ? batches[confirmed] : undefined;
  return {
    confirmed,
    uncertain: uncertain ? ([uncertain[0]![0], uncertain.at(-1)![0]] as const) : null,
    unsent: batches.length - confirmed - Number(!!uncertain),
  };
}
