/** The labels of settings in the language of the page. */
import { useI18n } from "vue-i18n";
import { fieldLabelsDe } from "./fieldlabels";
import { titleOf, type SchemaNode } from "./schema";

/** Return the label of a setting by its name, from the schema when no page has its own. */
export function useFieldLabels() {
  const { t, te, locale } = useI18n();
  return (name: string, node?: SchemaNode): string => {
    if (te(`settings.field.${name}`)) return t(`settings.field.${name}`);
    const german = locale.value === "de" ? fieldLabelsDe[name] : undefined;
    return german ?? titleOf(name, node);
  };
}
