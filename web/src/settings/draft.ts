/** Compare local configuration edits with the server and prepare writable changes. */
import { Array as Arr } from "effect";
import { kindOf, resolve, schema, type CompactSchema, type Path, type SchemaNode } from "./schema";
import { isMasked, isSecretKey, stripMasked } from "./secrets";

/** One write of the configuration: `PUT /v1/config/{path}` with the value. */
export interface Change {
  path: readonly string[];
  value: unknown;
  /** A replacement PUT must replay only local edits when the server refreshes. */
  map?: { removed: [string, unknown][]; edits: Change[] };
}

type Json = Record<string, unknown>;

const isObject = (value: unknown): value is Json =>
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

/**
 * The writes that turn `base` into `draft`, as few and as deep as the schema allows.
 *
 * Read-only fields are never written and a masked secret is left as it is. A removed map
 * entry replaces the whole map, a changed list the whole list.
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
    return Object.keys(draft).flatMap((name) =>
      resolved?.props?.[name]
        ? changes(resolved.props[name], base[name], draft[name], [...path, name], from)
        : [],
    );
  }
  if (kind === "map" && isObject(base) && isObject(draft)) {
    const removed = Object.entries(base).filter(([name]) => !Object.hasOwn(draft, name));
    const edits = Object.keys(draft).flatMap((name) =>
      name in base
        ? changes(resolved?.map, base[name], draft[name], [...path, name], from)
        : [{ path: [...path, name], value: writable(resolved?.map, draft[name], from) }],
    );
    if (!removed.length) return edits;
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

/** Join path segments for the configuration API. */
export const pathText = (path: Path): string => path.join("/");

/** Whether the change writes at or below the prefix, or above it. */
export const touches = (change: Pick<Change, "path">, prefix: Path): boolean => {
  const length = Math.min(change.path.length, prefix.length);
  return change.path.slice(0, length).every((key, index) => key === prefix[index]);
};
