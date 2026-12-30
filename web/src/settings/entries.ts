/** Names, ids and connections of the devices, rooms and areas a home has. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { entryAt } from "./catalog";
import { deepEqual, getAt, isObject, setAt } from "./draft";
import { channelsPath, keysOnlyOf, linkOf, linksPath, settingLinksPath } from "./measurements";
import { withRecommended } from "./rows";
import { entryFor, nodeAt, resolve, type Path } from "./schema";
import type { Edit } from "./sources";

export type EntryKind = "battery" | "car" | "appliance" | "inverter" | "heater" | "room" | "area";

/** The maps of things with a name of their own, and the first questions about a new one. */
const groups: Readonly<Record<string, { kind: EntryKind; first: readonly string[] }>> = {
  "devices/batteries": {
    kind: "battery",
    first: [
      "battery_profile",
      "profile_adjustment/nominal_capacity_wh",
      "profile_adjustment/max_charge_power_w",
      "profile_adjustment/max_discharge_power_w",
      "min_soc_percentage",
    ],
  },
  "devices/electric_vehicles": {
    kind: "car",
    first: [
      "battery_profile",
      "profile_adjustment/nominal_capacity_wh",
      "profile_adjustment/max_charge_power_w",
      "min_soc_percentage",
    ],
  },
  "devices/home_appliances": {
    kind: "appliance",
    first: ["consumption_wh", "duration_h", "schedule_mode"],
  },
  "devices/inverters": {
    kind: "inverter",
    first: ["inverter_profile", "profile_adjustment/nominal_power_w", "battery_id"],
  },
  "devices/heat_sources": {
    kind: "heater",
    first: [
      "kind",
      "heat_pump",
      "max_electric_power_w",
      "electric_power_measurement_key",
      "zone_ids",
    ],
  },
  "thermal/zones": {
    kind: "room",
    first: ["room_temperature_measurement_key", "outdoor_temperature_measurement_key", "comfort"],
  },
  "presence/zones": { kind: "area", first: ["measurement_key"] },
};
const groupPaths = Object.keys(groups).map((path) => path.split("/"));
const deviceGroups = groupPaths.filter(([part]) => part === "devices");

export const kindOfGroup = (path: Path): EntryKind | null =>
  path.length === 2 ? (groups[path.join("/")]?.kind ?? null) : null;
export const firstQuestions = (group: Path): readonly string[] =>
  groups[group.join("/")]?.first ?? [];

const idsAt = (draft: unknown, path: Path): string[] => {
  const found = getAt(draft, path);
  return isObject(found) ? Object.keys(found) : [];
};
/** All ids in use. One id for one thing keeps measurements, topics and names apart. */
export const takenIds = (draft: unknown): string[] =>
  groupPaths.flatMap((path) => idsAt(draft, path));

const letters: Readonly<Record<string, string>> = { ä: "ae", ö: "oe", ü: "ue", ß: "ss" };
/**
 * A new id from a name in natural language. It becomes part of entity ids in Home Assistant and of
 * MQTT topics, which allow small letters, digits and single underscores only.
 */
export function idFor(name: string, kind: EntryKind, taken: readonly string[]): string {
  const plain =
    name
      .toLowerCase()
      .replace(/[äöüß]/g, (letter) => letters[letter]!)
      .normalize("NFKD")
      .replace(/\p{M}/gu, "")
      .replace(/[^a-z0-9]+/g, "_")
      .slice(0, 40)
      .replace(/^_+|_+$/g, "") || kind;
  const used = new Set(taken.map((id) => id.toLowerCase()));
  let [id, count] = [plain, 1];
  while (used.has(id)) id = `${plain}_${++count}`;
  return id;
}

/** Leave open what the schema only fills with a 0 or an example. */
export function withoutGuesses(path: Path, value: unknown): unknown {
  if (!isObject(value)) return value;
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => {
      const at = [...path, key];
      if (typeof item === "number" && resolve(nodeAt(at) ?? {}).default === undefined)
        return [key, null];
      if (item !== "" && !isObject(item) && entryAt(at).needed) return [key, null];
      return [key, withoutGuesses(at, item)];
    }),
  );
}
/** A new device, room or area with its id and the recommended values. */
export function newEntry(group: Path, id: string): Record<string, unknown> {
  const at = [...group, id];
  const template = withoutGuesses(at, entryFor(nodeAt(group) ?? {}, id));
  const entry = withRecommended(at, template as Record<string, unknown>);
  return kindOfGroup(group) === "heater"
    ? { ...entry, kind: "heat_pump", heat_pump: { preset: null } }
    : entry;
}

const aliasPath = ["eosdash", "plan", "device_alias"] as const;
/** The longest name the server stores. */
export const longestName = 32;
/** The stored names, null when the server has no place for them. */
const aliasesOf = (draft: unknown) => {
  const found = getAt(draft, aliasPath);
  return isObject(found) ? found : null;
};

/** Where the name of an entry is stored, null where only the id names it. */
export function namePath(draft: unknown, entry: Path): Path | null {
  if (!aliasesOf(draft)) return null;
  const id = entry.at(-1)!;
  // The name belongs to the device when a room has the same id.
  if (entry[0] !== "devices" && deviceGroups.some((path) => idsAt(draft, path).includes(id)))
    return null;
  return [...aliasPath, id];
}
export function storedName(draft: unknown, entry: Path): string | null {
  const path = namePath(draft, entry);
  const name = path ? getAt(draft, path) : undefined;
  if (typeof name === "string" && name.trim()) return name.trim();
  const own = getAt(draft, [...entry, "name"]);
  return typeof own === "string" && own.trim() ? own.trim() : null;
}
/** The name for the store: not longer than the server takes, null for an empty one. */
export const nameValue = (name: string): string | null =>
  Array.from(name.trim()).slice(0, longestName).join("").trim() || null;

/** Usual short ids, which say less than the kind and a number. */
const short =
  /^(?:bat|battery|batterie|speicher|ev|car|auto|inv|inverter|wr|heat_?pump|waermepumpe|wp)[_-]?(\d*)$/i;
/** A readable name from an id: `bat1` is the first battery, `guest_room` is “Guest room”. */
export function nameFromId(id: string, general: string): string {
  const known = short.exec(id);
  if (known) return [general, known[1]].filter(Boolean).join(" ");
  const words = id.replace(/[_-]+/g, " ").trim();
  return words ? words.charAt(0).toUpperCase() + words.slice(1) : id;
}

// --- Connections ---

export interface Reference {
  /** Where the entry is used. */
  use:
    | "inverter"
    | "heater"
    | "heaterOff"
    | "room"
    | "absence"
    | "absenceGone"
    | "tracking"
    | "presenceOff"
    | "sensors"
    | "values"
    | "instructions"
    | "mqtt"
    | "drawing";
  /** The entry that uses it, if it is one with a name. */
  entry?: Path;
  edits: readonly Edit[];
}

const listAt = (draft: unknown, path: Path): unknown[] => {
  const found = getAt(draft, path);
  return Array.isArray(found) ? found : [];
};
/** An empty list stays a list: without one, MQTT publishes every device. */
const without = (list: readonly unknown[], id: string): unknown[] =>
  list.filter((item) => item !== id);
const homeAssistant = ["adapter", "homeassistant"] as const;

/** Everything that uses a device, with the edits that let go of it. */
function usesOfDevice(draft: unknown, entry: Path): Reference[] {
  const id = entry.at(-1)!;
  const found: Reference[] = [];
  for (const inverter of idsAt(draft, ["devices", "inverters"])) {
    const at = ["devices", "inverters", inverter];
    if (getAt(draft, [...at, "battery_id"]) === id && entry[1] === "batteries")
      found.push({ use: "inverter", entry: at, edits: [[[...at, "battery_id"], null]] });
  }
  const lists = [
    ["instructions", [...homeAssistant, "device_instruction_entity_ids"], `sensor.eos_${id}`],
    ["mqtt", ["adapter", "mqtt", "device_ids"], id],
  ] as const;
  for (const [use, path, member] of lists) {
    const list = listAt(draft, path);
    if (list.includes(member)) found.push({ use, edits: [[path, without(list, member)]] });
  }
  const carsPath = ["eosdash", "home", "cars"];
  const cars = listAt(draft, carsPath);
  const others = cars.filter((car) => getAt(car, ["vehicle_id"]) !== id);
  if (others.length < cars.length) found.push({ use: "drawing", edits: [[carsPath, others]] });
  return found;
}

function usesOfRoom(draft: unknown, id: string): Reference[] {
  const found: Reference[] = [];
  for (const heater of idsAt(draft, ["devices", "heat_sources"])) {
    const at = ["devices", "heat_sources", heater];
    const rooms = listAt(draft, [...at, "zone_ids"]);
    if (!rooms.includes(id)) continue;
    const rest = without(rooms, id);
    // The server refuses to plan a heating without a room.
    const off = rest.length === 0 && getAt(draft, [...at, "enabled"]) === true;
    found.push({
      use: off ? "heaterOff" : "heater",
      entry: at,
      edits: [[[...at, "zone_ids"], rest], ...(off ? [[[...at, "enabled"], false] as const] : [])],
    });
  }
  const tracking = ["thermal", "tracking"];
  if (getAt(draft, [...tracking, "zone_id"]) === id)
    found.push({
      use: "tracking",
      edits: [
        [[...tracking, "zone_id"], null],
        [[...tracking, "enabled"], false],
      ],
    });
  return found;
}

function usesOfArea(draft: unknown, id: string): Reference[] {
  const found: Reference[] = idsAt(draft, ["thermal", "zones"]).flatMap((room) => {
    const at = ["thermal", "zones", room];
    return getAt(draft, [...at, "presence_area_id"]) === id
      ? [{ use: "room" as const, entry: at, edits: [[[...at, "presence_area_id"], null]] as const }]
      : [];
  });
  const path = ["presence", "absences"];
  const absences = listAt(draft, path);
  const areas = (absence: unknown) => listAt(absence, ["zone_ids"]);
  if (absences.some((absence) => areas(absence).includes(id))) {
    // An absence without areas counts for all of them, so one for this area only has to go.
    const kept = absences.flatMap((absence) => {
      if (!areas(absence).includes(id)) return [absence];
      const rest = without(areas(absence), id);
      return rest.length > 0 ? [{ ...(absence as object), zone_ids: rest }] : [];
    });
    found.push({
      use: kept.length < absences.length ? "absenceGone" : "absence",
      edits: [[path, kept]],
    });
  }
  const provider = ["presence", "provider"];
  if (getAt(draft, provider) != null && idsAt(draft, ["presence", "zones"]).length === 1)
    found.push({ use: "presenceOff", edits: [[provider, null]] });
  return found;
}

/** The sensors and the meaning of the readings that only the entry uses. */
function sensorsOf(draft: unknown, entry: Path): Reference[] {
  const keys = keysOnlyOf(draft, entry);
  const drop = (path: Path, gone: readonly string[], empty: unknown): Edit[] => {
    const all = getAt(draft, path);
    if (!isObject(all) || !gone.some((key) => Object.hasOwn(all, key))) return [];
    const rest = Object.entries(all).filter(([key]) => !gone.includes(key));
    return [[path, rest.length ? Object.fromEntries(rest) : empty]];
  };
  const links = keys.map((key) => linkOf(draft, key) ?? key);
  const edits = [...drop(linksPath, links, null), ...drop(channelsPath, keys, {})];
  return edits.length ? [{ use: "sensors", edits }] : [];
}

/**
 * The links from settings to entities, after the entries of a list or map got another name.
 *
 * @param rename - The new name of an entry, null for one that is gone.
 */
function relinked(draft: unknown, group: Path, rename: (name: string) => string | null): Edit[] {
  const links = getAt(draft, settingLinksPath);
  if (!isObject(links)) return [];
  const found = Object.entries(links).map(([text, entity]) => {
    const path = text.split("/").filter(Boolean);
    const name = path[group.length];
    if (name === undefined || !group.every((key, index) => key === path[index]))
      return { text, entity };
    const next = rename(name);
    if (next === name) return { text, entity };
    if (next === null) return null;
    return { text: [...group, next, ...path.slice(group.length + 1)].join("/"), entity };
  });
  const kept = found.filter((link) => link !== null);
  const next = Object.fromEntries(kept.map(({ text, entity }) => [text, entity]));
  if (deepEqual(next, links)) return [];
  return [[settingLinksPath, kept.length ? next : null]];
}
const planes: Path = ["pvforecast", "planes"];
/** The connections of the roof sides after one is gone. Later sides move up. */
export const sideRemoved = (draft: unknown, index: number): Edit[] => [
  ...sensorsOf(draft, [...planes, String(index)]).flatMap(({ edits }) => edits),
  ...relinked(draft, planes, (name) =>
    Number(name) === index ? null : Number(name) > index ? String(Number(name) - 1) : name,
  ),
];
/** The connections of the roof sides after a new one took the place. */
export const sideAdded = (draft: unknown, index: number): Edit[] =>
  relinked(draft, planes, (name) => (Number(name) >= index ? String(Number(name) + 1) : name));

/** What uses the entry. It has to let go of it before the entry is removed. */
export function usesOf(draft: unknown, entry: Path): Reference[] {
  const id = entry.at(-1)!;
  const uses =
    entry[0] === "devices"
      ? usesOfDevice(draft, entry)
      : entry[0] === "thermal"
        ? usesOfRoom(draft, id)
        : usesOfArea(draft, id);
  const values = relinked(draft, entry.slice(0, -1), (name) => (name === id ? null : name));
  return [
    ...uses,
    ...sensorsOf(draft, entry),
    ...(values.length ? [{ use: "values" as const, edits: values }] : []),
  ];
}

/** All edits that remove an entry, its name and the connections to it. */
export function removal(draft: unknown, base: unknown, entry: Path): Edit[] {
  const id = entry.at(-1)!;
  const group = entry.slice(0, -1);
  const drop = (path: Path): Edit => {
    const { [id]: _gone, ...rest } = getAt(draft, path) as Record<string, unknown>;
    // The last one of what was never stored leaves no edit behind.
    const stored = getAt(base, path);
    return [path, Object.keys(rest).length === 0 && !isObject(stored) ? (stored ?? null) : rest];
  };
  const name = namePath(draft, entry);
  return [
    ...usesOf(draft, entry).flatMap(({ edits }) => edits),
    ...(name && getAt(draft, name) !== undefined ? [drop(aliasPath)] : []),
    drop(group),
  ];
}

/** The devices, rooms and areas that the draft no longer has. */
const removedEntries = (settings: unknown, draft: unknown): Path[] =>
  groupPaths.flatMap((group) => {
    const left = idsAt(draft, group);
    return idsAt(settings, group)
      .filter((id) => !left.includes(id))
      .map((id) => [...group, id]);
  });

/** The settings without the other entries that the draft no longer has. */
const withoutOthers = (settings: unknown, draft: unknown, entry: Path): unknown =>
  removedEntries(settings, draft)
    .filter((other) => !deepEqual(other, entry))
    .reduce(
      (next, other) =>
        removal(next, next, other).reduce((all, [path, value]) => setAt(all, path, value), next),
      settings,
    );

/**
 * The edits that give an entry back what its removal took from the draft: its name, sensors and
 * connections. What other edits did to the same lists stays, and so do other removals.
 *
 * @param before - The settings with the entry and everything that used it.
 * @param server - The settings in effect. A sensor or name that they still have is newer.
 */
export function restored(
  draft: unknown,
  before: unknown,
  entry: Path,
  server: unknown = before,
): Edit[] {
  if (!kindOfGroup(entry.slice(0, -1))) return [];
  const base = withoutOthers(before, draft, entry);
  return removal(base, base, entry)
    .slice(0, -1)
    .flatMap(([path, without]): Edit[] => {
      const [had, now] = [getAt(base, path), getAt(draft, path)];
      if (isObject(had)) {
        const left = isObject(without) ? without : {};
        const own = Object.entries(had)
          .filter(([key]) => !Object.hasOwn(left, key))
          .map(([key, value]) => [key, getAt(server, [...path, key]) ?? value] as const);
        return [[path, { ...Object.fromEntries(own), ...(isObject(now) ? now : {}) }]];
      }
      const [all, others, current] = [had, without, now].map((list) =>
        Array.isArray(list) ? (list as unknown[]) : null,
      );
      const isIn = (list: readonly unknown[], item: unknown) =>
        list.some((other) => deepEqual(other, item));
      if (all && others?.every((item) => isIn(all, item))) {
        const [kept, present] = [all.filter((item) => !isIn(others, item)), current ?? []];
        const known = all.filter((item) => isIn(kept, item) || isIn(present, item));
        return [[path, [...known, ...present.filter((item) => !isIn(all, item))]]];
      }
      return deepEqual(now, without) ? [[path, had ?? null]] : [];
    });
}

/** The batteries that no inverter charges. The server refuses to plan with one. */
export const looseBatteries = (draft: unknown): string[] => {
  const connected = idsAt(draft, ["devices", "inverters"]).map((id) =>
    getAt(draft, ["devices", "inverters", id, "battery_id"]),
  );
  return idsAt(draft, ["devices", "batteries"]).filter((id) => !connected.includes(id));
};
export const freeInverters = (draft: unknown): string[] =>
  idsAt(draft, ["devices", "inverters"]).filter(
    (id) => !getAt(draft, ["devices", "inverters", id, "battery_id"]),
  );

/** Names of entries in the language of the page. */
export function useNames(draft: () => unknown) {
  const { t } = useI18n();
  const nameOf = (entry: Path): string => {
    const kind = kindOfGroup(entry.slice(0, -1));
    const id = entry.at(-1) ?? "";
    if (!kind) return id;
    const pump = kind === "heater" && getAt(draft(), [...entry, "kind"]) === "heat_pump";
    return (
      storedName(draft(), entry) ??
      nameFromId(id, t(`settings.source.kinds.${pump ? "heatPump" : kind}.one`))
    );
  };
  /** Names by device id, for a value that is only the id. */
  const devices = computed(
    () =>
      new Map(
        deviceGroups.flatMap((path) =>
          idsAt(draft(), path).map((id) => [id, nameOf([...path, id])] as const),
        ),
      ),
  );
  return { nameOf, deviceName: (id: string) => devices.value.get(id) ?? id };
}
