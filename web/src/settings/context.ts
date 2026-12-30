/** What the settings pages share with every row and control below them. */
import { computed, inject, provide, type InjectionKey, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { advice, defaultOf, entryAt, useCatalog } from "./catalog";
import type { createJsonDrafts } from "./editor";
import { followUps } from "./sources";
import { deepEqual, getAt, pathText, touches } from "./draft";
import { isMissing } from "./rows";
import { check, kindOf, nodeAt, problemsOf, resolve, schema, type Path } from "./schema";
import { unitOf } from "./units";

export interface SettingsContext {
  /** The settings with all open edits. */
  draft: Readonly<Ref<unknown>>;
  /** The settings in effect. */
  base: Readonly<Ref<unknown>>;
  /** Refusals of the server by path text. */
  errors: Readonly<Ref<Readonly<Record<string, string>>>>;
  disabled: Readonly<Ref<boolean>>;
  /** The path text of a link to a setting. The way to it opens by itself. */
  target: Readonly<Ref<string>>;
  jsonDrafts: ReturnType<typeof createJsonDrafts>;
  update: (path: Path, value: unknown) => void;
}
export const settingsKey: InjectionKey<SettingsContext> = Symbol("settings");
/** Share the settings. Edits that belong to another one are made together with it. */
export const provideSettings = (context: SettingsContext) =>
  provide(settingsKey, {
    ...context,
    update(path, value) {
      const further = followUps(context.draft.value, context.base.value, path, value);
      context.update(path, value);
      for (const [also, next] of further) context.update(also, next);
    },
  });
export function useSettings(): SettingsContext {
  const context = inject(settingsKey, null);
  if (!context) throw new Error("A setting needs a settings page around it.");
  return context;
}

/** The time zone of the home, in which times without one are meant. */
export function useHomeZone() {
  const context = inject(settingsKey, null);
  return computed(() => {
    const [own, found] = ["timezone_override", "timezone"].map((key) =>
      getAt(context?.draft.value, ["general", key]),
    );
    return (typeof own === "string" && own) || (typeof found === "string" && found) || "UTC";
  });
}

/** Whether a link leads to the path or below it. */
export const leadsTo = (target: string, path: Path): boolean => {
  const text = pathText(path);
  return target === text || target.startsWith(`${text}/`);
};

/** Everything a row or control needs to know about one setting. */
export function useSetting(path: () => Path) {
  const context = useSettings();
  const { t } = useI18n();
  const { text, labelOf } = useCatalog();
  const node = computed(() => resolve(nodeAt(path()) ?? {}));
  const entry = computed(() => entryAt(path()));
  const kind = computed(() => kindOf(node.value));
  const value = computed(() => getAt(context.draft.value, path()));
  const base = computed(() => getAt(context.base.value, path()));
  const invalid = computed(() =>
    context.jsonDrafts.entries().some((field) => touches(field, path())),
  );
  const changed = computed(() => invalid.value || !deepEqual(value.value, base.value));
  const nested = computed(() => ["object", "map", "list", "json"].includes(kind.value));
  const missing = computed(() =>
    isMissing({ path: path(), entry: entry.value }, context.draft.value),
  );
  const error = computed(() => {
    const refused = context.errors.value[pathText(path())];
    if (refused) return refused;
    if (!changed.value) return undefined;
    const problem = check(node.value, value.value, schema, path().at(-1));
    return problem ? t(`settings.problem.${problem.code}`, problem) : undefined;
  });
  /** Whether a setting below this one is refused or not valid. */
  const errorBelow = computed(
    () =>
      nested.value &&
      (Object.keys(context.errors.value).some((key) => leadsTo(key, path())) ||
        (changed.value && problemsOf(node.value, value.value, path()).length > 0)),
  );
  return {
    node,
    entry,
    kind,
    value,
    base,
    changed,
    error,
    errorBelow,
    id: computed(() => pathText(path())),
    label: computed(() => labelOf(path())),
    help: computed(() => text(entry.value.help)),
    disabled: context.disabled,
    missing,
    /** What applies without a value. A needed setting has nothing to fall back on. */
    fallback: computed(() => (missing.value ? null : defaultOf(path()))),
    unit: computed(() =>
      unitOf(entry.value, node.value, base.value ?? defaultOf(path()) ?? undefined),
    ),
    advice: computed(() => advice(path(), value.value)),
    set: (next: unknown) => context.update(path(), next),
  };
}
