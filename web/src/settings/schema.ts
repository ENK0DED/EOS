/** Resolve and validate fields of the generated EOS configuration schema. */
import { Option, Record as Rec } from "effect";
import generated from "./schema.json";
import { isMasked, isSecretKey } from "./secrets";

export type SchemaType = "object" | "array" | "string" | "number" | "integer" | "boolean";

/** One node of the configuration schema, compacted from the OpenAPI document by schemagen.ts. */
export interface SchemaNode {
  ref?: string;
  type?: SchemaType;
  nullable?: boolean;
  anyOf?: SchemaNode[];
  enum?: (string | number | boolean | null)[];
  props?: Record<string, SchemaNode>;
  required?: string[];
  map?: SchemaNode;
  items?: SchemaNode;
  tuple?: SchemaNode[];
  min?: number;
  max?: number;
  xmin?: number;
  xmax?: number;
  minLength?: number;
  maxLength?: number;
  minItems?: number;
  maxItems?: number;
  step?: number;
  pattern?: string;
  format?: string;
  readOnly?: boolean;
  unused?: boolean;
  title?: string;
  description?: string;
  default?: unknown;
  example?: unknown;
}

export interface CompactSchema {
  root: string;
  defs: Record<string, SchemaNode>;
  /** Per provider id the `section/key` settings its class reads. */
  providers: Record<string, string[]>;
}

export type FieldKind =
  | "boolean"
  | "enum"
  | "integer"
  | "number"
  | "string"
  | "object"
  | "map"
  | "list"
  | "json";

export type Path = readonly string[];

/** One nested editor, addressed relative to its containing object or collection. */
export interface ChildField {
  node: SchemaNode;
  subPath: Path;
  flat?: boolean;
  label?: string;
}

export const schema = generated as CompactSchema;

/** The node with its reference merged in; the outer node's own keywords win. */
export function resolve(node: SchemaNode, from: CompactSchema = schema): SchemaNode {
  let current = node;
  const seen = new Set<string>();
  while (current.ref !== undefined && !seen.has(current.ref)) {
    seen.add(current.ref);
    const { ref, ...outer } = current;
    const target = from.defs[ref];
    if (!target) return outer;
    current = { ...target, ...outer, nullable: (outer.nullable ?? false) || target.nullable };
  }
  return current;
}

/** Resolve the configuration schema entry point. */
export function rootNode(from: CompactSchema = schema): SchemaNode {
  return resolve({ ref: from.root }, from);
}

/** The node of a configuration path: object keys, map keys or list indices. */
export function nodeAt(path: Path, from: CompactSchema = schema): SchemaNode | undefined {
  let node: SchemaNode | undefined = rootNode(from);
  for (const key of path) {
    if (!node) return undefined;
    const resolved: SchemaNode = resolve(node, from);
    if (resolved.props && key in resolved.props) node = resolved.props[key];
    else if (resolved.map) node = resolved.map;
    else if (resolved.tuple && /^\d+$/.test(key)) node = resolved.tuple[Number(key)];
    else if (resolved.items && /^\d+$/.test(key)) node = resolved.items;
    else return undefined;
  }
  return node ? resolve(node, from) : undefined;
}

const scalarKinds: readonly FieldKind[] = ["boolean", "enum", "integer", "number", "string"];

/** How a node is edited. Unions of several types fall back to JSON text. */
export function kindOf(node: SchemaNode, from: CompactSchema = schema): FieldKind {
  const resolved = resolve(node, from);
  if (resolved.enum) return "enum";
  if (resolved.anyOf) return "json";
  switch (resolved.type) {
    case "boolean":
    case "integer":
    case "number":
    case "string":
      return resolved.type;
    case "object":
      if (resolved.props) return "object";
      if (resolved.map) return kindOf(resolved.map, from) === "json" ? "json" : "map";
      return "json";
    case "array":
      if (resolved.items && !resolved.tuple) {
        const item = kindOf(resolved.items, from);
        return item === "json" || item === "map" || item === "list" ? "json" : "list";
      }
      return "json";
    default:
      return "json";
  }
}

/** Whether this field uses a single scalar editor. */
const isScalarKind = (kind: FieldKind): boolean => scalarKinds.includes(kind);

/** A field label from the schema title, else from the key. */
export function titleOf(key: string, node: SchemaNode | undefined): string {
  if (node?.title) return node.title;
  const words = key.replace(/_/g, " ").trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export type Problem =
  | { code: "required" }
  | { code: "integer" }
  | { code: "min"; limit: number }
  | { code: "max"; limit: number }
  | { code: "above"; limit: number }
  | { code: "below"; limit: number }
  | { code: "minLength"; limit: number }
  | { code: "maxLength"; limit: number }
  | { code: "pattern"; pattern: string }
  | { code: "choice" };

/** The first constraint of a scalar node that the value breaks, checked before a write. */
export function check(
  node: SchemaNode,
  value: unknown,
  from: CompactSchema = schema,
): Problem | null {
  const resolved = resolve(node, from);
  if (value === null || value === undefined || value === "") {
    if (resolved.nullable) return null;
    return resolved.type === "string" && value === "" ? null : { code: "required" };
  }
  if (resolved.enum && !resolved.enum.includes(value as string)) return { code: "choice" };
  if (typeof value === "number") {
    if (resolved.type === "integer" && !Number.isInteger(value)) return { code: "integer" };
    if (resolved.min !== undefined && value < resolved.min)
      return { code: "min", limit: resolved.min };
    if (resolved.max !== undefined && value > resolved.max)
      return { code: "max", limit: resolved.max };
    if (resolved.xmin !== undefined && value <= resolved.xmin)
      return { code: "above", limit: resolved.xmin };
    if (resolved.xmax !== undefined && value >= resolved.xmax)
      return { code: "below", limit: resolved.xmax };
  }
  if (typeof value === "string") {
    if (resolved.minLength !== undefined && value.length < resolved.minLength) {
      return { code: "minLength", limit: resolved.minLength };
    }
    if (resolved.maxLength !== undefined && value.length > resolved.maxLength) {
      return { code: "maxLength", limit: resolved.maxLength };
    }
    if (resolved.pattern !== undefined && !new RegExp(resolved.pattern, "u").test(value)) {
      return { code: "pattern", pattern: resolved.pattern };
    }
  }
  return null;
}

/** A new value for a list item or map entry: its required, writable fields with their defaults. */
export function template(node: SchemaNode, from: CompactSchema = schema): unknown {
  const resolved = resolve(node, from);
  if (resolved.default !== undefined) return structuredClone(resolved.default);
  if (resolved.enum) return resolved.enum[0] ?? null;
  if (resolved.nullable && resolved.type !== "object") return null;
  switch (resolved.type) {
    case "boolean":
      return false;
    case "integer":
    case "number":
      return resolved.min ?? 0;
    case "string":
      return typeof resolved.example === "string" ? resolved.example : "";
    case "array":
      return [];
    case "object": {
      const props = resolved.props ?? {};
      return Object.fromEntries(
        (resolved.required ?? [])
          .filter((key) => props[key] && !resolve(props[key]!, from).readOnly)
          .map((key) => [key, template(props[key]!, from)]),
      );
    }
    default:
      return null;
  }
}

/** The settings paths a provider reads in one of the given sections, without the selection. */
export function providerSettings(
  provider: string | null | undefined,
  sections: readonly string[],
  from: CompactSchema = schema,
): string[][] {
  return Option.fromNullishOr(provider).pipe(
    Option.flatMap((id) => Rec.get(from.providers, id)),
    Option.map((paths) =>
      paths
        .map((path) => path.split("/"))
        .filter(
          ([section, key]) => sections.includes(section!) && key !== "provider" && key !== "planes",
        )
        .filter((path) => nodeAt(path, from) !== undefined),
    ),
    Option.getOrElse(() => []),
  );
}

/** Whether the provider computes from the configured PV planes. */
export const usesPlanes = (
  provider: string | null | undefined,
  from: CompactSchema = schema,
): boolean => provider != null && (from.providers[provider] ?? []).includes("pvforecast/planes");

/** Every scalar below the value that breaks its node, with its path, for a check before a write. */
export function problemsOf(
  node: SchemaNode | undefined,
  value: unknown,
  path: Path = [],
  from: CompactSchema = schema,
): { path: Path; problem: Problem }[] {
  const key = path.at(-1);
  if (!node || (key !== undefined && isSecretKey(key) && isMasked(key, value))) return [];
  const resolved = resolve(node, from);
  if (resolved.readOnly) return [];
  const kind = kindOf(resolved, from);
  if (isScalarKind(kind)) {
    const problem = check(resolved, value, from);
    return problem ? [{ path, problem }] : [];
  }
  if (value === null || value === undefined) {
    return resolved.nullable || kind === "json" ? [] : [{ path, problem: { code: "required" } }];
  }
  if (kind === "list" && Array.isArray(value)) {
    return value.flatMap((item, index) =>
      problemsOf(resolved.items, item, [...path, String(index)], from),
    );
  }
  if ((kind === "object" || kind === "map") && typeof value === "object" && !Array.isArray(value)) {
    return Object.entries(value).flatMap(([key, item]) =>
      problemsOf(resolved.props?.[key] ?? resolved.map, item, [...path, key], from),
    );
  }
  return [];
}

/**
 * The field of a map entry that has to hold the entry's key: the one the map's description
 * names ("keyed by device_id"), else the entry's required id field.
 */
export function keyField(mapNode: SchemaNode, from: CompactSchema = schema): string | null {
  const map = resolve(mapNode, from);
  if (!map.map) return null;
  const entry = resolve(map.map, from);
  const named = /keyed by (\w+)/.exec(map.description ?? "")?.[1];
  if (named && entry.props?.[named]) return named;
  return (
    (entry.required ?? []).find(
      (key) => key.endsWith("_id") && resolve(entry.props?.[key] ?? {}, from).type === "string",
    ) ?? null
  );
}

/** A new map entry for the key. */
export function entryFor(mapNode: SchemaNode, key: string, from: CompactSchema = schema): unknown {
  const map = resolve(mapNode, from);
  const entry = map.map ? template(map.map, from) : null;
  const field = keyField(map, from);
  return field && entry !== null && typeof entry === "object" ? { ...entry, [field]: key } : entry;
}
