/** Turn a part of the configuration into the rows of a settings page. */
import {
  advice,
  catalog,
  entryAt,
  isWhole,
  patternOf,
  rank,
  type Entry,
  type Level,
} from "./catalog";
import { getAt, setAt } from "./draft";
import { kindOf, nodeAt, resolve, type Path, type SchemaNode } from "./schema";

export interface Row {
  path: Path;
  node: SchemaNode;
  entry: Entry;
  level: Level;
  /** The object around the setting, for a heading. Empty for the part itself. */
  group: Path;
}

/** Whether the setting is an object that can be missing as a whole. */
export const isOptional = (node: SchemaNode): boolean =>
  kindOf(node) === "object" && resolve(node).nullable === true;

/** A setting as one line. */
export function rowAt(path: Path, node: SchemaNode, group: Path): Row {
  const entry = entryAt(path);
  return { path, node: resolve(node), entry, level: entry.level ?? "expert", group };
}

/**
 * All writable settings below the path. The fields of a fixed object count as settings of the
 * part, a list, a map and an optional object are one row that opens to their content.
 *
 * @param skip - Leaves out a setting that another page or control shows.
 */
export function rowsOf(path: Path, skip: (path: Path) => boolean = () => false): Row[] {
  const root = nodeAt(path);
  if (!root) return [];
  const found: Row[] = [];
  const visit = (at: Path, node: SchemaNode, group: Path) => {
    const resolved = resolve(node);
    if (resolved.readOnly || skip(at)) return;
    if (at !== path && (kindOf(resolved) !== "object" || isOptional(resolved))) {
      found.push(rowAt(at, node, group));
      return;
    }
    for (const [key, child] of Object.entries(resolved.props ?? {}))
      visit([...at, key], child, at === path ? [] : at);
  };
  if (kindOf(root) === "object") visit(path, root, []);
  else found.push(rowAt(path, root, []));
  // The order of the catalog is the order of importance within a level.
  return found
    .map((row, index) => ({ row, index }))
    .toSorted((a, b) => rank(a.row.level) - rank(b.row.level) || a.index - b.index)
    .map(({ row }) => row);
}

/** The rows of a level with those of one object together. */
export function groupsOf(rows: readonly Row[], level: Level): { path: Path; rows: Row[] }[] {
  const groups = new Map<string, { path: Path; rows: Row[] }>();
  for (const row of rows) {
    if (row.level !== level) continue;
    const key = row.group.join("/");
    const group = groups.get(key) ?? { path: row.group, rows: [] };
    group.rows.push(row);
    groups.set(key, group);
  }
  return [...groups.values()];
}

/** The profile that fills in the settings of a device around the path. */
export function profileOf(settings: unknown, path: Path): unknown {
  if (path.at(-2) !== "profile_adjustment") return null;
  const device = path.slice(0, -2);
  return (
    getAt(settings, [...device, "battery_profile"]) ??
    getAt(settings, [...device, "inverter_profile"]) ??
    null
  );
}
/** What the profile gives for the setting, as the server worked it out. */
export function profiled(settings: unknown, path: Path): number | null {
  if (!profileOf(settings, path)) return null;
  const given = getAt(settings, [...path.slice(0, -2), `effective_${path.at(-1)}`]);
  return typeof given === "number" ? given : null;
}

/** Whether the power over time of an appliance stands for the setting. */
export const isReplaced = (settings: unknown, path: Path): boolean => {
  if (path[1] !== "home_appliances" || !/^(consumption_wh|duration_h)$/.test(path.at(-1) ?? ""))
    return false;
  const sections = getAt(settings, [...path.slice(0, -1), "load_profile_power_w"]);
  return Array.isArray(sections) && sections.length > 0;
};

/** What can stand for a setting of a heat pump. */
const standIns: Readonly<Record<string, string>> = {
  preset: "custom_profile",
  delivery_temperature_c: "heating_curve",
};
const hasStandIn = (settings: unknown, path: Path): boolean => {
  const other = path.at(-2) === "heat_pump" ? standIns[path.at(-1)!] : undefined;
  return other !== undefined && getAt(settings, [...path.slice(0, -1), other]) != null;
};

/** Whether the setting is needed, has no value, and nothing fills it in. */
export const isMissing = (row: Pick<Row, "path" | "entry">, draft: unknown): boolean => {
  if (row.entry.needed !== true) return false;
  if (isReplaced(draft, row.path) || hasStandIn(draft, row.path)) return false;
  const value = getAt(draft, row.path);
  const empty = value === null || value === undefined || value === "";
  return (empty && profiled(draft, row.path) === null) || (Array.isArray(value) && !value.length);
};

/** A new entry starts with the recommended values, except where they depend on the home. */
export const withRecommended = <T>(path: Path, entry: T): T =>
  rowsOf(path).reduce((next, row) => {
    const own = row.path.slice(path.length);
    return advice(row.path, getAt(next, own)) === "other"
      ? (setAt(next, own, row.entry.recommended!.value) as T)
      : next;
  }, entry);

/** The settings inside the present entries of a row: of its devices, time windows or groups. */
function inside(draft: unknown, row: Row): Row[] {
  const value = getAt(draft, row.path);
  if (value === null || typeof value !== "object" || isWhole(row.entry)) return [];
  const node = resolve(row.node);
  const item = node.map ?? node.items;
  const kind = kindOf(node);
  if (kind === "object") return withInside(draft, rowsOf(row.path));
  if ((kind !== "map" && kind !== "list") || !item || kindOf(item) !== "object") return [];
  return Object.keys(value).flatMap((key) => withInside(draft, rowsOf([...row.path, key])));
}

/** The rows and all settings inside their present entries. */
export const withInside = (draft: unknown, rows: readonly Row[]): Row[] =>
  rows.flatMap((row) => [row, ...inside(draft, row)]);

/** Whether the setting or one inside its present entries is needed and has no value. */
export const hasMissing = (row: Row, draft: unknown): boolean =>
  withInside(draft, [row]).some((item) => isMissing(item, draft));

/** Every setting of the parts of a configuration, for the search. */
export const everyRow = (draft: unknown, parts: readonly string[]): Row[] =>
  withInside(
    draft,
    parts.flatMap((part) => rowsOf([part])),
  );

/**
 * Whether all words are in the name, the explanation or the technical name.
 *
 * @param owner - The names of the device, room or roof side with the setting.
 */
export function matches(
  row: Row,
  query: string,
  language: "en" | "de",
  owner: string = "",
): boolean {
  const { label, help, options } = catalog[patternOf(row.path)] ?? {};
  const text = [
    label?.[language],
    help?.[language],
    row.path.join("/"),
    owner,
    ...Object.values(options ?? {}).map((option) => option.label[language]),
  ]
    .join(" ")
    .toLocaleLowerCase(language);
  return query
    .toLocaleLowerCase(language)
    .split(/\s+/)
    .every((word) => text.includes(word));
}
