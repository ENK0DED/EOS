/** What the server would refuse about own data and tables, before they are saved. */
import { entryAt } from "../catalog";
import type { Path, SchemaNode } from "../schema";
import { readImport, seriesFor } from "./importdata";
import { columnsOf, pointProblem, type Point, type PointProblem } from "./points";

type ImportProblem = "form" | "list" | "values" | "lengths";
export type ContentProblem =
  | { code: "json" | "negative" }
  | { code: `import.${ImportProblem}`; name?: string }
  | { code: `points.${PointProblem}` };

/** The tables whose rules the server checks. */
const tables =
  /^(soc_value_steps|dc_to_ac_efficiency_curve|cop_points|thermal_(max|min)_points|operating_points)$/;
const refused: readonly string[] = ["form", "list", "values", "lengths"] satisfies ImportProblem[];

/** The members that the object cannot be saved without, though the schema lets them be empty. */
export function openMembers(path: Path, value: Readonly<Record<string, unknown>>): string[] {
  const text = path.join("/");
  if (/^pvforecast\/planes\/\d+$/.test(text)) {
    // Panels that follow the sun in both directions have no tilt of their own.
    const needed =
      value.trackingtype === 2 ? ["surface_azimuth"] : ["surface_tilt", "surface_azimuth"];
    return needed.filter((key) => value[key] == null);
  }
  if (/^devices\/heat_sources\/[^/]+\/heat_pump$/.test(text))
    return value.preset == null && value.custom_profile == null ? ["preset"] : [];
  const empty = (key: string) => {
    const own = value[key];
    return own == null || (typeof own === "object" && Object.keys(own).length === 0);
  };
  if (text === "presence") return value.provider != null && empty("zones") ? ["zones"] : [];
  // A run needs its electricity and its length, or its power over time.
  if (/^devices\/home_appliances\/[^/]+$/.test(text))
    return empty("load_profile_power_w")
      ? ["consumption_wh", "duration_h"].filter((key) => value[key] === null)
      : [];
  // What turns the readings into energy.
  if (path.length === 3 && path[0] === "measurement" && path[1] === "channels") {
    const needed: Readonly<Record<string, readonly string[]>> = {
      power: ["integration_method", "max_gap_seconds"],
      interval_energy: ["interval_seconds", "timestamp_reference"],
    };
    return (needed[String(value.quantity)] ?? []).filter((key) => value[key] == null);
  }
  if (value.enabled !== true) return [];
  if (/^thermal\/zones\/[^/]+$/.test(text))
    return ["room_temperature_measurement_key", "comfort", "model_reference"].filter(empty);
  if (/^devices\/heat_sources\/[^/]+$/.test(text)) return ["zone_ids"].filter(empty);
  return text === "thermal/tracking" ? ["zone_id"].filter(empty) : [];
}

/** Only what is wrong for certain. The server stores own data unread, and every forecast fails later. */
export function contentProblem(
  path: Path,
  node: SchemaNode,
  value: unknown,
): ContentProblem | null {
  const key = path.at(-1) ?? "";
  if (key === "import_json" && typeof value === "string" && value.trim()) {
    const reading = readImport(value, seriesFor(path));
    if (!("problem" in reading)) return null;
    const { problem } = reading;
    if (problem.code === "syntax") return { code: "json" };
    if (!refused.includes(problem.code)) return null;
    return {
      code: `import.${problem.code as ImportProblem}`,
      name: "name" in problem ? problem.name : undefined,
    };
  }
  if (key === "penalties" && value !== null && typeof value === "object") {
    const known = Object.keys(entryAt([...path, "*"]).options ?? {});
    const wrong = Object.entries(value).some(
      ([name, item]) => known.includes(name) && !(item !== "" && Number(item) >= 0),
    );
    return wrong ? { code: "negative" } : null;
  }
  if (key === "load_profile_power_w" && Array.isArray(value))
    return value.some((power) => power < 0) ? { code: "negative" } : null;
  if (!tables.test(key) || !Array.isArray(value)) return null;
  const problem = pointProblem(path, value as readonly Point[], columnsOf(node));
  return problem && { code: `points.${problem}` };
}
