/** Vite plugin that lists where the app uses each component, for the component gallery. */
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import { parse } from "vue/compiler-sfc";

/** One component tag in a template. */
export interface Use {
  tag: string;
  /** Path below `src`. */
  file: string;
  /** The possible values of `variant` and `size`. Empty when they come from data. */
  looks: Partial<Record<"variant" | "size", string[]>>;
}

type Element = NonNullable<ReturnType<typeof parse>["descriptor"]["template"]>["ast"];
type Node = NonNullable<Element>["children"][number];

function usesIn(node: Node, file: string): Use[] {
  if (!("tag" in node)) return [];
  const own: Use = { tag: node.tag, file, looks: {} };
  for (const prop of node.props) {
    const name =
      prop.type === 6 ? prop.name : prop.arg && "content" in prop.arg && prop.arg.content;
    if (name !== "variant" && name !== "size") continue;
    if (prop.type === 6) own.looks[name] = [prop.value?.content ?? ""];
    else {
      // Both branches of `danger ? 'destructive' : 'default'` count, the compared texts do not.
      const code = prop.exp && "content" in prop.exp ? prop.exp.content : "";
      own.looks[name] = Array.from(code.matchAll(/[?:]\s*'([\w-]+)'/g), (match) => match[1]!);
    }
  }
  return [
    ...(/^[A-Z]/.test(node.tag) ? [own] : []),
    ...node.children.flatMap((child) => usesIn(child, file)),
  ];
}

/** Every component use in the template of one file. */
export function listUses(code: string, file: string): Use[] {
  const { template } = parse(code, { filename: file }).descriptor;
  return template?.ast?.children.flatMap((node) => usesIn(node, file)) ?? [];
}

/** Provide the uses in all files below `src`, without the gallery itself, as `virtual:uses`. */
export function componentUses(): Plugin {
  const id = "virtual:uses";
  const root = fileURLToPath(new URL("./src/", import.meta.url));
  return {
    name: "wattwerk-uses",
    resolveId: (source) => (source === id ? "\0" + id : undefined),
    load(module) {
      if (module !== "\0" + id) return;
      const uses = readdirSync(root, { recursive: true, encoding: "utf8" })
        .filter((file) => file.endsWith(".vue") && !file.startsWith("gallery/"))
        .sort()
        .flatMap((file) => {
          this.addWatchFile(root + file);
          return listUses(readFileSync(root + file, "utf8"), file);
        });
      return `export default ${JSON.stringify(uses)}`;
    },
  };
}
