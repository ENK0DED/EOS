/** Say prices, roof sides and named devices in a few words. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { entryAt, providers } from "./catalog";
import { useSettings } from "./context";
import { getAt, isObject, pathText } from "./draft";
import { kindOfGroup, useNames } from "./entries";
import { nodeAt, type Path } from "./schema";
import {
  allDayValue,
  directionOf,
  hasNoPanels,
  hoursWithoutPanels,
  readableSource,
  totalPower,
  valuesOfDay,
} from "./sources";
import { toShown, unitOf } from "./units";

/** The name of a roof side: its own, else where it faces, else its number. */
export function useSideName() {
  const { t } = useI18n();
  return (side: unknown, index: number): string => {
    const name = getAt(side, ["name"]);
    if (typeof name === "string" && name.trim()) return name;
    const azimuth = getAt(side, ["surface_azimuth"]);
    if (typeof azimuth !== "number") return t("settings.source.roof.side", { n: index + 1 });
    const direction = t(`settings.source.roof.direction.${directionOf(azimuth)}`);
    return t("settings.source.roof.facing", { direction });
  };
}

/** A short description of a value the plain rules would only count, undefined for all others. */
export function useSummaries() {
  const { t, locale } = useI18n();
  const { draft } = useSettings();
  const { nameOf, deviceName } = useNames(() => draft.value);
  const number = (value: number) =>
    value.toLocaleString(locale.value, { maximumFractionDigits: 4 });

  function tariff(path: Path, windows: readonly unknown[]): string | undefined {
    const at = [...path, "0", "value"];
    const values = valuesOfDay(windows);
    if (!values) return undefined;
    const unit = unitOf(entryAt(at), nodeAt(at) ?? {}, values[0]);
    const [low, high] = [Math.min(...values), Math.max(...values)].map((value) =>
      number(toShown(value, unit)),
    ) as [string, string];
    const value = low === high ? low : t("settings.source.range", { from: low, to: high });
    const always = typeof allDayValue(windows) === "number";
    return t(`settings.source.tariff.${always ? "always" : "periods"}`, {
      value: `${value} ${unit.unit}`,
    });
  }
  function reference(path: Path, id: unknown): string | undefined {
    const { input } = entryAt(path);
    if (typeof id !== "string" || id === "") return undefined;
    if (input === "device") return deviceName(id);
    if (input !== "zone") return undefined;
    const rooms = path[0] === "devices" || path[1] === "tracking";
    return nameOf([rooms ? "thermal" : "presence", "zones", id]);
  }

  return (path: Path, value: unknown): string | undefined => {
    const text = pathText(path);
    if (text === "pvforecast/provider" && value === "PVForecastImport" && hasNoPanels(draft.value))
      return t("settings.source.panels.none");
    if (text === "pvforecast/pvforecastimport/import_json" && hasNoPanels(draft.value)) {
      const hours = hoursWithoutPanels({
        pvforecast: { provider: "PVForecastImport", pvforecastimport: { import_json: value } },
      });
      if (hours !== null) return t("settings.source.panels.zeros", { n: hours });
    }
    if (path.at(-1) === "provider" && typeof value === "string" && value && !providers[value])
      return readableSource(value);
    if (Array.isArray(value) && value.length > 0) {
      if (entryAt(path).input === "tariff") return tariff(path, value);
      if (text === "pvforecast/planes") {
        const sides = t("settings.source.roof.sides", { n: value.length }, value.length);
        const power = totalPower(value);
        return power ? `${sides}, ${number(power)} kWp` : sides;
      }
      const names = value.map((item, index) => reference([...path, String(index)], item));
      return names.length <= 3 && names.every(Boolean) ? names.join(", ") : undefined;
    }
    if (kindOfGroup(path) && isObject(value)) {
      const ids = Object.keys(value);
      return ids.length > 0 && ids.length <= 3
        ? ids.map((id) => nameOf([...path, id])).join(", ")
        : undefined;
    }
    return reference(path, value);
  };
}

/** What a setting changes elsewhere on the pages, for a remark beside it. */
export function useRemark(path: () => Path) {
  const { t } = useI18n();
  const { draft } = useSettings();
  return computed(() =>
    pathText(path()) === "prediction/hours" && hasNoPanels(draft.value)
      ? t("settings.source.panels.hours")
      : undefined,
  );
}
