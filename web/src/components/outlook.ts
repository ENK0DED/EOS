/** The price outlook as percentage coordinates of a chart. */
import type { Overview } from "@/api";
import { niceScale } from "./chart";

type Price = NonNullable<Overview["price"]>;
const hour = 3_600_000;

/** Lines of the price and areas of its expected range, null when the server sends no range. */
export function outlookChart(
  { price, band, estimated_from: from }: Price,
  days: readonly number[],
) {
  if (!band?.length || !price.length) return null;
  const start = price[0]![0];
  const end = Math.max(price.at(-1)![0], band.at(-1)!.time) + hour;
  const values = [...price.map(([, value]) => value), ...band.flatMap((row) => [row.p10, row.p90])];
  const { low, high, ticks } = niceScale(Math.min(0, ...values), Math.max(...values));
  const x = (at: number) => (100 * (at - start)) / (end - start);
  const y = (value: number) => (100 * (high - value)) / (high - low);
  const line = (points: Price["price"]) =>
    points
      .map(([at, value], index) => {
        const joined = index > 0 && points[index - 1]![0] + hour === at;
        return `${joined ? "V" : `M${x(at)} `}${y(value)}H${x(at + hour)}`;
      })
      .join("");
  const area = (upper: "p90" | "p75", lower: "p10" | "p25") =>
    band
      .map((row) => {
        const [left, right] = [x(row.time), x(row.time + hour)];
        return `M${left} ${y(row[upper])}H${right}V${y(row[lower])}H${left}Z`;
      })
      .join("");
  const estimated = from ?? Infinity;
  return {
    known: line(price.filter(([at]) => at < estimated)),
    estimated: line(price.filter(([at]) => at >= estimated)),
    wide: area("p90", "p10"),
    narrow: area("p75", "p25"),
    ticks: ticks.map((value) => ({ value, at: 100 - y(value) })),
    days: days.filter((day) => day >= start && day < end).map((day) => ({ day, at: x(day) })),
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
