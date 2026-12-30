/** Names of the sources for the pages outside the settings, without the rest of the catalog. */
import { useI18n } from "vue-i18n";
import file from "./catalog/providers.json";

const providers: Readonly<
  Record<string, { label: { en: string; de: string }; area: string } | undefined>
> = file.providers;

export function useProviders() {
  const { t, te, locale } = useI18n();
  /** The name of a source. A source that nobody described yet keeps its id. */
  const nameOf = (id: string): string =>
    providers[id]?.label[locale.value === "de" ? "de" : "en"] ?? id;
  /** What the source forecasts. */
  const areaOf = (id: string): string | null => {
    const key = "ui.area_" + providers[id]?.area;
    return te(key) ? t(key) : null;
  };
  /** Sources of different areas can share a name, as those for own data do. */
  const fullName = (id: string): string => {
    const area = areaOf(id);
    return area ? `${nameOf(id)} (${area})` : nameOf(id);
  };
  return { nameOf, areaOf, fullName };
}
