/** The name of a setting with the entry it belongs to. */
import { useI18n } from "vue-i18n";
import { entryAt, useCatalog } from "./catalog";
import { getAt } from "./draft";
import { kindOfGroup, useNames } from "./entries";
import { nodeAt, type Path } from "./schema";
import { useSideName } from "./summaries";

/** The names of a configuration path, one step at a time. */
export function useStepName(draft: () => unknown) {
  const { t } = useI18n();
  const { labelOf } = useCatalog();
  const { nameOf } = useNames(draft);
  const sideName = useSideName();
  /** The label of a field, or the name of a device, room, roof side or numbered entry. */
  return (path: Path): { name: string; field: boolean } => {
    const parent = nodeAt(path.slice(0, -1));
    const key = path.at(-1)!;
    if (parent?.props && Object.hasOwn(parent.props, key))
      return { name: labelOf(path), field: true };
    if (kindOfGroup(path.slice(0, -1))) return { name: nameOf(path), field: false };
    if (path[1] === "planes" && path.length === 3)
      return { name: sideName(getAt(draft(), path), Number(key)), field: false };
    // The settings of a value of several kinds.
    if (parent && !parent.items && !parent.map && !parent.tuple && entryAt(path).label)
      return { name: labelOf(path), field: true };
    return {
      name: parent?.items ? t("settings.entry.item", { n: Number(key) + 1 }) : key,
      field: false,
    };
  };
}

/**
 * Return the label of a configuration path: its field, after the entry the field belongs to. An
 * entry without a name of its own follows the setting that lists it.
 *
 * @param draft - The settings that name the devices, rooms and roof sides.
 */
export function usePathLabel(draft: () => unknown) {
  const stepName = useStepName(draft);
  return (path: Path): string => {
    let [entries, field] = [[] as string[], ""];
    path.forEach((_, index) => {
      const at = path.slice(0, index + 1);
      const step = stepName(at);
      if (step.field) field = step.name;
      else if (kindOfGroup(at.slice(0, -1)) || (at[1] === "planes" && at.length === 3))
        [entries, field] = [[step.name], ""];
      else [entries, field] = [[...entries, field, step.name], ""];
    });
    return [...entries, field].filter(Boolean).join(": ");
  };
}
