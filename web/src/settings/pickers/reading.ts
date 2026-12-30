/** Say the present value of an entity and how old it is. */
import { useI18n } from "vue-i18n";
import type { HomeAssistantEntity } from "@/api";
import { isSilent, numberOf } from "../home";

const steps = [
  ["day", 86_400_000],
  ["hour", 3_600_000],
  ["minute", 60_000],
] as const;

export function useReading() {
  const { t, te, locale } = useI18n();

  /** The value with its unit: "8.9 %". */
  function value(entity: HomeAssistantEntity): string {
    if (isSilent(entity)) return t("settings.picker.state.unavailable");
    const number = numberOf(entity);
    if (number === null) {
      const word = `settings.picker.state.${entity.state}`;
      return /^\w+$/.test(entity.state) && te(word) ? t(word) : entity.state;
    }
    // A meter total with a comma for thousands is easy to misread, but not the time of a start.
    const text = number.toLocaleString(locale.value, {
      maximumFractionDigits: 2,
      useGrouping: entity.unit !== null,
    });
    return entity.unit ? `${text} ${entity.unit}` : text;
  }

  /** The time since the last change: "2 min. ago". */
  function age(entity: HomeAssistantEntity, now: number): string | undefined {
    const at = entity.changed === null ? Number.NaN : Date.parse(entity.changed);
    if (Number.isNaN(at)) return undefined;
    const passed = now - at;
    const [unit, length] = steps.find(([, size]) => passed >= size) ?? [];
    if (!unit) return t("settings.picker.now");
    return new Intl.RelativeTimeFormat(locale.value, { style: "short" }).format(
      -Math.floor(passed / length!),
      unit,
    );
  }
  return { value, age };
}
