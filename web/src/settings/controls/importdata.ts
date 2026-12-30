/** Own forecasts and prices as text: what they may hold, an example, and what a text says. */
import providers from "../catalog/providers.json";
import type { Path } from "../schema";
import { clockOf, secondsOf } from "./windows";

export interface Series {
  key: string;
  /** The stored unit: "W", "amount/Wh", "%" or "°C". */
  unit: string;
}
const forms: Readonly<Record<string, string>> = {
  pvforecastimport: "PVForecastImport",
  loadimport: "LoadImport",
  elecpriceimport: "ElecPriceImport",
  feedintariffimport: "FeedInTariffImport",
  elecfeeimport: "ElecFeeImport",
  weatherimport: "WeatherImport",
};
/** The series a source reads, named by the settings around the text. */
export function seriesFor(path: Path): Series[] {
  const form = forms[path.at(-2) ?? ""];
  const keys: readonly string[] =
    (form && (providers.importForm.keys as Record<string, string[]>)[form]) || [];
  return keys.map((text) => {
    const [, key = text, unit = ""] = /^(\S+) \[(.+)\]$/.exec(text) ?? [];
    return { key, unit };
  });
}

/** A day that looks like the real thing. */
const samples: Readonly<Record<string, readonly number[]>> = {
  pv: [
    0, 0, 0, 0, 0, 0, 120, 480, 1100, 1900, 2600, 3100, 3200, 3000, 2500, 1800, 1000, 400, 90, 0, 0,
    0, 0, 0,
  ],
  load: [
    250, 230, 220, 220, 230, 280, 450, 620, 480, 400, 380, 420, 600, 480, 400, 390, 430, 620, 850,
    780, 640, 520, 400, 300,
  ],
};
const sampleOf = ({ key, unit }: Series): readonly number[] => {
  if (key.startsWith("pvforecast")) return samples.pv!;
  if (key.startsWith("load")) return samples.load!;
  const value =
    unit === "°C" ? 8.5 : unit === "%" ? 19 : key.startsWith("feed_in") ? 0.00008 : 0.0003;
  return Array.from({ length: 24 }, () => value);
};
/** A text to start from: the first series over two days, one value per hour. */
export function exampleFor(series: readonly Series[]): string {
  const [first] = series;
  if (!first) return "{}";
  const day = sampleOf(first);
  return JSON.stringify({ [first.key]: [...day, ...day] });
}

export type Problem =
  | { code: "syntax" }
  | { code: "form" }
  | { code: "unknown"; names: string }
  | { code: "list" | "values"; name: string }
  | { code: "lengths" | "empty" | "interval" | "start" };
export interface Preview {
  series: (Series & { count: number; low: number; high: number; missing: number })[];
  interval: number;
  start: string | null;
}
export type Reading = { problem: Problem } | { preview: Preview } | { table: true };

/** The importer takes the text in quotes too. */
function parse(text: string): unknown {
  const data: unknown = JSON.parse(text.trim().replace(/^'([\s\S]*)'$/, "$1"));
  return typeof data === "string" ? JSON.parse(data) : data;
}

/** Say what the text means to the importer, or what is wrong with it. */
export function readImport(text: string, series: readonly Series[]): Reading {
  let data: unknown;
  try {
    data = parse(text);
  } catch {
    return { problem: { code: "syntax" } };
  }
  if (data === null || typeof data !== "object" || Array.isArray(data))
    return { problem: { code: "form" } };
  // A table with a time for every row. Only the server can check it fully.
  if ("data" in data && typeof data.data === "object" && !series.some(({ key }) => key in data))
    return { table: true };
  const values = data as Record<string, unknown>;
  const found = series.filter(({ key }) => key in values);
  const others = Object.keys(values).filter(
    (key) => key !== "start_datetime" && key !== "interval",
  );
  if (found.length === 0)
    return {
      problem: others.length ? { code: "unknown", names: others.join(", ") } : { code: "empty" },
    };
  const previews: Preview["series"] = [];
  for (const { key, unit } of found) {
    const list = values[key];
    if (!Array.isArray(list)) return { problem: { code: "list", name: key } };
    // The importer takes numbers in quotes too.
    const read = list.map((item: unknown) =>
      typeof item === "string" && item.trim() ? Number(item) : item,
    );
    if (read.some((item) => item !== null && !Number.isFinite(item)))
      return { problem: { code: "values", name: key } };
    const numbers = read.filter((item): item is number => typeof item === "number");
    if (numbers.length === 0) return { problem: { code: "empty" } };
    previews.push({
      key,
      unit,
      count: list.length,
      low: Math.min(...numbers),
      high: Math.max(...numbers),
      missing: list.length - numbers.length,
    });
  }
  if (new Set(previews.map(({ count }) => count)).size > 1) return { problem: { code: "lengths" } };
  let interval = 3600;
  if ("interval" in values) {
    const given = values.interval;
    const clock = clockOf(given);
    interval = clock ?? secondsOf(given) ?? 0;
    if (interval < 1 || interval % 1 || 3600 % interval) return { problem: { code: "interval" } };
  }
  const start = values.start_datetime;
  if (start !== undefined && (typeof start !== "string" || Number.isNaN(Date.parse(start))))
    return { problem: { code: "start" } };
  return { preview: { series: previews, interval, start: start ?? null } };
}
