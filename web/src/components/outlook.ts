/** The price outlook as percentage coordinates of a chart. */
import type { Overview } from "@/api";
import { niceScale } from "./chart";

type Price = NonNullable<Overview["price"]>;
const hour = 3_600_000;

/**
 * When each planned price ends: at the next one, or after a time like the one before it at the
 * end and before a gap.
 */
function ends(times: readonly number[]): number[] {
  let length = hour;
  return times.map((at, index) => {
    const next = (times[index + 1] ?? Infinity) - at;
    if (next <= hour) length = next;
    return at + length;
  });
}

/** Estimates are hourly, also a single one and after prices of a quarter of an hour. */
const hourEnds = (times: readonly number[]): number[] =>
  times.map((at, index) => Math.min(at + hour, times[index + 1] ?? Infinity));

/** Lines of the price and areas of its expected range, null when the server sends no range. */
export function outlookChart(
  { price: planned, estimate_beyond_horizon: beyond, band, estimated_from: from }: Price,
  days: readonly number[],
) {
  if (!band?.length || !planned.length) return null;
  const price = [...planned, ...(beyond ?? [])];
  const start = Math.min(price[0]![0], band[0]!.time);
  const later = hourEnds((beyond ?? []).map(([at]) => at));
  // The last planned price lasts no longer than to the first estimate.
  const plannedEnds = ends(planned.map(([at]) => at)).map((at) =>
    Math.min(at, beyond?.[0]?.[0] ?? Infinity),
  );
  const priceEnds = [...plannedEnds, ...later];
  const bandEnds = hourEnds(band.map(({ time }) => time));
  const end = Math.max(priceEnds.at(-1)!, bandEnds.at(-1)!);
  const values = [...price.map(([, value]) => value), ...band.flatMap((row) => [row.p10, row.p90])];
  const { low, high, ticks } = niceScale(Math.min(0, ...values), Math.max(...values));
  const x = (at: number) => (100 * (at - start)) / (end - start);
  const y = (value: number) => (100 * (high - value)) / (high - low);
  const estimated = from ?? planned.at(-1)![0] + 1;
  const line = (part: "known" | "estimated") =>
    price
      .map(([at, value], index) => {
        if (at < estimated !== (part === "known")) return "";
        const before = price[index - 1]?.[0] ?? -Infinity;
        const joined = priceEnds[index - 1] === at && before < estimated === at < estimated;
        return `${joined ? "V" : `M${x(at)} `}${y(value)}H${x(priceEnds[index]!)}`;
      })
      .join("");
  const area = (upper: "p90" | "p75", lower: "p10" | "p25") =>
    band
      .map((row, index) => {
        const [left, right] = [x(row.time), x(bandEnds[index]!)];
        return `M${left} ${y(row[upper])}H${right}V${y(row[lower])}H${left}Z`;
      })
      .join("");
  return {
    known: line("known"),
    estimated: line("estimated"),
    wide: area("p90", "p10"),
    narrow: area("p75", "p25"),
    ticks: ticks.map((value) => ({ value, at: 100 - y(value) })),
    days: days.filter((day) => day >= start && day < end).map((day) => ({ day, at: x(day) })),
  };
}

/** The lowest and highest price of both expected ranges among the hours of one day. */
export function dayRange(band: Price["band"], inDay: (at: number) => boolean) {
  const rows = (band ?? []).filter(({ time }) => inDay(time));
  if (!rows.length) return null;
  return {
    wide: {
      low: Math.min(...rows.map(({ p10 }) => p10)),
      high: Math.max(...rows.map(({ p90 }) => p90)),
    },
    narrow: {
      low: Math.min(...rows.map(({ p25 }) => p25)),
      high: Math.max(...rows.map(({ p75 }) => p75)),
    },
  };
}

/** How much more or less was measured than forecast over all days, null without a forecast. */
export function deviation(days: Overview["days"], key: "pv" | "load"): number | null {
  let forecast = 0;
  let measured = 0;
  for (const day of days) {
    forecast += day[key]?.forecast_kwh ?? 0;
    measured += day[key]?.measured_kwh ?? 0;
  }
  return forecast > 0 ? (100 * (measured - forecast)) / forecast : null;
}
