/** The name of a setting with the entry it belongs to. */
import { useI18n } from "vue-i18n";
import { useCatalog } from "./catalog";
import { getAt } from "./draft";
import { kindOfGroup, useNames } from "./entries";
import { nodeAt, type Path } from "./schema";
import { useSideName } from "./summaries";

/**
 * Return the label of a configuration path: its field, after the entry the field belongs to.
 *
 * @param draft - The settings that name the devices, rooms and roof sides.
 */
export function usePathLabel(draft: () => unknown) {
  const { t } = useI18n();
  const { labelOf } = useCatalog();
  const { nameOf } = useNames(draft);
  const sideName = useSideName();
  return (path: Path): string => {
    let [entry, field] = ["", ""];
    path.forEach((key, index) => {
      const parent = nodeAt(path.slice(0, index));
      if (parent?.props && Object.hasOwn(parent.props, key)) {
        field = labelOf(path.slice(0, index + 1));
      } else {
        const at = path.slice(0, index + 1);
        if (kindOfGroup(at.slice(0, -1))) entry = nameOf(at);
        else if (at[1] === "planes") entry = sideName(getAt(draft(), at), Number(key));
        else entry = parent?.items ? t("settings.entry.item", { n: Number(key) + 1 }) : key;
        field = "";
      }
    });
    return [entry, field].filter(Boolean).join(": ");
  };
}
