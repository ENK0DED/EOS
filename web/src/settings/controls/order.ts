/** Pairs of settings that the server only takes in the right order. */
import { getAt, isObject, touches } from "../draft";
import { nodeAt, resolve, type FieldProblem, type Path } from "../schema";

export type OrderProblem = {
  code: `order.${"most" | "least" | "under" | "over" | "before" | "after"}`;
  /** The path text of the setting on the other side. */
  other: string;
};
/** `strict` settings may not be equal, and the times of a pair are never equal either. */
type Pair = readonly [low: string, high: string, kind?: "strict" | "time"];
const temperatures: readonly Pair[] = [["min_temperature_c", "max_temperature_c"]];
const battery: readonly Pair[] = [
  ["min_soc_percentage", "max_soc_percentage"],
  ["min_soc_percentage", "reserve_soc_percentage"],
  ["reserve_soc_percentage", "max_soc_percentage"],
  ["min_charge_power_w", "profile_adjustment/max_charge_power_w"],
  ["profile_adjustment/full_charge_detect_percentage", "full_charge_soc_percentage"],
];
const factors: Pair = ["calibration_min_factor", "calibration_max_factor"];
const pairs: Readonly<Record<string, readonly Pair[]>> = {
  "devices/batteries/*": battery,
  "devices/electric_vehicles/*": battery,
  "devices/home_appliances/*": [["earliest_start_datetime", "deadline_datetime", "time"]],
  "devices/heat_sources/*": [["min_electric_power_w", "max_electric_power_w"]],
  "devices/heat_sources/*/heat_pump/heating_curve": [
    ["design_outdoor_temperature_c", "heating_limit_outdoor_temperature_c", "strict"],
    ["min_flow_temperature_c", "max_flow_temperature_c"],
  ],
  "devices/heat_sources/*/heat_pump/custom_profile": [
    ["minimum_operating_outdoor_temperature_c", "maximum_operating_outdoor_temperature_c"],
  ],
  "devices/heat_sources/*/heat_pump/defrost": [
    ["frost_zone_full_below_c", "frost_zone_end_c", "strict"],
    ["frost_humidity_gate_start_percent", "frost_humidity_gate_full_percent", "strict"],
  ],
  "thermal/zones/*/comfort": [
    ["min_temperature_c", "target_temperature_c"],
    ["target_temperature_c", "max_temperature_c"],
  ],
  "thermal/zones/*/unoccupied_comfort": [
    ["min_temperature_c", "target_temperature_c"],
    ["target_temperature_c", "max_temperature_c"],
  ],
  "thermal/zones/*/distribution/air_temperature_bounds": temperatures,
  "thermal/zones/*/distribution/water_temperature_bounds": temperatures,
  "thermal/zones/*/distribution/emitter_temperature_bounds": temperatures,
  "thermal/zones/*/distribution/buffer/temperature_bounds": temperatures,
  "presence/absences/*": [["start", "end", "time"]],
  "pvforecast/akkudoktor": [factors],
  "pvforecast/adaptive": [
    factors,
    ["min_training_days", "learning_days"],
    ["min_validation_days", "validation_days"],
  ],
};
const isMember = (path: Path) =>
  /^(devices|thermal|presence)$/.test(path[0] ?? "") && path.length > 2;
const pairsOf = (path: Path): readonly Pair[] =>
  pairs[path.map((key, index) => (index === 2 && isMember(path) ? "*" : key)).join("/")] ?? [];

const zoned = /(?:z|[+-]\d{2}:?\d{2})$/i;
/** Without a zone as if in UTC: the browser may be in another one, with a clock change of its own. */
const momentOf = (text: string) =>
  Date.parse(zoned.test(text) ? text : `${text.trim().replace(" ", "T")}Z`);
/** Whether both values are known and in the wrong order. */
function isWrong(low: unknown, high: unknown, kind?: Pair[2]): boolean {
  if (kind === "time") {
    if (typeof low !== "string" || typeof high !== "string") return false;
    // A time without a zone is one of the home and cannot be compared with one that has a zone.
    return zoned.test(low) === zoned.test(high) && momentOf(low) >= momentOf(high);
  }
  if (typeof low !== "number" || typeof high !== "number") return false;
  return kind === "strict" ? low >= high : low > high;
}

/** The pairs of the object that are in the wrong order, each with the problem of both sides. */
export function disordered(path: Path, value: unknown): [low: FieldProblem, high: FieldProblem][] {
  return pairsOf(path).flatMap(([low, high, kind]) => {
    const side = (key: string) => {
      const at = [...path, ...key.split("/")];
      const own = getAt(value, key.split("/"));
      // Only what is left out has the preset. An empty value sets no limit.
      return { at, value: own === undefined ? resolve(nodeAt(at) ?? {}).default : own };
    };
    const [lower, upper] = [side(low), side(high)];
    if (!isWrong(lower.value, upper.value, kind)) return [];
    const [down, up] = (
      { time: ["before", "after"], strict: ["under", "over"], loose: ["most", "least"] } as const
    )[kind ?? "loose"];
    return [
      [
        { path: lower.at, problem: { code: `order.${down}`, other: upper.at.join("/") } },
        { path: upper.at, problem: { code: `order.${up}`, other: lower.at.join("/") } },
      ],
    ];
  });
}

/** The order problems of a changed value with the settings around it. */
export function disorderedAround(draft: unknown, path: Path): FieldProblem[] {
  return path.slice(0, -1).flatMap((_, index) => {
    const at = path.slice(0, index + 1);
    const value = getAt(draft, at);
    if (!isObject(value)) return [];
    return disordered(at, value)
      .flat()
      .filter((side) => touches(side, path));
  });
}
