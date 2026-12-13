import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useHome } from "@/state";
import currencies from "./currencies.json";

export function formats(locale: string, timeZone: string) {
  const currency: string | undefined = currencies[timeZone as keyof typeof currencies];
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
  return {
    num: (value: number | null | undefined, digits = 2) => number(value, digits),
    money: (value: number | null | undefined, digits = 2) => number(value, digits, currency),
    shortDate: dateTime({ month: "short", day: "numeric" }),
    date: dateTime({ weekday: "long", day: "numeric", month: "long" }),
    time: dateTime(clock),
    stamp: dateTime({ ...clock, day: "numeric", month: "short", timeZoneName: "shortOffset" }),
    day: dateTime({ year: "numeric", month: "numeric", day: "numeric" }),
  };
}
export function useFormat() {
  const { locale } = useI18n();
  const { timezone } = useHome();
  const f = computed(() => formats(locale.value, timezone.value));
  return {
    num: (n: number | null | undefined, digits?: number) => f.value.num(n, digits),
    money: (n: number | null | undefined, digits?: number) => f.value.money(n, digits),
    shortDate: (ms: number) => f.value.shortDate(ms),
    date: (ms: number) => f.value.date(ms),
    time: (ms: number) => f.value.time(ms),
    stamp: (ms: number) => f.value.stamp(ms),
    day: (ms: number) => f.value.day(ms),
  };
}
