/** The devices, rooms and presence areas that a setting can point to. */
import { getAt } from "../draft";
import type { Path } from "../schema";
import type { SectionId } from "../sections";

/** The start of every entity that Wattwerk creates in Home Assistant. */
export const ownPrefix = "sensor.eos_";

export type Group = "batteries" | "electric_vehicles" | "devices" | "zones" | "areas";

/** Which entries fit, by the end of the path. An index of a list does not count. */
export function groupOf(path: Path): Group | null {
  const keys = path.filter((key) => !/^\d+$/.test(key));
  const field = keys.at(-1);
  if (field === "vehicle_id") return "electric_vehicles";
  if (field === "battery_id")
    return keys[1] === "electric_vehicles" ? "electric_vehicles" : "batteries";
  if (field === "device_ids") return "devices";
  if (field === "presence_area_id") return "areas";
  if (field === "zone_ids") return keys[0] === "presence" ? "areas" : "zones";
  return field === "zone_id" ? "zones" : null;
}

/** The page where such an entry is added. */
export const pageOf: Readonly<Record<Group, SectionId>> = {
  batteries: "battery",
  electric_vehicles: "car",
  devices: "battery",
  zones: "heating",
  areas: "presence",
};
const parts: Readonly<Record<Group, readonly Path[]>> = {
  batteries: [["devices", "batteries"]],
  electric_vehicles: [["devices", "electric_vehicles"]],
  // A plan has instructions for these.
  devices: [
    ["devices", "batteries"],
    ["devices", "electric_vehicles"],
    ["devices", "home_appliances"],
    ["devices", "inverters"],
    ["devices", "heat_sources"],
  ],
  zones: [["thermal", "zones"]],
  areas: [["presence", "zones"]],
};

export interface Member {
  id: string;
  name: string;
  /** The kind of entry, as in the messages. */
  kind: string;
  value: unknown;
}
export function membersOf(draft: unknown, group: Group, nameOf: (entry: Path) => string): Member[] {
  return parts[group].flatMap((path) => {
    const entries = getAt(draft, path);
    if (entries === null || typeof entries !== "object") return [];
    const kind = group === "areas" ? "areas" : path.at(-1)!;
    return Object.entries(entries).map(([key, value]) => {
      const own = getAt(value, [kind === "zones" ? "zone_id" : "device_id"]);
      const id = typeof own === "string" && own ? own : key;
      return { id, name: nameOf([...path, key]), kind, value };
    });
  });
}

/** The devices that have a plan result with this ending. */
const resultsFor: readonly (readonly [ending: RegExp, kinds: readonly string[]])[] = [
  [/^_soc_factor$/, ["batteries", "electric_vehicles"]],
  [/^_energy_wh$/, ["electric_vehicles", "home_appliances"]],
  [/^_pv_charge_limit_w$/, ["batteries"]],
  [/^_idle_op_/, ["batteries", "electric_vehicles"]],
  [/^_(self_consumption|non_export|forced_charge|grid_support_export)_op_/, ["batteries"]],
  [/^_grid_support_import_op_/, ["electric_vehicles"]],
  [/^_(run|off)_op_/, ["home_appliances"]],
];
/**
 * The names of the plan results of this home. A pattern such as `<device>_soc_factor` stands for
 * one result of each device that has it. Results that no plan fills are left out.
 */
export const resultsOf = (
  devices: readonly Pick<Member, "id" | "kind">[],
  patterns: readonly string[],
): string[] =>
  patterns.flatMap((pattern) => {
    const [, ending] = pattern.split("<device>");
    if (ending === undefined) return [pattern];
    const kinds = resultsFor.find(([known]) => known.test(ending))?.[1] ?? [];
    return devices.filter(({ kind }) => kinds.includes(kind)).map(({ id }) => id + ending);
  });
