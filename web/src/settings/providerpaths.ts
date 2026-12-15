/** Discover configuration reads in the reference prediction providers. */
import type { CompactSchema } from "./schema";

/** Collect each provider's own fields before resolving inheritance across source files. */
function discover(sources: readonly string[]) {
  const providers: Record<string, string[]> = {};
  const bases: Record<string, string> = {};
  const classIds: Record<string, string> = {};
  for (const text of sources) {
    for (const block of text.split(/^(?=class )/m)) {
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

  return { providers, bases, classIds };
}

const sectionOf = (path: string): string => path.slice(0, path.indexOf("/"));

/** Keep known configuration paths. A subclass replaces each section it reads itself. */
export function providerPaths(
  sources: readonly string[],
  defs: CompactSchema["defs"],
): CompactSchema["providers"] {
  const { providers, bases, classIds } = discover(sources);
  const resolved = new Set<string>();
  function inherit(id: string) {
    if (resolved.has(id)) return;
    resolved.add(id);
    const parent = classIds[bases[id]!];
    if (!parent || parent === id) return;
    inherit(parent);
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

  for (const id of Object.keys(providers)) inherit(id);
  for (const id of Object.keys(providers)) providers[id] = providers[id]!.filter(known);
  return providers;
}
