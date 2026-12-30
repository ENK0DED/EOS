/** Resolve and validate fields of the generated EOS configuration schema. */
import { Option, Record as Rec } from "effect";
import { apart, type TogetherProblem } from "./controls/together";
import { contentProblem, openMembers, type ContentProblem } from "./controls/content";
import { disordered, type OrderProblem } from "./controls/order";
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
    // A name means the same in every variant of a union that has it.
    else if (resolved.anyOf)
      node = resolved.anyOf
        .map((variant) => resolve(variant, from).props)
        .find((props) => props && Object.hasOwn(props, key))?.[key];
    else return undefined;
  }
  return node ? resolve(node, from) : undefined;
}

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
  | { code: "minItems" | "maxItems" | "step"; limit: number }
  | { code: "pattern"; pattern: string }
  | { code: "choice" }
  | OrderProblem
  | TogetherProblem
  | ContentProblem;

function numberProblem(node: SchemaNode, value: number): Problem | null {
  if (node.type === "integer" && !Number.isInteger(value)) return { code: "integer" };
  if (node.min !== undefined && value < node.min) return { code: "min", limit: node.min };
  if (node.max !== undefined && value > node.max) return { code: "max", limit: node.max };
  if (node.xmin !== undefined && value <= node.xmin) return { code: "above", limit: node.xmin };
  if (node.xmax !== undefined && value >= node.xmax) return { code: "below", limit: node.xmax };
  if (node.step !== undefined && value % node.step !== 0) return { code: "step", limit: node.step };
  return null;
}

function stringProblem(node: SchemaNode, value: string): Problem | null {
  if (value === "" && node.type && node.type !== "string") return { code: "required" };
  // JSON Schema counts Unicode code points, including supplementary characters.
  const length =
    node.minLength !== undefined || node.maxLength !== undefined ? Array.from(value).length : 0;
  if (node.minLength !== undefined && length < node.minLength)
    return { code: "minLength", limit: node.minLength };
  if (node.maxLength !== undefined && length > node.maxLength)
    return { code: "maxLength", limit: node.maxLength };
  if (node.pattern !== undefined && !new RegExp(node.pattern, "u").test(value))
    return { code: "pattern", pattern: node.pattern };
  return null;
}

function listProblem(node: SchemaNode, size: number): Problem | null {
  if (node.minItems !== undefined && size < node.minItems)
    return { code: "minItems", limit: node.minItems };
  if (node.maxItems !== undefined && size > node.maxItems)
    return { code: "maxItems", limit: node.maxItems };
  return null;
}

/** Check one field for both inline feedback and validation before writing. */
export function check(
  node: SchemaNode,
  value: unknown,
  from: CompactSchema = schema,
  path: Path = [],
): Problem | null {
  const resolved = resolve(node, from);
  const key = path.at(-1);
  if (resolved.readOnly || (key && isSecretKey(key) && isMasked(key, value))) return null;
  if (value == null) {
    const unconstrained = !resolved.type && !resolved.anyOf && !resolved.enum;
    return resolved.nullable || unconstrained ? null : { code: "required" };
  }
  if (resolved.enum && !resolved.enum.includes(value as string)) return { code: "choice" };
  if (Array.isArray(value))
    return listProblem(resolved, value.length) ?? contentProblem(path, resolved, value);
  if (typeof value === "number") return numberProblem(resolved, value);
  if (typeof value === "string")
    return stringProblem(resolved, value) ?? contentProblem(path, resolved, value);
  if (typeof value === "object") return contentProblem(path, resolved, value);
  return null;
}

function requiredFields(node: SchemaNode, from: CompactSchema): string[] {
  return (node.required ?? []).filter((key) => {
    const field = node.props?.[key];
    return field && !resolve(field, from).readOnly;
  });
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
      return Object.fromEntries(
        requiredFields(resolved, from).map((key) => [key, template(resolved.props![key]!, from)]),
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

/** Apply object constraints only when the kind or the required fields identify one schema. */
function submittedNode(node: SchemaNode, value: unknown, from: CompactSchema) {
  const resolved = resolve(node, from);
  if (!resolved.anyOf || !value || typeof value !== "object") return resolved;
  const variants = resolved.anyOf.map((candidate) => resolve(candidate, from));
  const matches = variants.filter((candidate) =>
    "kind" in value
      ? candidate.props?.kind?.enum?.some((kind) => kind === value.kind)
      : candidate.required?.every((key) => Object.hasOwn(value, key)),
  );
  return matches.length === 1 ? matches[0]! : resolved;
}

export type FieldProblem = { path: Path; problem: Problem };

/** Whether the value is an entry of a list or map of texts that was left empty. */
export function isBlankEntry(
  parent: SchemaNode,
  value: unknown,
  from: CompactSchema = schema,
): boolean {
  const entry = resolve(parent, from).items ?? resolve(parent, from).map;
  return (
    typeof value === "string" &&
    value.trim() === "" &&
    entry !== undefined &&
    kindOf(entry, from) === "string"
  );
}

/** Check every submitted value and missing required member, leaving omitted defaults alone. */
export function problemsOf(
  node: SchemaNode | undefined,
  value: unknown,
  path: Path = [],
  from: CompactSchema = schema,
): FieldProblem[] {
  if (!node) return [];
  const resolved = submittedNode(node, value, from);
  if (resolved.readOnly) return [];
  const problem = check(resolved, value, from, path);
  const found: FieldProblem[] = problem ? [{ path, problem }] : [];
  if (value === null || typeof value !== "object") return found;
  for (const [key, item] of Object.entries(value))
    if (isBlankEntry(resolved, item, from))
      found.push({ path: [...path, key], problem: { code: "required" } });
  if (Array.isArray(value)) {
    value.forEach((item, index) => {
      found.push(
        ...problemsOf(
          resolved.items ?? resolved.tuple?.[index],
          item,
          [...path, String(index)],
          from,
        ),
      );
    });
  } else {
    found.push(...disordered(path, value).map(([, high]) => high), ...apart(path, value));
    for (const key of openMembers(path, value as Record<string, unknown>))
      found.push({ path: [...path, key], problem: { code: "required" } });
    for (const key of requiredFields(resolved, from)) {
      if (!Object.hasOwn(value, key))
        found.push({ path: [...path, key], problem: { code: "required" } });
    }
    for (const [key, item] of Object.entries(value)) {
      found.push(...problemsOf(resolved.props?.[key] ?? resolved.map, item, [...path, key], from));
    }
  }
  return found;
}

/** Check one write of the configuration, as an entry of its list or map too. */
export function problemsAt(path: Path, value: unknown): FieldProblem[] {
  const parent = path.length ? nodeAt(path.slice(0, -1)) : undefined;
  return parent && isBlankEntry(parent, value)
    ? [{ path, problem: { code: "required" } }]
    : problemsOf(nodeAt(path), value, path);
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
