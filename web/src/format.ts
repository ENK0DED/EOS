/** Display home-local dates and amounts using the selected UI language. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useHome } from "@/state";
import currencies from "./currencies.json";

/** Build reusable formatters for one locale and installation time zone. */
export function formats(locale: string, timeZone: string, minor = false) {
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
  const zonedTime = dateTime({ ...clock, timeZoneName: "shortOffset" });
  return {
    currency,
    priceUnit,
    priceTick: (n: number) => number(n * factor, factor > 1 ? 2 : 3),
    price: (n: number | null | undefined) =>
      n == null ? "–" : number(n * factor, factor > 1 ? 2 : 4) + " " + priceUnit,
    num: (value: number | null | undefined, digits = 2) => number(value, digits),
    money: (value: number | null | undefined, digits = 2) => number(value, digits, currency),
    shortDate: dateTime({ month: "short", day: "numeric" }),
    date: dateTime({ weekday: "long", day: "numeric", month: "long" }),
    time,
    /** The time, with its offset in the hour that repeats at the end of summer time. */
    exactTime: (ms: number) =>
      [-1, 1].some((step) => time(ms) === time(ms + step * 3_600_000)) ? zonedTime(ms) : time(ms),
    stamp: dateTime({ ...clock, day: "numeric", month: "short", timeZoneName: "shortOffset" }),
    fullStamp: dateTime({
      ...clock,
      day: "numeric",
      month: "short",
      year: "numeric",
      timeZoneName: "shortOffset",
    }),
    day: dateTime({ year: "numeric", month: "numeric", day: "numeric" }),
  };
}
/** Keep formatters in sync with language and home configuration changes. */
export function useFormat() {
  const { locale } = useI18n();
  const { timezone, config } = useHome();
  const f = computed(() =>
    formats(locale.value, timezone.value, config.value?.eosdash?.plan?.price_minor_unit ?? false),
  );
  return {
    price: (n: number | null | undefined) => f.value.price(n),
    priceTick: (n: number) => f.value.priceTick(n),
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
    stamp: (ms: number) => f.value.stamp(ms),
    fullStamp: (ms: number) => f.value.fullStamp(ms),
    day: (ms: number) => f.value.day(ms),
  };
}
