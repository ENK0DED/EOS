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
  /** The name of the entry, its ID while it has none. */
  name: string;
  /** The kind of entry, as in the messages. */
  kind: string;
  value: unknown;
}
export function membersOf(draft: unknown, group: Group): Member[] {
  return parts[group].flatMap((path) => {
    const entries = getAt(draft, path);
    if (entries === null || typeof entries !== "object") return [];
    const kind = group === "areas" ? "areas" : path.at(-1)!;
    return Object.entries(entries).map(([key, value]) => {
      const own = getAt(value, [kind === "zones" ? "zone_id" : "device_id"]);
      const id = typeof own === "string" && own ? own : key;
      const name = getAt(value, ["name"]);
      return { id, name: typeof name === "string" && name ? name : id, kind, value };
    });
  });
}
