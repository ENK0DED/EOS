// Generates schema.json from the checked-in OpenAPI document and the provider sources:
// bun src/settings/schemagen.ts && bun --bun oxfmt --write src/settings/schema.json
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { CompactSchema, SchemaNode } from "./schema";

type Raw = Record<string, unknown>;

/** The compact schema of the configuration and the settings each provider reads. */
export function generate(root: string): CompactSchema {
  const openapi = JSON.parse(
    readFileSync(`${root}rust/crates/eos-http/data/openapi.json`, "utf8"),
  ) as {
    components: { schemas: Record<string, Raw> };
  };
  const schemas = openapi.components.schemas;
  const used = new Set<string>();
  const pending = ["ConfigEOS"];

  const refName = (ref: string): string => ref.slice(ref.lastIndexOf("/") + 1);
  const scalar = (value: unknown): boolean =>
    value === null || ["string", "number", "boolean"].includes(typeof value);

  function compact(raw: Raw): SchemaNode {
    const node: SchemaNode = {};
    if (typeof raw.$ref === "string") {
      const name = refName(raw.$ref);
      if (!used.has(name)) pending.push(name);
      node.ref = name;
    }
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

  // The settings each provider reads, from `self.config.<section>.<key>` in its class.
  const sourceDir = `${root}src/akkudoktoreos/prediction/`;
  const providers: Record<string, string[]> = {};
  const bases: Record<string, string> = {};
  const classIds: Record<string, string> = {};
  for (const file of readdirSync(sourceDir).filter((name) => name.endsWith(".py"))) {
    const text = readFileSync(sourceDir + file, "utf8");
    for (const block of text.split(/^(?=class )/m).slice(1)) {
      const head = /^class (\w+)\(([^)]*)\)/.exec(block);
      const id = /def provider_id[\s\S]*?return "(\w+)"/.exec(block)?.[1];
      if (!head || !id) continue;
      classIds[head[1]!] = id;
      bases[id] = head[2]!.split(",")[0]!.trim();
      const paths = new Set(
        [...block.matchAll(/self\.config\.(\w+)\.(\w+)/g)].map(
          (match) => `${match[1]}/${match[2]}`,
        ),
      );
      providers[id] = [...new Set([...(providers[id] ?? []), ...paths])].sort();
    }
  }
  const sectionOf = (path: string): string => path.slice(0, path.indexOf("/"));
  for (const [id, base] of Object.entries(bases)) {
    const parent = classIds[base];
    if (!parent || parent === id) continue;
    // A subclass that reads settings of a section itself replaces what its base reads there.
    const own = new Set(
      providers[id]!.filter((path) => !path.endsWith("/provider")).map(sectionOf),
    );
    const inherited = providers[parent]!.filter((path) => !own.has(sectionOf(path)));
    providers[id] = [...new Set([...providers[id]!, ...inherited])].sort();
  }
  const known = (path: string): boolean => {
    const [section, key] = path.split("/");
    const ref = defs.ConfigEOS!.props?.[section!]?.ref;
    return ref !== undefined && defs[ref]?.props?.[key!] !== undefined;
  };
  for (const id of Object.keys(providers)) providers[id] = providers[id]!.filter(known);

  const result: CompactSchema = { root: "ConfigEOS", defs, providers };
  return result;
}

/** The repository root, above `web/`. */
export const repositoryRoot = fileURLToPath(new URL("../../../", import.meta.url));
export const schemaFile = fileURLToPath(new URL("./schema.json", import.meta.url));

if (process.argv[1]?.endsWith("schemagen.ts")) {
  const result = generate(repositoryRoot);
  writeFileSync(schemaFile, JSON.stringify(result) + "\n");
  console.log(
    `${Object.keys(result.defs).length} models, ${Object.keys(result.providers).length} providers`,
  );
}
