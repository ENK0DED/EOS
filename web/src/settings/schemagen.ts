// Generates schema.json from the checked-in OpenAPI document and the provider sources:
// bun src/settings/schemagen.ts && bun --bun oxfmt --write src/settings/schema.json
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { CompactSchema, SchemaNode } from "./schema";

import { providerPaths } from "./providerpaths";

type Raw = Record<string, unknown>;
type Convert = (raw: Raw) => SchemaNode;
const numbers: [keyof Raw, keyof SchemaNode][] = [
  ["minimum", "min"],
  ["maximum", "max"],
  ["exclusiveMinimum", "xmin"],
  ["exclusiveMaximum", "xmax"],
  ["minLength", "minLength"],
  ["maxLength", "maxLength"],
  ["minItems", "minItems"],
  ["maxItems", "maxItems"],
  ["multipleOf", "step"],
];

const scalar = (value: unknown): boolean =>
  value === null || ["string", "number", "boolean"].includes(typeof value);

function constraints(raw: Raw, node: SchemaNode) {
  for (const [from, to] of numbers) {
    if (typeof raw[from] === "number") (node as Raw)[to] = raw[from];
  }
  if (typeof raw.pattern === "string") node.pattern = raw.pattern;
  if (typeof raw.format === "string") node.format = raw.format;
  if (raw.readOnly === true) node.readOnly = true;
  if (Array.isArray(raw["x-scope"]) && (raw["x-scope"] as string[]).includes("UNUSED")) {
    node.unused = true;
  }
  if (typeof raw.title === "string") node.title = raw.title;
  if (typeof raw.description === "string") node.description = raw.description;
  if ("default" in raw) node.default = raw.default;
  const example = Array.isArray(raw.examples) ? raw.examples[0] : undefined;
  if (example !== undefined && scalar(example)) node.example = example;
}

function variantsOf(raw: Raw, node: SchemaNode, compact: Convert) {
  const variants = (raw.anyOf ?? raw.oneOf) as Raw[] | undefined;
  if (variants) {
    const rest = variants.filter((item) => item.type !== "null");
    if (rest.length < variants.length) node.nullable = true;
    if (rest.length === 1) Object.assign(node, compact(rest[0]!));
    else node.anyOf = rest.map(compact);
  }
  if (typeof raw.type === "string" && raw.type !== "null")
    node.type = raw.type as SchemaNode["type"];
  if (raw.type === "null" && !variants) node.nullable = true;
  if (Array.isArray(raw.enum)) node.enum = raw.enum as SchemaNode["enum"];
  if ("const" in raw) node.enum = [raw.const as string];
}

function children(raw: Raw, node: SchemaNode, compact: Convert) {
  if (raw.properties) {
    node.props = Object.fromEntries(
      Object.entries(raw.properties as Record<string, Raw>).map(([key, value]) => [
        key,
        compact(value),
      ]),
    );
  }
  if (Array.isArray(raw.required)) node.required = raw.required as string[];
  if (raw.additionalProperties && typeof raw.additionalProperties === "object") {
    node.map = compact(raw.additionalProperties as Raw);
  }
  if (Array.isArray(raw.prefixItems)) node.tuple = (raw.prefixItems as Raw[]).map(compact);
  else if (raw.items && typeof raw.items === "object") node.items = compact(raw.items as Raw);
}

/** Follow only references reachable from ConfigEOS, including recursive definitions. */
function definitions(schemas: Record<string, Raw>): CompactSchema["defs"] {
  const used = new Set<string>();
  const pending = ["ConfigEOS"];

  const refName = (ref: string): string => ref.slice(ref.lastIndexOf("/") + 1);

  function compact(raw: Raw): SchemaNode {
    const node: SchemaNode = {};
    if (typeof raw.$ref === "string") {
      const name = refName(raw.$ref);
      if (!used.has(name)) pending.push(name);
      node.ref = name;
    }

    variantsOf(raw, node, compact);
    children(raw, node, compact);
    constraints(raw, node);
    return node;
  }
  const defs: Record<string, SchemaNode> = {};
  while (pending.length > 0) {
    const name = pending.shift()!;
    if (used.has(name)) continue;
    used.add(name);
    const raw = schemas[name];
    if (!raw) throw new Error(`Missing schema ${name}`);
    defs[name] = compact(raw);
  }

  return defs;
}

/** The compact schema of the configuration and the settings each provider reads. */
export function generate(root: string): CompactSchema {
  const openapi = JSON.parse(
    readFileSync(`${root}rust/crates/eos-http/data/openapi.json`, "utf8"),
  ) as {
    components: { schemas: Record<string, Raw> };
  };

  const defs = definitions(openapi.components.schemas);
  const sourceDir = `${root}src/akkudoktoreos/prediction/`;
  const sources = readdirSync(sourceDir)
    .filter((name) => name.endsWith(".py"))
    .map((name) => readFileSync(sourceDir + name, "utf8"));
  return { root: "ConfigEOS", defs, providers: providerPaths(sources, defs) };
}

/** The repository root, above `web/`. */
export const repositoryRoot = fileURLToPath(new URL("../../../", import.meta.url));
const schemaFile = fileURLToPath(new URL("./schema.json", import.meta.url));

if (process.argv[1]?.endsWith("schemagen.ts")) {
  const result = generate(repositoryRoot);
  writeFileSync(schemaFile, JSON.stringify(result) + "\n");
  console.log(
    `${Object.keys(result.defs).length} models, ${Object.keys(result.providers).length} providers`,
  );
}
