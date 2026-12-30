/**
 * Time windows as the configuration stores them, and as somebody would say them.
 *
 * The backend keeps one weekday and one month per window. Neighbours that differ only in these
 * are one sentence here ("Mo-Fr, 22:00 to 06:00"). Taking a list apart into sentences and putting
 * it together again gives the same list, so a window nobody edits stays as it is.
 */
export type Stored = Readonly<Record<string, unknown>>;
export type Pair = readonly [start: string, end: string];

/** One sentence: the stored windows it stands for, and what they have in common. */
export interface Period {
  windows: readonly Stored[];
  /** 0 = Monday. Empty: every day. */
  days: readonly number[];
  /** 1 = January. Empty: the whole year. */
  months: readonly number[];
}

export const minutesOfDay = 1440;
const english = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/** Seconds since midnight of a stored time ("06:00", "06:00:00.000000"). */
export function clockOf(value: unknown): number | null {
  const found =
    typeof value === "string" ? /^(\d{1,2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?$/.exec(value) : null;
  if (!found) return null;
  const [hour, minute, second] = [found[1], found[2], found[3] ?? 0].map(Number);
  return hour! < 24 && minute! < 60 && second! < 60 ? hour! * 3600 + minute! * 60 + second! : null;
}
const two = (value: number) => String(Math.floor(value)).padStart(2, "0");
/** "06:00", with seconds only where there are some. */
export const clockText = (seconds: number): string => {
  const rest = seconds % 86_400;
  return `${two(rest / 3600)}:${two((rest % 3600) / 60)}` + (rest % 60 ? `:${two(rest % 60)}` : "");
};

const unitSeconds: Readonly<Record<string, number>> = {
  week: 604_800,
  day: 86_400,
  hour: 3600,
  hr: 3600,
  h: 3600,
  minute: 60,
  min: 60,
  m: 60,
  second: 1,
  sec: 1,
  s: 1,
};
/** Seconds of a stored duration: "PT2H30M", "1 day 2 hours" or a number of seconds. */
export function secondsOf(value: unknown): number | null {
  if (value === null || value === undefined) return 0;
  if (typeof value === "number") return value;
  if (typeof value !== "string") return null;
  const text = value.trim();
  const iso = /^P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+(?:\.\d+)?)S)?)?$/.exec(
    text,
  );
  if (iso) {
    const [weeks, days, hours, minutes, seconds] = iso.slice(1).map((part) => Number(part ?? 0));
    return weeks! * 604_800 + days! * 86_400 + hours! * 3600 + minutes! * 60 + seconds!;
  }
  if (/^\d+(\.\d+)?$/.test(text)) return Number(text);
  const parts = text.toLowerCase().match(/[\d.]+|[a-z]+/g) ?? [];
  let total = 0;
  for (let index = 0; index < parts.length; index += 2) {
    const amount = Number(parts[index]);
    const name = parts[index + 1] ?? "";
    const size = unitSeconds[name] ?? unitSeconds[name.replace(/s$/, "")];
    if (!Number.isFinite(amount) || size === undefined) return null;
    total += amount * size;
  }
  return parts.length ? total : null;
}

/** The weekday of a window as a number, null for every day and undefined for an unknown name. */
export function dayOf(value: unknown): number | null | undefined {
  if (value === null || value === undefined) return null;
  if (typeof value === "number") return value;
  const index = english.indexOf(String(value).toLowerCase());
  return index < 0 ? undefined : index;
}

/**
 * How long a window lasts in seconds. The later of its two ends counts, and an end that is not
 * after the start is on the next day. Null: a value this page cannot read.
 */
export function lengthOf(window: Stored): number | null {
  const start = clockOf(window.start_time);
  const duration = secondsOf(window.duration);
  if (start === null || duration === null) return null;
  if (window.end_time === null || window.end_time === undefined) return duration;
  const end = clockOf(window.end_time);
  if (end === null) return null;
  return Math.max(duration, end > start ? end - start : end - start + 86_400);
}

const day = (window: Stored) => dayOf(window.day_of_week);
const month = (window: Stored) => (typeof window.month === "number" ? window.month : null);
const common = (window: Stored) => {
  const { day_of_week: _day, month: _month, ...rest } = window;
  return JSON.stringify(Object.entries(rest).toSorted(([a], [b]) => (a < b ? -1 : 1)));
};
const distinct = <T>(values: readonly T[]): T[] => [...new Set(values)];

/** Whether the windows are every combination of their weekdays and months, each once. */
function complete(windows: readonly Stored[]): boolean {
  const days = distinct(windows.map(day));
  const months = distinct(windows.map(month));
  const keys = new Set(windows.map((window) => `${day(window)}/${month(window)}`));
  return (
    keys.size === windows.length &&
    days.length * months.length === windows.length &&
    !days.includes(undefined) &&
    (days.length === 1 || !days.includes(null)) &&
    (months.length === 1 || !months.includes(null))
  );
}

const ascending = (values: readonly (number | null | undefined)[]): number[] =>
  distinct(values.filter((value) => typeof value === "number")).toSorted((a, b) => a - b);

/** The windows as sentences, in their order. */
export function periodsOf(windows: readonly Stored[]): Period[] {
  const found: Period[] = [];
  for (let start = 0; start < windows.length;) {
    const key = common(windows[start]!);
    let end = start + 1;
    while (end < windows.length && common(windows[end]!) === key) end++;
    while (end > start + 1 && !complete(windows.slice(start, end))) end--;
    const part = windows.slice(start, end);
    found.push({
      windows: part,
      days: ascending(part.map(day)),
      months: ascending(part.map(month)),
    });
    start = end;
  }
  return found;
}
export const windowsOf = (periods: readonly Period[]): Stored[] =>
  periods.flatMap(({ windows }) => windows);

/** Change what all windows of a sentence share. */
export const withCommon = (period: Period, change: Stored): Period => ({
  ...period,
  windows: period.windows.map((window) => ({ ...window, ...change })),
});

/** The sentence for other weekdays and months. Windows that stay keep everything they have. */
export function withDays(
  period: Period,
  days: readonly number[],
  months: readonly number[] = period.months,
): Period {
  const [first = {}] = period.windows;
  const wanted = (values: readonly number[]) => (values.length ? ascending(values) : [null]);
  const windows = wanted(months).flatMap((inMonth) =>
    wanted(days.length === 7 ? [] : days).map((onDay) => {
      const same = period.windows.find(
        (window) => day(window) === onDay && month(window) === inMonth,
      );
      if (same) return same;
      return {
        ...first,
        ...(onDay !== null || first.day_of_week !== undefined ? { day_of_week: onDay } : {}),
        ...(inMonth !== null || first.month !== undefined ? { month: inMonth } : {}),
      };
    }),
  );
  return periodsOf(windows)[0] ?? period;
}

/** Keep the way the stored time is written, so that the way there and back changes nothing. */
const written = (seconds: number, like: unknown): string =>
  typeof like === "string" && like.includes(".")
    ? `${two(seconds / 3600)}:${two((seconds % 3600) / 60)}:${two(seconds % 60)}.000000`
    : clockText(seconds);

const noLength = (window: Stored) => ("duration" in window ? { duration: "PT0S" } : {});

/** Move the start. The end stays, also when it was stored as a duration of up to a day. */
export function withStart(period: Period, clock: number): Period {
  const [first = {}] = period.windows;
  const start = clockOf(first.start_time);
  const length = lengthOf(first);
  const duration = secondsOf(first.duration) ?? 0;
  const moved = { start_time: written(clock, first.start_time) };
  if (start === null || length === null || duration === 0 || length > 86_400)
    return withCommon(period, moved);
  return withCommon(period, {
    ...moved,
    ...noLength(first),
    end_time: written((start + length) % 86_400, first.start_time),
  });
}
/** Set the end as a time of day, which also holds when the clocks change. */
export const withEnd = (period: Period, clock: number): Period =>
  withCommon(period, {
    ...noLength(period.windows[0] ?? {}),
    end_time: written(clock, period.windows[0]?.end_time ?? period.windows[0]?.start_time),
  });

export const allDay = { start_time: "00:00", end_time: "00:00" } as const;
/** Whether the sentence covers the day from midnight to midnight. */
export const isAllDay = ({ windows: [first = {}] }: Period): boolean =>
  clockOf(first.start_time) === 0 && lengthOf(first) === 86_400;
/** Whether the sentence always applies. Below it, nothing else counts. */
export const isAlways = (period: Period): boolean =>
  isAllDay(period) &&
  (period.days.length === 0 || period.days.length === 7) &&
  (period.months.length === 0 || period.months.length === 12) &&
  !period.windows[0]?.date;

/** The minutes of a week a window covers, from Monday at midnight. */
function minutesIn(window: Stored, mark: (minute: number) => void) {
  const start = clockOf(window.start_time);
  const length = lengthOf(window);
  const on = day(window);
  if (start === null || length === null || on === undefined) return;
  const from = Math.floor(start / 60);
  const count = Math.min(Math.ceil(length / 60), 7 * minutesOfDay);
  for (const weekday of on === null ? [0, 1, 2, 3, 4, 5, 6] : [on])
    for (let minute = 0; minute < count; minute++)
      mark((weekday * minutesOfDay + from + minute) % (7 * minutesOfDay));
}

export interface Gap {
  /** Minutes of the week, from Monday at midnight. */
  from: number;
  until: number;
  /** The month, when windows apply only in some. */
  month: number | null;
}
/** The first time of the week no window covers, null when there is none. Single dates do not count. */
export function gapOf(windows: readonly Stored[]): Gap | null {
  const usual = windows.filter((window) => !window.date);
  const months = usual.some(month) ? Array.from({ length: 12 }, (_, index) => index + 1) : [null];
  for (const inMonth of months) {
    const covered = new Uint8Array(7 * minutesOfDay);
    for (const window of usual)
      if (month(window) === null || month(window) === inMonth)
        minutesIn(window, (minute) => (covered[minute] = 1));
    const from = covered.indexOf(0);
    if (from < 0) continue;
    const next = covered.indexOf(1, from);
    return { from, until: next < 0 ? covered.length : next, month: inMonth };
  }
  return null;
}

/**
 * The sentences that lose some of their time to one above them with another value. The backend
 * takes the first window that fits.
 */
export function overruled(periods: readonly Period[]): number[] {
  const owner = new Map<number, unknown>();
  return periods.flatMap((period, index) => {
    if (period.windows[0]?.date || period.months.length) return [];
    let loses = false;
    const own: number[] = [];
    for (const window of period.windows)
      minutesIn(window, (minute) => {
        if (owner.has(minute)) loses ||= owner.get(minute) !== window.value;
        else own.push(minute);
      });
    for (const minute of own) owner.set(minute, period.windows[0]?.value);
    return loses ? [index] : [];
  });
}
