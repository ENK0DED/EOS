/** The labels of settings in the language of the page. */
import { useI18n } from "vue-i18n";
import { fieldLabelsDe } from "./fieldlabels";
import { nodeAt, titleOf, type Path, type SchemaNode } from "./schema";

/** Return the label of a setting by its name, from the schema when no page has its own. */
export function useFieldLabels() {
  const { t, te, locale } = useI18n();
  return (name: string, node?: SchemaNode): string => {
    if (te(`settings.field.${name}`)) return t(`settings.field.${name}`);
    const german = locale.value === "de" ? fieldLabelsDe[name] : undefined;
    return german ?? titleOf(name, node);
  };
}

/** Return the label of a top-level part of the configuration. */
export function usePartLabel() {
  const { t, te } = useI18n();
  return (key: string): string =>
    te(`settings.part.${key}`) ? t(`settings.part.${key}`) : titleOf(key, undefined);
}

/** Return the label of a configuration path: its field, after the entry the field belongs to. */
export function usePathLabel() {
  const { t } = useI18n();
  const labelOf = useFieldLabels();
  return (path: Path): string => {
    let [entry, field] = ["", ""];
    path.forEach((key, index) => {
      const parent = nodeAt(path.slice(0, index));
      if (parent?.props && Object.hasOwn(parent.props, key)) {
        field = labelOf(key, nodeAt(path.slice(0, index + 1)));
      } else {
        entry = parent?.items ? t("settings.entry.item", { n: Number(key) + 1 }) : key;
        field = "";
      }
    });
    return [entry, field].filter(Boolean).join(": ");
  };
}
