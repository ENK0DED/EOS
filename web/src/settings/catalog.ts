/** Names, explanations and recommendations of all settings, from `catalog/*.json`. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { deepEqual } from "./draft";
import { nodeAt, resolve, titleOf, type Path } from "./schema";

export interface Text {
  en: string;
  de: string;
}
export type Level = "basic" | "advanced" | "expert";
export const levels: readonly Level[] = ["basic", "advanced", "expert"];

export interface Named {
  label: Text;
  help: Text;
}
export interface Recommendation {
  value?: unknown;
  /** The homes the value is for. Without it, the value suits most homes. */
  when?: Text | null;
  why?: Text;
}
/** One setting or group of the configuration, see `catalog/README.md`. */
export interface Entry extends Partial<Named> {
  level?: Level;
  /** The control that fits, with the stored unit after a colon: `duration:s`. */
  input?: string;
  /** The unit of a plain number, the same in every language. */
  unit?: string;
  options?: Readonly<Record<string, Named>>;
  default?: unknown;
  recommended?: Recommendation | null;
  pitfall?: Text | null;
  /** The pitfall is only about a missing value, or also about the default. */
  pitfallFor?: "empty" | "default";
  /** Nearly every home has to enter it, there is no usable default. */
  needed?: boolean;
  /** Read only: the server computes it. */
  internal?: boolean;
  /** The server takes only the default. */
  fixed?: boolean;
}
export interface Provider extends Named {
  area: string;
  needs: { en: readonly string[]; de: readonly string[] };
  countries: Text & { codes: readonly string[] | null };
  sendsLocation: Text & { value: string };
  account: string;
  internet: boolean;
  recommendedFor: Text | null;
  rank: number;
  reason: Text;
}

const files = import.meta.glob<Record<string, unknown>>("./catalog/*.json", {
  eager: true,
  import: "default",
});
const providersFile = "./catalog/providers.json";
export const catalog: Readonly<Record<string, Entry>> = Object.assign(
  {},
  ...Object.entries(files).flatMap(([name, content]) => (name === providersFile ? [] : [content])),
);
export const providers = (
  files[providersFile] as unknown as { providers: Readonly<Record<string, Provider>> }
).providers;

/** The catalog key of a configuration path: `*` stands for the id of an entry and for an index. */
export function patternOf(path: Path): string {
  return path
    .map((key, index) => {
      const parent = nodeAt(path.slice(0, index));
      if (parent?.props && Object.hasOwn(parent.props, key)) return key;
      // The parts of a union have their names in the catalog.
      if (parent && !parent.map && !parent.items && !parent.tuple) return key;
      return parent?.tuple || !parent ? key : "*";
    })
    .join("/");
}

/** Controls that edit everything below their setting. Nothing inside is a setting of its own. */
const whole = new Set(["timewindows", "curve", "horizon", "sections", "levels", "weights"]);
export const isWhole = (entry: Entry): boolean => whole.has(entry.input?.split(":")[0] ?? "");

const nothing: Entry = {};
export const entryAt = (path: Path): Entry => catalog[patternOf(path)] ?? nothing;

/** The settings with a number per level below, to show the easiest first. */
export const rank = (level: Level | undefined): number => levels.indexOf(level ?? "expert");

/** Which value applies while none is stored. */
export function defaultOf(path: Path): unknown {
  // A car shares its schema with the home battery, and only the catalog knows its own default.
  return entryAt(path).default ?? nodeAt(path)?.default ?? null;
}

/**
 * How the value relates to the recommendation: `same`, `other`, or `open` when the recommendation
 * only suits some homes or there is none.
 */
export function advice(path: Path, value: unknown): "same" | "other" | "open" {
  const { recommended } = entryAt(path);
  if (!recommended || recommended.value === undefined || recommended.value === null) return "open";
  if (deepEqual(value ?? defaultOf(path), recommended.value)) return "same";
  return recommended.when ? "open" : "other";
}

/** Texts of the catalog in the language of the page. */
export function useCatalog() {
  const { locale } = useI18n();
  const language = computed(() => (locale.value === "de" ? "de" : "en"));
  const text = (pair: Text | null | undefined): string | undefined => pair?.[language.value];
  const labelOf = (path: Path): string => {
    const key = path.at(-1) ?? "";
    return text(entryAt(path).label) ?? titleOf(key, resolve(nodeAt(path) ?? {}));
  };
  const optionOf = (path: Path, value: string): { label: string; help?: string } => {
    const provider = path.includes("provider") || path.includes("weather_fallback_providers");
    const known =
      entryAt(path).options?.[value] ??
      catalog[patternOf(path) + "/*"]?.options?.[value] ??
      (provider ? providers[value] : undefined);
    return known ? { label: text(known.label)!, help: text(known.help) } : { label: value };
  };
  /** For a setting that a sentence of the server names without its place. */
  const labelOfName = (name: string): string => {
    const key = Object.keys(catalog).find((path) => path.endsWith(`/${name}`));
    return (key && text(catalog[key]?.label)) ?? titleOf(name, undefined);
  };
  /** The name of a source, for a sentence that has only its id. */
  const providerOf = (id: string): string => text(providers[id]?.label) ?? id;
  return { text, labelOf, labelOfName, optionOf, providerOf, language };
}
