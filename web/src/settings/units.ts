/** Show stored values in the units of daily life: kW for W, percent for factors, cents for euros. */
import type { Entry } from "./catalog";
import type { SchemaNode } from "./schema";

export interface Unit {
  /** Shown value = stored value × factor. */
  factor: number;
  unit: string;
  digits: number;
}

const plain: Unit = { factor: 1, unit: "", digits: 6 };

/** Below 1000 W or Wh the small unit reads better: 50 W, not 0.05 kW. */
const small = (reference: unknown): boolean =>
  typeof reference === "number" && reference > 0 && reference < 1000;

/**
 * The unit of a setting.
 *
 * @param reference - The stored value or the default. It has to stay the same while somebody types.
 * @param currency - ISO code of the currency of the home, see `useCurrency`.
 */
export function unitOf(
  entry: Pick<Entry, "input" | "unit">,
  node: Pick<SchemaNode, "max" | "xmax">,
  reference: unknown,
  currency: string,
): Unit {
  const kind = entry.input?.split(":")[0];
  switch (kind) {
    case "power":
      return small(reference)
        ? { factor: 1, unit: "W", digits: 3 }
        : { factor: 1e-3, unit: "kW", digits: 6 };
    case "energy":
      return small(reference)
        ? { factor: 1, unit: "Wh", digits: 3 }
        : { factor: 1e-3, unit: "kWh", digits: 6 };
    case "percent":
      return {
        factor: entry.input?.endsWith(":share") || (node.max ?? node.xmax ?? 100) <= 1 ? 100 : 1,
        unit: "%",
        digits: 4,
      };
    case "price":
      return currency === "EUR"
        ? { factor: 100, unit: "ct/kWh", digits: 4 }
        : { factor: 1, unit: `${currency}/kWh`, digits: 6 };
    case "temperature":
      return { factor: 1, unit: "°C", digits: 3 };
    case "tilt":
    case "compass":
      return { factor: 1, unit: "°", digits: 2 };
    default:
      return { ...plain, unit: entry.unit ?? "" };
  }
}

/**
 * The text with the decimal separator of the language, if the one of another language stands alone.
 * Shown numbers have no thousands separators, so nobody means one with it.
 */
export function withOwnSeparator(text: string, locale: string): string {
  const own = (1.5).toLocaleString(locale).charAt(1);
  const other = own === "," ? "." : ",";
  return text.includes(own) || text.split(other).length !== 2 ? text : text.replace(other, own);
}

/** Remove the noise of a multiplication: 0.07200000000000001 becomes 0.072. */
const clean = (value: number): number => Number(value.toPrecision(12));

export const toShown = (value: number, { factor }: Unit): number => clean(value * factor);
/** Three decimals, or three digits of a smaller number, for tables with little room. */
export const shortened = (value: number): number =>
  Math.abs(value) < 0.1 ? Number(value.toPrecision(3)) : Math.round(value * 1000) / 1000;
export const toStored = (value: number, { factor }: Unit): number => clean(value / factor);

export type DurationUnit = "s" | "min" | "h" | "days";
const seconds: Record<DurationUnit, number> = { s: 1, min: 60, h: 3600, days: 86_400 };

/** The largest unit that shows the duration as a whole number. */
export function durationParts(value: number, stored: DurationUnit) {
  const total = value * seconds[stored];
  const unit =
    (["days", "h", "min"] as const).find(
      (candidate) =>
        total !== 0 &&
        total % seconds[candidate] === 0 &&
        // One day of hours is clearer as "24 hours".
        (candidate !== "days" || total >= 2 * seconds.days),
    ) ?? (total === 0 ? stored : "s");
  return { amount: clean(total / seconds[unit]), unit };
}

export const durationValue = (amount: number, unit: DurationUnit, stored: DurationUnit): number =>
  clean((amount * seconds[unit]) / seconds[stored]);

export const durationUnit = (entry: Pick<Entry, "input">): DurationUnit | null => {
  const [kind, unit] = entry.input?.split(":") ?? [];
  return kind === "duration" && unit !== undefined && unit in seconds
    ? (unit as DurationUnit)
    : null;
};
