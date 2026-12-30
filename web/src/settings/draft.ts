/** Compare local configuration edits with the server and prepare writable changes. */
import { Array as Arr } from "effect";
import {
  kindOf,
  nodeAt,
  resolve,
  schema,
  type CompactSchema,
  type Path,
  type SchemaNode,
} from "./schema";
import { isMasked, isSecretKey, stripMasked } from "./secrets";

/** One write of the configuration: `PUT /v1/config/{path}` with the value. */
export interface Change {
  path: readonly string[];
  value: unknown;
  /** A replacement PUT must replay only local edits when the server refreshes. */
  map?: { removed: [string, unknown][]; edits: Change[] };
}

type Json = Record<string, unknown>;

export const isObject = (value: unknown): value is Json =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** Compare two configuration values by their JSON content. */
export function deepEqual(left: unknown, right: unknown): boolean {
  if (left === right) return true;
  if (Array.isArray(left) && Array.isArray(right)) {
    return (
      left.length === right.length && left.every((item, index) => deepEqual(item, right[index]))
    );
  }
  if (isObject(left) && isObject(right)) {
    const keys = Object.keys(left);
    return (
      keys.length === Object.keys(right).length &&
      keys.every((key) => key in right && deepEqual(left[key], right[key]))
    );
  }
  return false;
}

/** Follow object keys and list indices, returning undefined for a missing path. */
export function getAt(value: unknown, path: Path): unknown {
  let current = value;
  for (const key of path) {
    if (Array.isArray(current)) current = current[Number(key)];
    else if (isObject(current)) current = current[key];
    else return undefined;
  }
  return current;
}

/** A copy of the value with the path set; missing objects on the way are created. */
export function setAt<T>(value: T, path: Path, next: unknown): T {
  if (path.length === 0) return next as T;
  const [key, ...rest] = path as [string, ...string[]];
  if (Array.isArray(value)) {
    const copy = [...value];
    copy[Number(key)] = setAt(copy[Number(key)], rest, next);
    return copy as T;
  }
  const base: Json = isObject(value) ? value : {};
  return { ...base, [key]: setAt(base[key], rest, next) } as T;
}

/** A copy of the value without the read-only fields and masked secrets, as the server takes it. */
export function writable(
  node: SchemaNode | undefined,
  value: unknown,
  from: CompactSchema = schema,
): unknown {
  if (!node) return stripMasked(value);
  const resolved = resolve(node, from);
  if (Array.isArray(value)) {
    return resolved.items
      ? value.map((item) => writable(resolved.items, item, from))
      : stripMasked(value);
  }
  if (!isObject(value)) return value;
  return Object.fromEntries(
    Object.entries(value).flatMap(([key, item]) => {
      const child = resolved.props?.[key] ?? resolved.map;
      if (child && resolve(child, from).readOnly) return [];
      if (isSecretKey(key) && isMasked(key, item)) return [];
      return [[key, writable(child, item, from)]];
    }),
  );
}

/** Names of map entries that cannot be a segment of `v1/config/{path}`. */
const unaddressable = /\/|^\.{0,2}$/;

/** Objects with settings that the server only accepts together, such as a sensor and its limit. */
const together: ReadonlySet<string> = new Set(["pvforecast/adaptive"]);

/**
 * The writes that turn `base` into `draft`, as few and as deep as the schema allows.
 *
 * Read-only fields are never written and a masked secret is left as it is. A removed map
 * entry and a new object replace the whole map, a changed list the whole list, and so does a change below a name
 * that has no path of its own.
 */
export function changes(
  node: SchemaNode | undefined,
  base: unknown,
  draft: unknown,
  path: Path = [],
  from: CompactSchema = schema,
): Change[] {
  if (deepEqual(base, draft)) return [];
  const resolved = node ? resolve(node, from) : undefined;
  if (resolved?.readOnly) return [];
  const key = path.at(-1);
  if (key !== undefined && isSecretKey(key) && isMasked(key, draft)) return [];
  const kind = resolved ? kindOf(resolved, from) : "json";
  if (kind === "object" && isObject(base) && isObject(draft)) {
    const edits = Object.keys(draft).flatMap((name) =>
      resolved?.props?.[name]
        ? changes(resolved.props[name], base[name], draft[name], [...path, name], from)
        : [],
    );
    return edits.length > 1 && together.has(pathText(path))
      ? [{ path, value: writable(resolved, draft, from) }]
      : edits;
  }
  if (kind === "map" && isObject(base) && isObject(draft)) {
    const removed = Object.entries(base).filter(([name]) => !Object.hasOwn(draft, name));
    const edits = Object.keys(draft).flatMap((name) =>
      name in base
        ? changes(resolved?.map, base[name], draft[name], [...path, name], from)
        : [{ path: [...path, name], value: writable(resolved?.map, draft[name], from) }],
    );
    // The server takes a new device or other object only with its whole group.
    const objects = resolved?.map !== undefined && kindOf(resolved.map, from) === "object";
    const direct = edits.every(({ path: at }) => {
      const name = at[path.length]!;
      return !unaddressable.test(name) && (name in base || !objects);
    });
    if (!removed.length && direct) return edits;
    return [{ path, value: writable(resolved, draft, from), map: { removed, edits } }];
  }
  return [{ path, value: writable(resolved, draft, from) }];
}

/** The draft rebased on a new configuration: the server's values with the open changes on top. */
export function rebase(next: unknown, open: readonly Change[], conflicts: Path[] = []): unknown {
  return Arr.reduce(open, structuredClone(next), (value, change) =>
    replay(value, change, conflicts),
  );
}

function replay(value: unknown, change: Change, conflicts: Path[]): unknown {
  const current = getAt(value, change.path);
  if (!change.map) return setAt(value, change.path, mergeOver(current, change.value));
  if (isObject(current)) {
    const kept = { ...current };
    for (const [name, previous] of change.map.removed) {
      if (!Object.hasOwn(kept, name)) continue;
      if (!deepEqual(kept[name], previous)) conflicts.push([...change.path, name]);
      delete kept[name];
    }
    value = setAt(value, change.path, kept);
  }
  return Arr.reduce(change.map.edits, value, (draft, edit) => replay(draft, edit, conflicts));
}

function mergeOver(current: unknown, value: unknown): unknown {
  if (!isObject(current) || !isObject(value)) return structuredClone(value);
  const merged: Json = { ...current };
  for (const [key, item] of Object.entries(value)) merged[key] = mergeOver(current[key], item);
  return merged;
}

/**
 * The open edits whose value somebody else changed between two answers of the server. The path
 * of an entry that is gone ends at the entry.
 */
export function overtaken(before: unknown, after: unknown, open: readonly Change[]): Path[] {
  return open.flatMap((change): Path[] => {
    if (change.map) return overtaken(before, after, change.map.edits);
    const node = nodeAt(change.path);
    const [was, is] = [before, after].map(
      (config) => writable(node, getAt(config, change.path)) ?? null,
    );
    // The server may have the edit already, with the defaults of the fields left out.
    if (deepEqual(was, is) || deepEqual(mergeOver(is, change.value), is)) return [];
    const gone = change.path.findIndex(
      (_, index) => getAt(after, change.path.slice(0, index + 1)) === undefined,
    );
    return [gone < 0 ? change.path : change.path.slice(0, gone + 1)];
  });
}

/** Whether the configuration has the change. A hidden credential never tells that it is the new one. */
export function inEffect(config: unknown, change: Change): boolean {
  if (change.map)
    return (
      change.map.removed.every(([name]) => getAt(config, [...change.path, name]) === undefined) &&
      change.map.edits.every((edit) => inEffect(config, edit))
    );
  const value = writable(nodeAt(change.path), getAt(config, change.path)) ?? null;
  // The server adds the defaults of the fields left out.
  return deepEqual(mergeOver(value, change.value), value);
}

/** The draft with the server's value at the path, or without the path if the server has none. */
export function takeOver<T>(draft: T, server: unknown, path: Path): T {
  const value = getAt(server, path);
  if (value !== undefined) return setAt(draft, path, value);
  const parent = path.slice(0, -1);
  const { [path.at(-1)!]: _gone, ...rest } = (getAt(draft, parent) ?? {}) as Json;
  const empty = Object.keys(rest).length === 0 && getAt(server, parent) == null;
  return setAt(draft, parent, empty ? null : rest);
}

/** Join path segments for the configuration API. */
export const pathText = (path: Path): string => path.join("/");

/** Whether the change writes at or below the prefix, or above it. */
export const touches = (change: Pick<Change, "path">, prefix: Path): boolean => {
  const length = Math.min(change.path.length, prefix.length);
  return change.path.slice(0, length).every((key, index) => key === prefix[index]);
};
