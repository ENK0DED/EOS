/** Render a settings component on settings of its own, for tests. */
import { computed, createSSRApp, h, ref, shallowRef } from "vue";
import { renderToString } from "vue/server-renderer";
import { createI18n } from "vue-i18n";
import { provideSettings } from "./context";
import { setAt } from "./draft";
import { createJsonDrafts } from "./editor";
import { settingsMessages } from "./messages";

export interface TestPage {
  base?: unknown;
  /** Edits that are not saved yet, by path text. */
  edits?: Readonly<Record<string, unknown>>;
  errors?: Readonly<Record<string, string>>;
  /** The setting a link leads to. Its row is open. */
  target?: string;
  locale?: "en" | "de";
}

/** The HTML of a component, and the settings after its updates. */
export async function renderSetting(
  component: object,
  props: Record<string, unknown>,
  { base = {}, edits = {}, errors = {}, target = "", locale = "en" }: TestPage = {},
): Promise<string> {
  const draft = shallowRef(
    Object.entries(edits).reduce(
      (value, [path, next]) => setAt(value, path.split("/"), next),
      base,
    ),
  );
  const app = createSSRApp({
    setup() {
      provideSettings({
        draft,
        base: ref(base),
        errors: computed(() => errors),
        disabled: ref(false),
        target: ref(target),
        jsonDrafts: createJsonDrafts(),
        remove: () => undefined,
        update: (path, value) => (draft.value = setAt(draft.value, path, value)),
      });
      return () => h(component, props);
    },
  });
  app.use(
    createI18n({
      legacy: false,
      locale,
      messages: { en: { settings: settingsMessages.en }, de: { settings: settingsMessages.de } },
    }),
  );
  return renderToString(app);
}
