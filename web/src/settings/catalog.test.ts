import { describe, expect, it } from "vitest";
import { catalog, patternOf, providers } from "./catalog";
import { everyRow, rowsOf } from "./rows";
import { kindOf, resolve, rootNode, schema, type SchemaNode } from "./schema";
import { blockRows, sectionOf, sections } from "./sections";

/** Every setting of the schema by its catalog key. */
function settingsOf(node: SchemaNode, key = "", depth = 0): [string, SchemaNode][] {
  const resolved = resolve(node);
  if (resolved.readOnly || depth > 12) return [];
  const below = [
    ...Object.entries(resolved.props ?? {}),
    ...[resolved.map, resolved.items].flatMap((item) => (item ? [["*", item] as const] : [])),
    ...(resolved.anyOf ?? []).flatMap((variant) => Object.entries(resolve(variant).props ?? {})),
  ];
  return [
    ...(key ? [[key, resolved] as [string, SchemaNode]] : []),
    ...below.flatMap(([name, child]) =>
      settingsOf(child, key ? `${key}/${name}` : name, depth + 1),
    ),
  ];
}
const settings = settingsOf(rootNode());

describe("catalog", () => {
  it("names and explains every setting and every value in both languages", () => {
    const problems = settings.flatMap(([key, node]) => {
      const entry = catalog[key];
      if (!entry) return [`${key}: no entry`];
      const texts = [entry, ...Object.values(entry.options ?? {})].flatMap((item) => [
        item.label?.en,
        item.label?.de,
        item.help?.en,
        item.help?.de,
      ]);
      const missing = (node.enum ?? []).filter(
        (value) => value !== null && !entry.options?.[String(value)] && node.enum!.length > 1,
      );
      return [
        ...(texts.every(Boolean) ? [] : [`${key}: text missing`]),
        ...missing.map((value) => `${key}: no name for ${value}`),
      ];
    });
    expect(problems).toEqual([]);
  });

  it("shows no internal names", () => {
    const internal = /[a-z][A-Z][a-z]|[A-Za-z]_[A-Za-z]/;
    const brands = /PVForecast|OpenAPI|openHAB|evcc|ioBroker|PVLib|PVNode|kWh|UltraSource|GoodWe/g;
    const labels = [...Object.entries(catalog), ...Object.entries(providers)].flatMap(
      ([key, entry]) =>
        [entry, ...Object.values("options" in entry ? (entry.options ?? {}) : {})].flatMap((item) =>
          [item.label?.en, item.label?.de].map((label) => `${key}: ${label}`),
        ),
    );
    expect(
      labels.filter((text) =>
        internal.test(text.slice(text.indexOf(": ") + 2).replace(brands, "")),
      ),
    ).toEqual([]);
  });

  it("names every provider", () => {
    expect(
      Object.keys(schema.providers).filter((id) => !id.endsWith("Provider") && !providers[id]),
    ).toEqual([]);
  });
});

describe("pages", () => {
  it("show every setting exactly once", () => {
    const shown = sections.flatMap(({ blocks }) => blocks.flatMap(blockRows));
    const keys = shown.map((row) => patternOf(row.path));
    const all = Object.keys(rootNode().props ?? {})
      .flatMap((part) => rowsOf([part]))
      .map((row) => patternOf(row.path));
    expect(keys.toSorted()).toEqual([...new Set(keys)].toSorted());
    const parts = sections.flatMap(({ blocks }) => blocks.map(({ path }) => path.join("/")));
    expect(all.filter((key) => !keys.includes(key) && !parts.includes(key))).toEqual([]);
  });

  it("find the page of a setting inside an entry", () => {
    expect(sectionOf(["devices", "batteries", "bat1", "min_soc_percentage"])).toBe("battery");
    expect(sectionOf(["prediction", "keep_price_history"])).toBe("prices");
    expect(sectionOf(["pvforecast", "planes", "0", "surface_tilt"])).toBe("solar");
  });

  it("search the settings of present entries too", () => {
    const draft = { devices: { batteries: { bat1: { device_id: "bat1" } } } };
    const paths = everyRow(draft, ["devices"]).map((row) => row.path.join("/"));
    expect(paths).toContain("devices/batteries/bat1/min_soc_percentage");
    expect(kindOf(resolve(rootNode()))).toBe("object");
  });
});
