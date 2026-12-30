/** Say the value of a setting in a few plain words. */
import { useI18n } from "vue-i18n";
import { entryAt, useCatalog } from "./catalog";
import { useCurrency, useHomeZone } from "./context";
import { useWords } from "./controls/words";
import { usePickerWords } from "./pickers/words";
import { isMasked, isSecretKey } from "./secrets";
import { kindOf, nodeAt, resolve, type Path } from "./schema";
import { useSummaries } from "./summaries";
import { durationParts, durationUnit, toShown, unitOf } from "./units";

export function useDescribe() {
  const { t, locale } = useI18n();
  const { optionOf } = useCatalog();
  const summary = useSummaries();
  const words = useWords();
  const picked = usePickerWords();
  const currency = useCurrency();
  const zone = useHomeZone();
  const number = (value: number, digits = 4) =>
    value.toLocaleString(locale.value, { maximumFractionDigits: digits });

  function scalar(path: Path, value: unknown): string {
    const node = resolve(nodeAt(path) ?? {});
    const entry = entryAt(path);
    if (typeof value === "boolean") return t(`settings.page.${value ? "on" : "off"}`);
    const option = optionOf(path, String(value));
    if (option.label !== String(value) || entry.options?.[String(value)]) return option.label;
    if (typeof value === "number") {
      const stored = durationUnit(entry);
      if (stored) {
        const { amount, unit } = durationParts(value, stored);
        return t(`settings.page.duration.${unit}`, { n: number(amount) }, amount === 1 ? 1 : 2);
      }
      const unit = unitOf(entry, node, value, currency.value);
      return [number(toShown(value, unit), unit.digits), unit.unit].filter(Boolean).join(" ");
    }
    const text = String(value);
    if (
      (entry.input === "datetime" || node.format === "date-time") &&
      !Number.isNaN(Date.parse(text))
    )
      return new Date(text).toLocaleString(locale.value, {
        dateStyle: "medium",
        timeStyle: "short",
        timeZone: zone.value,
      });
    return text;
  }

  /**
   * The value in words. Long lists are counted, not printed.
   *
   * @param path - The setting, also when the value is only its default or recommendation.
   */
  return (path: Path, value: unknown): string => {
    const choice = picked.describe(path, value);
    if (choice !== undefined) return choice;
    const key = path.at(-1) ?? "";
    if (value === null || value === undefined || value === "") return t("settings.unset");
    if (isSecretKey(key))
      return t(isMasked(key, value) ? "settings.secret.stored" : "settings.page.newSecret");
    const said = summary(path, value) ?? words.describe(path, value);
    if (said !== undefined) return said;
    if (Array.isArray(value)) {
      if (value.length === 0) return t("settings.none");
      const simple = value.every((item) => typeof item !== "object");
      if (!simple || value.length > 3) return t("settings.page.entries", { n: value.length });
      return value.map((item, index) => scalar([...path, String(index)], item)).join(", ");
    }
    if (typeof value === "object") {
      if (kindOf(nodeAt(path) ?? {}) !== "map") return t("settings.page.setUp");
      const count = Object.keys(value).length;
      return count === 0 ? t("settings.none") : t("settings.page.entries", { n: count });
    }
    return scalar(path, value);
  };
}
