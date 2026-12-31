/** Time and value scales for the overview and full forecast. */
import { Array as Arr } from "effect";
import type { Slot } from "@/domain";

export const metrics = {
  power: ["solar", "load"],
  prices: ["price", "tariff"],
  soc: ["soc"],
  grid: ["import", "export"],
  money: ["cost", "revenue"],
} as const;
export type Metric = keyof typeof metrics;
export type Channel = (typeof metrics)[Metric][number];
export const colors: Record<Channel, string> = {
  solar: "var(--sun-line)",
  load: "var(--usage)",
  price: "var(--tariff)",
  tariff: "var(--success)",
  soc: "var(--mode-charge)",
  import: "var(--usage)",
  export: "var(--success)",
  cost: "var(--tariff)",
  revenue: "var(--success)",
};
/** Select a channel, displaying import and export as separate positive powers. */
export function value(s: Slot, k: Channel) {
  if (k === "import" || k === "export")
    return s.grid == null ? null : Math.max(0, k === "import" ? s.grid : -s.grid);
  return s[k];
}
/** Identify the provenance of the selected value, including data gaps. */
export function origin(s: Slot, k: Channel) {
  if (value(s, k) == null) return "noData";
  if (k === "import" || k === "export") return s.sources.grid ?? "planned";
  if (k === "price" || k === "tariff") return "forecast";
  if (k === "cost" || k === "revenue") return "planned";
  return s.sources[k] ?? "planned";
}
/** The fewest round steps that hold both values: three to five, so the values fill the height. */
export function niceScale(bottom: number, top: number) {
  const peak = top > bottom ? top : bottom + 1;
  const magnitude = 10 ** Math.floor(Math.log10((peak - bottom) / 5));
  const scales = [1, 2, 2.5, 5, 10, 20].map((n) => {
    const step = n * magnitude;
    const low = Math.floor(bottom / step + 1e-9);
    return { step, low, count: Math.ceil(peak / step - 1e-9) - low };
  });
  const { step, low, count } = scales.find((scale) => scale.count <= 5) ?? scales.at(-1)!;
  const ticks = Arr.range(low, low + count).map((n) => n * step);
  return { low: low * step, high: (low + count) * step, step, ticks };
}
/** Map slots to percentage coordinates, breaking the steps at gaps and changes of source. */
export function chart(slots: readonly Slot[], metric: Metric) {
  const keys: readonly Channel[] = metrics[metric];
  const start = slots[0]?.start ?? 0;
  const end = slots.at(-1)?.end ?? start + 1;
  const x = (ms: number) => (100 * (ms - start)) / Math.max(1, end - start);
  const values = Arr.flatMap(slots, (s) => keys.map((k) => value(s, k))).filter(
    (v): v is number => v != null,
  );
  const top = metric === "soc" ? 100 : values.reduce((max, n) => Math.max(max, n), 0);
  const bottom = values.reduce((min, n) => Math.min(min, n), 0);
  const { low, high, step, ticks } = niceScale(bottom, top);
  const y = (n: number) => (100 * (high - n)) / (high - low);
  const series = keys.map((key) => {
    const segments: { line: string; area: string; source: string }[] = [];
    let previous: number | undefined;
    for (const slot of slots) {
      const n = value(slot, key);
      if (n == null) continue;
      const source = origin(slot, key);
      const left = x(slot.start),
        right = x(slot.end),
        height = y(n);
      const last = segments.at(-1);
      if (!last || previous !== slot.start || source !== last.source) {
        segments.push({
          line: "M" + left + " " + height + "H" + right,
          area: "M" + left + " " + y(0) + "V" + height + "H" + right,
          source,
        });
      } else {
        const edge = "V" + height;
        last.line += edge + "H" + right;
        last.area += edge + "H" + right;
      }
      previous = slot.end;
    }
    return { key, segments: segments.map((s) => ({ ...s, area: s.area + "V" + y(0) + "Z" })) };
  });
  function indexAt(at: number) {
    const index = slots.findIndex((slot) => at < slot.end);
    return index === -1 ? Math.max(0, slots.length - 1) : index;
  }
  return {
    x,
    y,
    start,
    end,
    series,
    ticks,
    step,
    empty: !values.length,
    slots,
    metric,
    keys,
    indexAt,
  };
}
