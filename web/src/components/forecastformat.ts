import { useI18n } from "vue-i18n";
import { useFormat } from "@/format";
import type { Slot } from "@/domain";
import { value, type Channel } from "./chart";

/** Shared labels and values for the legend, slider and interval table. */
export function useForecastFormat() {
  const { t } = useI18n();
  const { price, money, num, stamp } = useFormat();
  const channelLabel = (k: Channel) => t("ui." + (k === "load" ? "consumption" : k));

  function text(s: Slot, k: Channel) {
    const n = value(s, k);
    if (n == null) return "–";
    if (k === "price" || k === "tariff") return price(n);
    if (k === "cost" || k === "revenue") return money(n, 3);
    return k === "soc" ? num(n, 1) + " %" : num(n) + " kW";
  }

  return { text, channelLabel, stamp };
}
