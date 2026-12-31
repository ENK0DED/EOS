/** Display home-local dates and amounts using the selected UI language. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useHome } from "@/state";
import currencies from "./currencies.json";

/** The fewest decimals that write every multiple of a step in full, at most four. */
function decimals(step: number): number {
  const digits = [0, 1, 2, 3].find(
    (n) => Math.abs(step * 10 ** n - Math.round(step * 10 ** n)) < 1e-6,
  );
  return digits ?? 4;
}

/**
 * Build reusable formatters for one locale and installation time zone. `ownZone` is the zone of
 * the browser, unless given.
 */
export function formats(locale: string, timeZone: string, minor = false, ownZone?: string) {
  const currency: string | undefined = currencies[timeZone as keyof typeof currencies];
  // Match EOSdash's plan setting, including currencies without a minor unit.
  const digits = currency
    ? (new Intl.NumberFormat(locale, { style: "currency", currency }).resolvedOptions()
        .maximumFractionDigits ?? 0)
    : 0;
  const factor = minor ? 10 ** digits : 1;
  const symbols: Record<string, string> = { EUR: "ct", CHF: "Rp.", USD: "¢", GBP: "p" };
  const priceUnit =
    (currency && factor > 1
      ? (symbols[currency] ?? "1/" + factor + " " + currency)
      : (currency ?? "¤")) + "/kWh";
  const dateTime = (options: Intl.DateTimeFormatOptions) => {
    const format = new Intl.DateTimeFormat(locale, { timeZone, ...options });
    return (ms: number) => (Number.isFinite(ms) ? format.format(ms) : "–");
  };
  const cache = new Map<string, Intl.NumberFormat>();
  const number = (value: number | null | undefined, digits: number, code?: string) => {
    if (value == null || !Number.isFinite(value)) return "–";
    const key = (code ?? "") + digits;
    if (!cache.has(key))
      cache.set(
        key,
        new Intl.NumberFormat(locale, {
          minimumFractionDigits: digits,
          maximumFractionDigits: digits,
          ...(code ? { style: "currency", currency: code } : {}),
        }),
      );
    return cache.get(key)!.format(value);
  };
  const clock = { hour: "2-digit", minute: "2-digit", hourCycle: "h23" } as const;
  const time = dateTime(clock);
  const withOffset = { ...clock, timeZoneName: "shortOffset" } as const;
  const zonedTime = dateTime(withOffset);
  const ownTime = new Intl.DateTimeFormat(locale, { timeZone: ownZone, ...withOffset });
  /** Clocks go back by an hour, on Lord Howe Island by half of one, at Troll by two. */
  const repeated = (ms: number) =>
    [-4, -2, -1, 1, 2, 4].some((step) => time(ms) === time(ms + step * 1_800_000));
  /** The offset of the home helps only where the time alone could be read wrongly. */
  const ambiguous = (ms: number) =>
    Number.isFinite(ms) && (repeated(ms) || zonedTime(ms) !== ownTime.format(ms));
  /** Formats with these options, and with the offset where the time needs it. */
  const clear = (options: Intl.DateTimeFormatOptions) => {
    const plain = dateTime({ ...options, ...clock });
    const zoned = dateTime({ ...options, ...withOffset });
    return (ms: number) => (ambiguous(ms) ? zoned(ms) : plain(ms));
  };
  const day = dateTime({ year: "numeric", month: "numeric", day: "numeric" });
  const clearTime = clear({});
  const clearDate = clear({ day: "numeric", month: "short" });
  /** A mark of an axis whose marks are `step` apart. */
  const tick = (n: number, step: number) =>
    Math.abs(n) < step / 1e6 ? "0" : number(n, decimals(step));
  return {
    currency,
    priceUnit,
    tick,
    priceTick: (n: number, step: number) => tick(n * factor, step * factor),
    price: (n: number | null | undefined) =>
      n == null ? "–" : number(n * factor, factor > 1 ? 2 : 4) + " " + priceUnit,
    num: (value: number | null | undefined, digits = 2) => number(value, digits),
    money: (value: number | null | undefined, digits = 2) => number(value, digits, currency),
    shortDate: dateTime({ month: "short", day: "numeric" }),
    date: dateTime({ weekday: "long", day: "numeric", month: "long" }),
    time,
    /** The time, with its offset in the hour that repeats at the end of summer time. */
    exactTime: (ms: number) => (repeated(ms) ? zonedTime(ms) : time(ms)),
    /** The time, with its date unless that is `today`, a result of `day`. */
    stamp: (ms: number, today?: string) =>
      today !== undefined && day(ms) === today ? clearTime(ms) : clearDate(ms),
    fullStamp: clear({ day: "numeric", month: "short", year: "numeric" }),
    /** To the second, for data that is about to be written. */
    exactStamp: clear({ day: "numeric", month: "short", year: "numeric", second: "2-digit" }),
    day,
    /**
     * The end of a period after its start. It has a date only where the time alone would mean the
     * wrong day: 23 hours can also end at the same time of the next day, when the clocks change.
     */
    endTime: (start: number, end: number) =>
      end - start >= 86_400_000 || (day(end) !== day(start) && time(end) >= time(start))
        ? clearDate(end)
        : time(end),
  };
}
/** Keep formatters in sync with language and home configuration changes. */
export function useFormat() {
  const { locale } = useI18n();
  const { timezone, config, now } = useHome();
  const f = computed(() =>
    formats(locale.value, timezone.value, config.value?.eosdash?.plan?.price_minor_unit ?? false),
  );
  const today = computed(() => f.value.day(now.value));
  return {
    price: (n: number | null | undefined) => f.value.price(n),
    tick: (n: number, step: number) => f.value.tick(n, step),
    priceTick: (n: number, step: number) => f.value.priceTick(n, step),
    priceUnit: computed(() => f.value.priceUnit),
    currency: computed(() => f.value.currency),
    num: (n: number | null | undefined, digits?: number) => f.value.num(n, digits),
    power: (kw: number | null) =>
      kw === null ? "–" : `${f.value.num(kw, Math.abs(kw) < 10 ? 2 : 1)} kW`,
    money: (n: number | null | undefined, digits?: number) => f.value.money(n, digits),
    shortDate: (ms: number) => f.value.shortDate(ms),
    date: (ms: number) => f.value.date(ms),
    time: (ms: number) => f.value.time(ms),
    exactTime: (ms: number) => f.value.exactTime(ms),
    stamp: (ms: number) => f.value.stamp(ms, today.value),
    endTime: (start: number, end: number) => f.value.endTime(start, end),
    fullStamp: (ms: number) => f.value.fullStamp(ms),
    exactStamp: (ms: number) => f.value.exactStamp(ms),
    day: (ms: number) => f.value.day(ms),
  };
}
