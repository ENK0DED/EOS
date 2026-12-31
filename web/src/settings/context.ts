/** What the settings pages share with every row and control below them. */
import { computed, inject, provide, type InjectionKey, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { advice, defaultOf, entryAt, useCatalog } from "./catalog";
import type { createJsonDrafts } from "./editor";
import { followUps } from "./sources";
import { deepEqual, getAt, pathText, touches } from "./draft";
import { hasMissing, isMissing, isReplaced, profiled, profileOf } from "./rows";
import {
  check,
  kindOf,
  nodeAt,
  problemsOf,
  resolve,
  schema,
  type FieldProblem,
  type Path,
} from "./schema";
import { disorderedAround } from "./controls/order";
import { apartAround } from "./controls/together";
import { knownZone } from "./controls/moments";
import { useHomeAssistant } from "./home";
import { companionOf } from "./measurements";
import { durationParts, durationUnit, toShown, unitOf } from "./units";
import currencies from "@/currencies.json";

export interface SettingsContext {
  /** The settings with all open edits. */
  draft: Readonly<Ref<unknown>>;
  /** The settings in effect. */
  base: Readonly<Ref<unknown>>;
  /** Refusals of the server by path text. */
  errors: Readonly<Ref<Readonly<Record<string, string>>>>;
  disabled: Readonly<Ref<boolean>>;
  /** Goes before the ids of the rows where one page shows a setting several times. */
  scope?: string;
  /** The path text of a link to a setting. The way to it opens by itself. */
  target: Readonly<Ref<string>>;
  jsonDrafts: ReturnType<typeof createJsonDrafts>;
  update: (path: Path, value: unknown) => void;
  /** Remove a device, room or area with everything that uses it. */
  remove: (entry: Path) => void;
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
    // While somebody types a zone, it is not one yet.
    return knownZone(own) ?? knownZone(found) ?? "UTC";
  });
}

/** The currency of the home: that of its time zone, as everywhere in the dashboard. */
export function useCurrency() {
  const zone = useHomeZone();
  const { home } = useHomeAssistant();
  return computed(
    () =>
      (currencies as Readonly<Record<string, string>>)[zone.value] ?? home.value?.currency ?? "EUR",
  );
}

/** Whether a link leads to the path or below it. */
export const leadsTo = (target: string, path: Path): boolean => {
  const text = pathText(path);
  return target === text || target.startsWith(`${text}/`);
};

/** Whether a link leads to the row of a setting, also through one that its control shows too. */
export const leadsToRow = (target: string, path: Path): boolean => {
  const companion = companionOf(path);
  return leadsTo(target, path) || (companion !== undefined && leadsTo(target, companion));
};

/** The texts beside a setting that explain its field: of which setting, and their ids. */
const describedKey: InjectionKey<Readonly<Ref<{ id: string; by: string | undefined }>>> =
  Symbol("described");
/** Tell the control in this row which texts explain its field. Only shown ones have an id. */
export const provideDescription = (
  id: () => string,
  shown: () => { help: unknown; error: unknown },
) =>
  provide(
    describedKey,
    computed(() => {
      const { help, error } = shown();
      const by = [help && `help-${id()}`, error && `error-${id()}`].filter(Boolean).join(" ");
      return { id: id(), by: by || undefined };
    }),
  );

/** Everything a row or control needs to know about one setting. */
export function useSetting(path: () => Path) {
  const context = useSettings();
  const row = inject(describedKey, null);
  const currency = useCurrency();
  const { t, locale } = useI18n();
  const { text, labelOf } = useCatalog();
  const id = computed(() => (context.scope ?? "") + pathText(path()));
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
  /** Whether something inside this setting is needed and has no value. */
  const missingBelow = computed(
    () =>
      nested.value &&
      !missing.value &&
      hasMissing(
        {
          path: path(),
          node: node.value,
          entry: entry.value,
          level: entry.value.level ?? "expert",
          group: [],
        },
        context.draft.value,
      ),
  );
  /** Another setting stands for this one, and the server takes only one of them. */
  const replaced = computed(() => value.value == null && isReplaced(context.draft.value, path()));
  const error = computed(() => {
    const refused = context.errors.value[pathText(path())];
    if (refused) return refused;
    const here = (items: readonly FieldProblem[]) =>
      items.find((item) => deepEqual(item.path, path()))?.problem;
    // A change of another setting can make this one wrong.
    const problem =
      (changed.value
        ? (check(node.value, value.value, schema, path()) ??
          here(disorderedAround(context.draft.value, path())))
        : null) ?? here(apartAround(context.draft.value, path()));
    if (!problem) return undefined;
    const other = "other" in problem ? labelOf(problem.other.split("/")) : "";
    const limit = "limit" in problem ? limitText(problem) : "";
    return t(`settings.problem.${problem.code}`, { ...problem, other, limit });
  });
  /** Whether a setting below this one is refused or not valid. */
  const errorBelow = computed(
    () =>
      nested.value &&
      (Object.keys(context.errors.value).some((key) => leadsTo(key, path())) ||
        (changed.value && problemsOf(node.value, value.value, path()).length > 0)),
  );
  /** What the profile in effect fills in. */
  const profileValue = computed(() =>
    base.value == null ? profiled(context.base.value, path()) : null,
  );
  const unit = computed(() =>
    unitOf(
      entry.value,
      node.value,
      base.value ?? profileValue.value ?? defaultOf(path()) ?? undefined,
      currency.value,
    ),
  );
  /** A bound as the field shows its numbers. Counts of characters and entries stay as they are. */
  function limitText({ code, limit }: { code: string; limit: number }): string {
    if (/(Length|Items)$/.test(code)) return String(limit);
    const number = (value: number) =>
      value.toLocaleString(locale.value, { maximumFractionDigits: 6 });
    const stored = durationUnit(entry.value);
    if (stored) {
      const { amount, unit: by } = durationParts(limit, stored);
      return t(`settings.page.duration.${by}`, { n: number(amount) }, amount === 1 ? 1 : 2);
    }
    return [number(toShown(limit, unit.value)), unit.value.unit].filter(Boolean).join("\u00a0");
  }
  /** The same while it still applies. For another profile only the server knows the value. */
  const fromProfile = computed(() => {
    const [now, before] = [context.draft, context.base].map(({ value: all }) =>
      profileOf(all, path()),
    );
    return value.value == null && now === before ? profileValue.value : null;
  });
  return {
    node,
    entry,
    kind,
    value,
    base,
    changed,
    error,
    errorBelow,
    id,
    label: computed(() => labelOf(path())),
    help: computed(() => text(entry.value.help)),
    /** The ids of the texts that explain the field. A field inside a larger setting has none. */
    described: computed(() => (row?.value.id === id.value ? row.value.by : undefined)),
    disabled: computed(
      () => context.disabled.value || entry.value.fixed === true || replaced.value,
    ),
    missing,
    missingBelow,
    replaced,
    /** What applies without a value. A needed setting has nothing to fall back on. */
    fallback: computed(() =>
      missing.value || replaced.value ? null : (fromProfile.value ?? defaultOf(path())),
    ),
    fromProfile,
    unit,
    advice: computed(() => advice(path(), value.value)),
    set: (next: unknown) => context.update(path(), next),
  };
}
