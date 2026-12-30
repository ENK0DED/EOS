/** Settings of a heat distribution that the server only takes together. */
import { getAt, isObject } from "../draft";
import type { FieldProblem, Path } from "../schema";

export type TogetherProblem =
  /** `other` is the path text of the setting this one belongs to or excludes. */
  | { code: `together.${"needed" | "either" | "both" | "unused"}`; other: string }
  | { code: "together.taken" | "together.gone" };

const [conductance, flow, sourceFlow, heat] = [
  "transfer_conductance_w_per_k",
  "transfer_mass_flow_kg_per_s",
  "source_mass_flow_kg_per_s",
  "fluid_specific_heat_j_per_kg_k",
];
const isDistribution = (path: Path) =>
  path[0] === "thermal" && path[1] === "zones" && path[3] === "distribution";

/** What the server would refuse about the settings of one object as a whole. */
export function apart(path: Path, value: unknown): FieldProblem[] {
  if (!isDistribution(path) || !isObject(value)) return [];
  const has = (key: string) => value[key] != null;
  const pair = (
    key: string,
    code: "needed" | "either" | "both" | "unused",
    other: string,
  ): FieldProblem => ({
    path: [...path, key],
    problem: { code: `together.${code}`, other: [...path, other].join("/") },
  });
  if (path.length === 5 && path[4] === "buffer") {
    if (!has(conductance) && !has(flow)) return [pair(conductance, "either", flow)];
    if (has(conductance) && has(flow)) return [pair(flow, "both", conductance)];
    if (has(flow) && !has(heat)) return [pair(heat, "needed", flow)];
    return has(conductance) && has(heat) ? [pair(heat, "unused", conductance)] : [];
  }
  if (path.length !== 4) return [];
  if (value.kind === "water")
    return has(sourceFlow) && !has(heat) ? [pair(heat, "needed", sourceFlow)] : [];
  if (value.kind !== "air" || !Array.isArray(value.fan_levels)) return [];
  const names = (value.fan_levels as unknown[]).map((level) => getAt(level, ["level_id"]));
  const usual = value.default_fan_level_id;
  return [
    ...names.flatMap((name, index): FieldProblem[] =>
      name && names.indexOf(name) < index
        ? [
            {
              path: [...path, "fan_levels", String(index), "level_id"],
              problem: { code: "together.taken" },
            },
          ]
        : [],
    ),
    ...(usual && !names.includes(usual)
      ? [
          {
            path: [...path, "default_fan_level_id"],
            problem: { code: "together.gone" },
          } satisfies FieldProblem,
        ]
      : []),
  ];
}

/** The same for every object around a setting. */
export const apartAround = (draft: unknown, path: Path): FieldProblem[] =>
  path.slice(0, -1).flatMap((_, index) => {
    const at = path.slice(0, index + 1);
    return apart(at, getAt(draft, at));
  });
