/** Say times, directions, tables and own data in a few plain words. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { entryAt, useCatalog } from "../catalog";
import { useCurrency, useHomeZone } from "../context";
import { nodeAt, resolve, type Path } from "../schema";
import { durationParts, toShown, unitOf, type Unit } from "../units";
import { directionOf, tiltKind } from "./levels";
import { readImport, seriesFor, type Preview } from "./importdata";
import { localOf } from "./moments";
import { cell, columnsOf, numberIn, type Point } from "./points";
import {
  clockOf,
  clockText,
  isAlways,
  lengthOf,
  minutesOfDay,
  periodsOf,
  type Gap,
  type Pair,
  type Period,
  type Stored,
} from "./windows";

export type WindowKind = "value" | "reserve" | "run" | "plain" | "pairs";
/** What the value of a window means, from the settings around it. */
export function windowKind(list: Path): WindowKind {
  const text = list.join("/");
  if (text.includes("ignore_windows")) return "pairs";
  if (text.includes("reserve_soc_time_windows")) return "reserve";
  if (text.includes("cycle_time_windows")) return "run";
  return resolve(nodeAt([...list, "0"]) ?? {}).props?.value ? "value" : "plain";
}
/** The list in a setting that is the list itself or an object with it. */
export const listPath = (path: Path): Path =>
  nodeAt(path)?.props?.windows ? [...path, "windows"] : path;
/** The windows of a list, pairs of times included. */
export const storedWindows = (value: unknown): Stored[] =>
  (Array.isArray(value) ? (value as unknown[]) : []).map((item) =>
    Array.isArray(item)
      ? { start_time: (item as unknown as Pair)[0], end_time: (item as unknown as Pair)[1] }
      : ((item ?? {}) as Stored),
  );

export function useWords() {
  const { t, locale } = useI18n();
  const { optionOf } = useCatalog();
  const zone = useHomeZone();
  const currency = useCurrency();
  const priceUnit = () => unitOf({ input: "price" }, {}, null, currency.value);

  const number = (value: number, digits = 4) =>
    value.toLocaleString(locale.value, { maximumFractionDigits: digits });
  const amount = (value: number, unit: Unit) =>
    [number(toShown(value, unit), Math.min(unit.digits, 4)), unit.unit]
      .filter(Boolean)
      .join("\u00a0");
  /** The unit of a value inside a list, the same for every entry. */
  const unitAt = (path: Path, reference?: unknown) =>
    unitOf(entryAt(path), resolve(nodeAt(path) ?? {}), reference, currency.value);
  /** "2 hours 30 minutes" */
  const length = (seconds: number): string => {
    if (seconds > 3600 && seconds < 86_400 && seconds % 3600 && seconds % 60 === 0) {
      const minutes = seconds % 3600;
      return `${length(seconds - minutes)} ${length(minutes)}`;
    }
    const { amount: size, unit } = durationParts(seconds, "s");
    return t(`settings.page.duration.${unit}`, { n: number(size) }, size === 1 ? 1 : 2);
  };

  const names = computed(() => {
    const of = (options: Intl.DateTimeFormatOptions, dates: readonly number[]) => {
      const format = new Intl.DateTimeFormat(locale.value, { timeZone: "UTC", ...options });
      return dates.map((date) => format.format(date).replace(/\.$/, ""));
    };
    // The 5th of January 2026 is a Monday.
    const days = Array.from({ length: 7 }, (_, index) => Date.UTC(2026, 0, 5 + index));
    const months = Array.from({ length: 12 }, (_, index) => Date.UTC(2026, index, 1));
    return {
      day: of({ weekday: "short" }, days),
      longDay: of({ weekday: "long" }, days),
      month: of({ month: "short" }, months),
      longMonth: of({ month: "long" }, months),
    };
  });
  /** "Mo-Fr" for neighbours, else the names in a row. */
  const row = (values: readonly number[], of: readonly string[], first: number): string => {
    const at = (value: number | undefined) => of[(value ?? 0) - first] ?? String(value);
    const neighbours = values.every((value, index) => !index || value === values[index - 1]! + 1);
    return values.length > 2 && neighbours
      ? `${at(values[0])}-${at(values.at(-1))}`
      : values.map(at).join(", ");
  };
  const daysOf = ({ days, windows: [first = {}] }: Period): string => {
    if (days.length === 7) return t("settings.control.windows.everyDay");
    if (days.length) return row(days, names.value.day, 0);
    // A weekday by a name this page does not know.
    return typeof first.day_of_week === "string" ? first.day_of_week : "";
  };
  const timesOf = ({ windows: [first = {}] }: Period): string => {
    const start = clockOf(first.start_time);
    const seconds = lengthOf(first);
    if (start === null || seconds === null)
      return t("settings.control.windows.broken", {
        text: [first.start_time, first.end_time ?? first.duration].filter(Boolean).join(", "),
      });
    const from = clockText(start);
    if (seconds === 0) return t("settings.control.windows.empty", { from });
    if (seconds > 86_400)
      return t("settings.control.windows.long", { from, length: length(seconds) });
    if (start === 0 && seconds === 86_400) return t("settings.control.windows.allDay");
    const until = clockText(start + seconds);
    return start + seconds > 86_400 && seconds === 86_400
      ? t("settings.control.windows.nextDay", { from, until })
      : t("settings.control.windows.span", { from, until });
  };
  const dateText = (date: unknown): string => {
    const at = Date.parse(`${String(date).slice(0, 10)}T00:00:00Z`);
    return Number.isNaN(at)
      ? String(date)
      : new Date(at).toLocaleDateString(locale.value, { dateStyle: "medium", timeZone: "UTC" });
  };
  /** When a period applies: "Mo-Fr, 22:00 to 06:00". */
  function whenOf(period: Period): string {
    const date = period.windows[0]?.date;
    const months = period.months.length
      ? t("settings.control.windows.inMonth", {
          months:
            period.months.length === 1
              ? names.value.longMonth[period.months[0]! - 1]
              : row(period.months, names.value.month, 1),
        })
      : "";
    return [
      daysOf(period),
      timesOf(period),
      months,
      date ? t("settings.control.windows.onDate", { date: dateText(date) }) : "",
    ]
      .filter(Boolean)
      .join(", ");
  }
  /** What applies in a period, empty for windows without a value. */
  function valueOf(period: Period, list: Path): string {
    const kind = windowKind(list);
    const value = period.windows[0]?.value;
    if (kind === "plain" || kind === "pairs") return "";
    if (typeof value !== "number")
      return t(`settings.control.windows.${kind === "reserve" ? "general" : "noValue"}`);
    return kind === "run"
      ? t("settings.control.windows.run", { n: Math.floor(value) + 1 })
      : amount(value, unitAt([...list, "0", "value"]));
  }
  function windows(value: unknown, path: Path): string {
    const list = listPath(path);
    const inner =
      list === path || Array.isArray(value) ? value : (value as { windows?: unknown }).windows;
    const periods = periodsOf(storedWindows(inner));
    if (periods.length === 0) return t("settings.none");
    const everyDay = t("settings.control.windows.everyDay");
    const sentence = (period: Period, index: number): string => {
      const says = valueOf(period, list);
      if (says && isAlways(period))
        return index ? t("settings.control.windows.otherwise", { value: says }) : says;
      const when = whenOf(period);
      const days = daysOf(period) ? when : [everyDay, when].join(", ");
      return says ? `${when}: ${says}` : days;
    };
    return periods.length > 2
      ? t("settings.control.windows.count", { n: periods.length })
      : periods.map(sentence).join("; ");
  }
  /** When no window of a tariff applies. */
  function gapText({ from, until, month }: Gap): string {
    const day = names.value.longDay[Math.floor(from / minutesOfDay)]!;
    const end = Math.min(until, (Math.floor(from / minutesOfDay) + 1) * minutesOfDay);
    const when =
      from === 0 && until === 7 * minutesOfDay
        ? t("settings.control.windows.gapAlways")
        : t("settings.control.windows.gapAt", {
            day,
            from: clockText((from % minutesOfDay) * 60),
            until: clockText((end % minutesOfDay) * 60),
          });
    return month
      ? t("settings.control.windows.gapIn", { when, month: names.value.longMonth[month - 1] })
      : when;
  }

  /** English writes directions small inside a sentence. */
  const inSentence = (name: string) => (locale.value === "de" ? name : name.toLowerCase());
  const direction = (degrees: number) => t(`settings.control.compass.${directionOf(degrees)}`);

  function points(path: Path, value: readonly Point[]): string {
    if (value.length === 0) return t("settings.none");
    const columns = columnsOf(nodeAt(path) ?? {});
    const [first, last] = [columns[0]!, columns.at(columns.length > 3 ? 2 : -1)!];
    const list = (column: string) =>
      value.flatMap((point) => numberIn(point, column) ?? []).toSorted((a, b) => a - b);
    const say = (column: string, item: number) =>
      amount(item, unitAt([...path, "0", column], columnReference(value, column)));
    if (columns.length === 2 && value.length <= 3)
      return value
        .map((point) =>
          [first, last]
            .map((column) => {
              const item = cell(point, column);
              return typeof item === "number" ? say(column, item) : "?";
            })
            .join(": "),
        )
        .join("; ");
    const values = list(last);
    const count = t("settings.control.points.count", { n: value.length });
    return values.length
      ? t("settings.control.points.range", {
          count,
          low: say(last, values[0]!),
          high: say(last, values.at(-1)!),
        })
      : count;
  }

  function levels(path: Path, value: readonly unknown[]): string {
    const list = value.filter((item) => typeof item === "number").toSorted((a, b) => a - b);
    const unit = unitAt([...path, "0"]);
    if (list.length === 0) return t("settings.control.levels.none");
    if (list.length <= 5) return list.map((item) => amount(item, unit)).join(", ");
    return t("settings.control.levels.summary", {
      n: list.length,
      low: amount(list[0]!, unit),
      high: amount(list.at(-1)!, unit),
    });
  }

  function importRange({ key, unit, low, high, missing }: Preview["series"][number]): string {
    const name = t(`settings.control.import.names.${key}`);
    const shown: Unit =
      unit === "W"
        ? high < 1000
          ? { factor: 1, unit: "W", digits: 1 }
          : { factor: 1e-3, unit: "kW", digits: 2 }
        : unit === "amount/Wh"
          ? { factor: 1000, unit: priceUnit().unit, digits: priceUnit().factor > 1 ? 2 : 4 }
          : { factor: 1, unit, digits: 1 };
    // Prices are stored per watt-hour and shown like all others.
    const price = priceUnit().factor;
    const factor = unit === "amount/Wh" ? shown.factor * price : shown.factor;
    const say = (value: number) => number(value * factor, shown.digits);
    const text =
      low === high
        ? t("settings.control.import.constant", { name, low: `${say(low)} ${shown.unit}` })
        : t("settings.control.import.range", {
            name,
            low: say(low),
            high: `${say(high)} ${shown.unit}`,
          });
    return missing ? `${text} (${t("settings.control.import.missing", { n: missing })})` : text;
  }
  const moment = (value: unknown): string => {
    const local = localOf(value, zone.value);
    return local
      ? new Date(`${local}Z`).toLocaleString(locale.value, {
          dateStyle: "medium",
          timeStyle: "short",
          timeZone: "UTC",
        })
      : String(value);
  };
  function preview({ series, interval, start }: Preview): string {
    const n = series[0]?.count ?? 0;
    return t("settings.control.import.preview", {
      count:
        interval === 3600
          ? t("settings.control.import.hourly", { n })
          : t("settings.control.import.every", { n, length: length(interval) }),
      start: start
        ? t("settings.control.import.fromStart", { start: moment(start) })
        : t("settings.control.import.now"),
      range: series.map(importRange).join(", "),
    });
  }
  function imported(path: Path, text: string): string {
    const reading = readImport(text, seriesFor(path));
    if ("preview" in reading) return preview(reading.preview);
    if ("table" in reading) return t("settings.control.import.table");
    const { code, ...rest } = reading.problem;
    return t(`settings.control.import.problem.${code}`, rest);
  }

  /** The value in words, or undefined for a setting that another part describes. */
  function describe(path: Path, value: unknown): string | undefined {
    const [input] = entryAt(path).input?.split(":") ?? [];
    const list = Array.isArray(value) && value.length ? (value as readonly unknown[]) : null;
    switch (input) {
      case "timewindows":
        return typeof value === "object" ? windows(value, path) : undefined;
      case "time": {
        const clock = clockOf(value);
        return clock === null ? undefined : clockText(clock);
      }
      case "date":
        return typeof value === "string" ? dateText(value) : undefined;
      case "datetime":
        return moment(value);
      case "weekdays":
        return typeof value === "number" ? names.value.longDay[value] : undefined;
      case "run":
        return typeof value === "number"
          ? t("settings.control.windows.run", { n: Math.floor(value) + 1 })
          : undefined;
      case "compass":
        return typeof value === "number" ? `${direction(value)}, ${number(value)}°` : undefined;
      case "tilt":
        return typeof value === "number"
          ? `${number(value)}°, ${t(`settings.control.tilt.${tiltKind(value)}`)}`
          : undefined;
      case "horizon": {
        if (!list) return undefined;
        const heights = list.map(Number);
        const height = Math.max(0, ...heights);
        return height === 0
          ? t("settings.control.horizon.none")
          : t("settings.control.horizon.words", {
              height: number(height),
              direction: inSentence(direction((heights.indexOf(height) / heights.length) * 360)),
            });
      }
      case "curve":
        return list ? points(path, list as readonly Point[]) : undefined;
      case "levels":
        return list ? levels(path, list) : undefined;
      case "sections": {
        if (!list) return undefined;
        const powers = list.map(Number);
        const unit = unitAt([...path, "0"], Math.max(...powers));
        return powers.length > 4
          ? t("settings.control.sections.count", {
              n: powers.length,
              low: amount(Math.min(...powers), unit),
              high: amount(Math.max(...powers), unit),
            })
          : powers.map((power) => amount(power, unit)).join(", ");
      }
      case "weights": {
        const known = entryAt(path).default as Readonly<Record<string, unknown>> | undefined;
        const changed = Object.entries((value ?? {}) as Record<string, unknown>).filter(
          ([name, item]) => Number(item) !== Number(known?.[name]),
        ).length;
        return changed
          ? t("settings.control.weights.changed", { n: changed })
          : t("settings.control.weights.same");
      }
      case "union": {
        if (value === null || typeof value !== "object") return undefined;
        const kind = (value as { kind?: unknown }).kind;
        if (typeof kind === "string") return optionOf([...path, "kind"], kind).label;
        return t(
          `settings.control.union.${"heat_gain_kelvin_per_kwh" in value ? "heat" : "electric"}`,
        );
      }
      case "import":
        return typeof value === "string" && path.at(-1) === "import_json"
          ? imported(path, value)
          : undefined;
      default:
        return undefined;
    }
  }
  return {
    describe,
    names,
    amount,
    number,
    unitAt,
    length,
    whenOf,
    valueOf,
    gapText,
    direction,
    preview,
  };
}

/** One size decides the unit of a whole column, so that kW and W do not stand below each other. */
export const columnReference = (points: readonly Point[], column: string): number | undefined => {
  const values = points.flatMap((point) => numberIn(point, column) ?? []);
  return values.length ? Math.max(...values) : undefined;
};
