/** The name of a setting with the entry it belongs to. */
import { useI18n } from "vue-i18n";
import { useCatalog } from "./catalog";
import { nodeAt, type Path } from "./schema";

/** Return the label of a configuration path: its field, after the entry the field belongs to. */
export function usePathLabel() {
  const { t } = useI18n();
  const { labelOf } = useCatalog();
  return (path: Path): string => {
    let [entry, field] = ["", ""];
    path.forEach((key, index) => {
      const parent = nodeAt(path.slice(0, index));
      if (parent?.props && Object.hasOwn(parent.props, key)) {
        field = labelOf(path.slice(0, index + 1));
      } else {
        entry = parent?.items ? t("settings.entry.item", { n: Number(key) + 1 }) : key;
        field = "";
      }
    });
    return [entry, field].filter(Boolean).join(": ");
  };
}
