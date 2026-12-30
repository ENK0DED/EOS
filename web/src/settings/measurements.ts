/**
 * One answer to "Which sensor measures this?" for a setting that holds a measurement key.
 *
 * A measured value has a key, under which its readings are stored, and a source: an entity of Home
 * Assistant or a program. The functions here turn an answer into the edits of all settings that
 * belong to it: the key, the link from the key to the entity, and what the readings mean.
 */
import type { HomeAssistantEntity } from "@/api";
import { deepEqual, getAt } from "./draft";
import { converts, isSilent, numberOf, type Purpose, type StoredUnit } from "./home";
import type { Path } from "./schema";

export type Edit = readonly [path: Path, value: unknown];

const homeAssistant = ["adapter", "homeassistant"];
/** Links from a measurement key to the entity that supplies it. */
export const linksPath: Path = [...homeAssistant, "device_measurement_entity_ids"];
/** Links from a setting to the entity that decides it. */
export const settingLinksPath: Path = [...homeAssistant, "config_entity_ids"];
export const channelsPath: Path = ["measurement", "channels"];
/** The meters: the entities with the keys of the same kind. */
export const meters = {
  load: "load_emr",
  solar: "pv_production_emr",
  import: "grid_import_emr",
  export: "grid_export_emr",
} as const;
export type Meter = keyof typeof meters;
export const meterEntities = (meter: Meter): Path => [
  ...homeAssistant,
  `${meters[meter]}_entity_ids`,
];
export const meterKeys = (meter: Meter): Path => ["measurement", `${meters[meter]}_keys`];
const allMeters = Object.keys(meters) as Meter[];
export const meterOf = (path: Path): Meter | undefined =>
  allMeters.find((meter) =>
    [meterEntities(meter), meterKeys(meter)].some((own) =>
      own.every((key, index) => key === path[index]),
    ),
  );

/** The setting that a meter list shows together with its own. */
export function companionOf(path: Path): Path | undefined {
  const meter = meterOf(path);
  return meter && path[0] === "adapter" ? meterKeys(meter) : undefined;
}

/** The setting whose control shows this one on a page. */
export function ownerOf(path: Path): Path | undefined {
  const meter = meterOf(path);
  return meter && path[0] === "measurement" ? meterEntities(meter) : undefined;
}

type Json = Readonly<Record<string, unknown>>;
const objectAt = (draft: unknown, path: Path): Json => {
  const value = getAt(draft, path);
  return value !== null && typeof value === "object" ? (value as Json) : {};
};
export const listAt = (draft: unknown, path: Path): string[] => {
  const value = getAt(draft, path);
  return Array.isArray(value) ? value.filter((item) => typeof item === "string") : [];
};
const textAt = (draft: unknown, path: Path): string | null => {
  const value = getAt(draft, path);
  return typeof value === "string" && value !== "" ? value : null;
};

/** What the readings under a key mean. The server needs it where nothing else says so. */
type Meaning = "power" | "signal";
interface Kind {
  purpose: Purpose;
  /** The end of a new key. `-w`, `-degc` and `-soc-factor` make the connection convert the unit. */
  ending: string;
  meaning?: Meaning;
  /** The key while the setting is empty. */
  derived?: (id: string) => string;
}

const temperature = (ending: string): Kind => ({
  purpose: "temperature",
  ending: `${ending}-temperature-degc`,
});
const learning = (prefix: string): Record<string, Kind> => ({
  [`${prefix}measurement_key`]: { purpose: "power", ending: "pv-power-w", meaning: "power" },
  [`${prefix}curtailment_key`]: { purpose: "flag", ending: "pv-throttled", meaning: "signal" },
  [`${prefix}learning_guard_key`]: {
    purpose: "charge",
    ending: "pv-learning-soc-factor",
    meaning: "signal",
  },
});
const below = (prefix: string, kinds: Readonly<Record<string, Kind>>): [string, Kind][] =>
  Object.entries(kinds).map(([key, kind]) => [`${prefix}/${key}`, kind]);
const battery = {
  "capacity_estimation/power_key": { purpose: "power", ending: "dc-power-w", meaning: "power" },
  full_charge_completed_measurement_key: {
    purpose: "counter",
    ending: "full-charge-completed",
    derived: (id: string) => `${id}-full-charge-completed`,
  },
} satisfies Record<string, Kind>;

/** The settings that hold a measurement key, by their catalog key. */
const kinds: Readonly<Record<string, Kind>> = Object.fromEntries([
  ...below("devices/batteries/*", battery),
  ...below("devices/electric_vehicles/*", battery),
  ...below("devices/home_appliances/*", {
    cycles_completed_measurement_key: {
      purpose: "counter",
      ending: "cycles_completed",
      derived: (id) => `${id}.cycles_completed`,
    },
    run_started_measurement_key: {
      purpose: "counter",
      ending: "run_started_at",
      derived: (id) => `${id}.run_started_at`,
    },
  }),
  ...below("devices/heat_sources/*", {
    electric_power_measurement_key: { purpose: "power", ending: "electric-power-w" },
    thermal_power_measurement_key: { purpose: "power", ending: "thermal-power-w" },
    "heat_pump/delivery_temperature_measurement_key": temperature("delivery"),
    "heat_pump/source_temperature_measurement_key": temperature("source"),
  }),
  ...below("thermal/zones/*", {
    room_temperature_measurement_key: temperature("room"),
    outdoor_temperature_measurement_key: temperature("outdoor"),
    target_measurement_key: temperature("target"),
    presence_measurement_key: { purpose: "presence", ending: "presence" },
    "distribution_measurements/air_temperature_measurement_key": temperature("air"),
    "distribution_measurements/water_temperature_measurement_key": temperature("water"),
    "distribution_measurements/emitter_temperature_measurement_key": temperature("emitter"),
    "distribution_measurements/buffer_temperature_measurement_key": temperature("buffer"),
  }),
  ...below("presence/zones/*", {
    measurement_key: { purpose: "presence", ending: "presence", meaning: "signal" },
  }),
  ...below("pvforecast/planes/*", learning("")),
  ...below("pvforecast/adaptive", learning("total_")),
  ...below("measurement/household/inputs/*", {
    key: { purpose: "flow", ending: "power-w", meaning: "power" },
  }),
] as [string, Kind][]);

/** The present paths of a catalog key. */
function expand(pattern: string, draft: unknown): Path[] {
  return pattern.split("/").reduce<Path[]>(
    (paths, key) =>
      paths.flatMap((path) => {
        if (key !== "*") return [[...path, key]];
        return Object.keys(objectAt(draft, path)).map((name) => [...path, name]);
      }),
    [[]],
  );
}
const matching = (path: Path, pattern: string): boolean => {
  const keys = pattern.split("/");
  return keys.length === path.length && keys.every((key, i) => key === "*" || key === path[i]);
};

// ---------------------------------------------------------------------------------------------
// Values of a device

/** The groups of devices whose values have a key made of the device ID. */
export const valuesOf: Readonly<Record<string, readonly { ending: string; purpose: Purpose }[]>> = {
  batteries: [
    { ending: "-soc-factor", purpose: "charge" },
    { ending: "-charge-power-w", purpose: "power" },
    { ending: "-discharge-power-w", purpose: "power" },
    { ending: "-temperature-degc", purpose: "temperature" },
    { ending: "-power-3-phase-sym-w", purpose: "power" },
    { ending: "-power-l1-w", purpose: "power" },
    { ending: "-power-l2-w", purpose: "power" },
    { ending: "-power-l3-w", purpose: "power" },
  ],
  inverters: [{ ending: "-temperature-degc", purpose: "temperature" }],
};
const valuesOfGroup = (group: string) =>
  valuesOf[group === "electric_vehicles" ? "batteries" : group] ?? [];

export interface DeviceValue {
  group: string;
  id: string;
  /** What is measured, by the end of its key. */
  ending: string;
  purpose: Purpose;
  key: string;
}
/** The values that change the plan or the overview. The others are only stored. */
export const isMain = ({ ending }: Pick<DeviceValue, "ending">): boolean =>
  !ending.startsWith("-power-");
const idOf = (draft: unknown, device: Path): string =>
  textAt(draft, [...device, "device_id"]) ?? device.at(-1)!;

/** The values of one device, or of all. */
export function deviceValues(draft: unknown, device?: Path): DeviceValue[] {
  const devices = device
    ? [device]
    : ["batteries", "electric_vehicles", "inverters"].flatMap((group) =>
        expand(`devices/${group}/*`, draft),
      );
  return devices.flatMap((path) => {
    const [, group = ""] = path;
    const id = idOf(draft, path);
    return valuesOfGroup(group).map((value) => ({ ...value, group, id, key: id + value.ending }));
  });
}

// ---------------------------------------------------------------------------------------------
// Keys in use

export interface Slot {
  purpose: Purpose;
  /** The setting with the key, null for a value of a device. */
  path: Path | null;
  /** The key that applies: the stored one, else the one made of the device ID. */
  key: string | null;
  kind: Kind;
}

/** What the setting measures, null for a setting that is no measured value. */
export function slotAt(draft: unknown, path: Path): Slot | null {
  if (path.length === linksPath.length + 1 && linksPath.every((key, i) => key === path[i])) {
    const key = path.at(-1)!;
    const value = deviceValues(draft).find(
      (own) => own.key === key || linkOf(draft, own.key) === key,
    );
    const purpose = value?.purpose ?? purposeOfKey(draft, key);
    return { purpose, path: null, key: value?.key ?? key, kind: { purpose, ending: "" } };
  }
  const kind = Object.entries(kinds).find(([pattern]) => matching(path, pattern))?.[1];
  if (!kind) return null;
  const derived = kind.derived?.(idOf(draft, path.slice(0, 3))) ?? null;
  return { purpose: kind.purpose, path, key: textAt(draft, path) ?? derived, kind };
}

const allSlots = (draft: unknown): Slot[] =>
  Object.keys(kinds)
    .flatMap((pattern) => expand(pattern, draft))
    .flatMap((path) => slotAt(draft, path) ?? []);

/** What a key measures: by its end, else by the first setting that uses it. */
function purposeOfKey(draft: unknown, key: string): Purpose {
  const unit = unitOfEnding(key);
  if (unit) return ({ W: "power", degC: "temperature", factor: "charge" } as const)[unit];
  return allSlots(draft).find((slot) => slot.key === key)?.purpose ?? "any";
}

/** The settings that read a key: each as its path, or as the link of a device's value. */
export function usesOf(draft: unknown, key: string): Path[] {
  return [
    ...allSlots(draft).flatMap(({ path, key: own }) => (path && own === key ? [path] : [])),
    ...deviceValues(draft).flatMap((value) => (value.key === key ? [[...linksPath, key]] : [])),
    ...allMeters.flatMap((meter) =>
      listAt(draft, meterKeys(meter)).includes(key) ? [meterKeys(meter)] : [],
    ),
  ];
}

/** The keys that only the device, room or area uses: they go with it. */
export function keysOnlyOf(draft: unknown, entry: Path): string[] {
  const own = new Set([
    ...listAt(draft, [...entry, "measurement_keys"]),
    ...deviceValues(draft, entry).map(({ key }) => key),
  ]);
  const values = new Set(deviceValues(draft, entry).map(({ key }) => key));
  const others = new Set([
    ...allMeters.flatMap((meter) => listAt(draft, meterKeys(meter))),
    ...deviceValues(draft).flatMap(({ key }) => (values.has(key) ? [] : [key])),
  ]);
  for (const { path, key } of allSlots(draft)) {
    if (!path || !key) continue;
    (entry.every((step, index) => step === path[index]) ? own : others).add(key);
  }
  return [...own].filter((key) => !others.has(key));
}

const deviceKeys = (draft: unknown): string[] => [
  ...deviceValues(draft).map(({ key }) => key),
  ...allSlots(draft).flatMap(({ path, key }) => (path?.[0] === "devices" && key ? [key] : [])),
];
/**
 * The name under which the links have a key. Earlier versions wrote the keys of devices with
 * underscores, and the connection still accepts them where only one key can be meant.
 */
export function linkOf(draft: unknown, key: string): string | null {
  const links = objectAt(draft, linksPath);
  if (Object.hasOwn(links, key)) return key;
  const former = key.replaceAll("-", "_");
  if (!Object.hasOwn(links, former)) return null;
  const meant = new Set(deviceKeys(draft).filter((own) => own.replaceAll("-", "_") === former));
  return meant.size === 1 && meant.has(key) ? former : null;
}

const isMeterEntity = (draft: unknown, id: string): boolean =>
  allMeters.some((meter) => listAt(draft, meterEntities(meter)).includes(id));
/** The entity that supplies the readings of a key, null when a program sends them. */
export function entityOf(draft: unknown, key: string | null): string | null {
  if (key === null) return null;
  const link = linkOf(draft, key);
  const entity = link === null ? null : textAt(draft, [...linksPath, link]);
  // A meter of Home Assistant has the entity ID as its key.
  return entity ?? (isMeterEntity(draft, key) ? key : null);
}

// ---------------------------------------------------------------------------------------------
// Units

/** The unit into which the connection converts readings under this key. */
function unitOfEnding(key: string): "W" | "degC" | "factor" | null {
  if (key.endsWith("-soc-factor")) return "factor";
  if (key.endsWith("-degc")) return "degC";
  return key.endsWith("-w") ? "W" : null;
}
const shownUnit: Readonly<Record<string, string>> = { degC: "°C", factor: "", "1": "" };

/** How readings under a key arrive: in which unit, and whether the connection converts to it. */
export function arrivalOf(draft: unknown, slot: Pick<Slot, "key" | "purpose">) {
  const { key, purpose } = slot;
  const plain = { power: "W", temperature: "degC", charge: "factor", energy: "kWh", flow: "W" };
  const usual = plain[purpose as keyof typeof plain] as StoredUnit | undefined;
  if (key === null) return { unit: usual ?? null, converted: usual !== undefined };
  const ending = unitOfEnding(key);
  if (ending) return { unit: ending, converted: true };
  if (isMeterEntity(draft, key)) return { unit: "kWh", converted: true };
  const unit = textAt(draft, [...channelsPath, key, "unit"]) ?? usual ?? null;
  return { unit, converted: false };
}

/**
 * Why an entity cannot supply the value: it shows words, has another kind of unit, or its unit
 * would have to be converted and is not. `silent` and `bare` are only worth a look: no value now,
 * or no unit.
 */
export type Doubt = "words" | "unit" | "unconverted" | "silent" | "bare";
export function doubtOf(
  draft: unknown,
  slot: Pick<Slot, "key" | "purpose">,
  entity: HomeAssistantEntity,
): Doubt | null {
  if (isSilent(entity)) return "silent";
  if (numberOf(entity) === null) return "words";
  const { unit, converted } = arrivalOf(draft, slot);
  if (unit === null || unit === "1") return null;
  if (!entity.unit) return "bare";
  const family = { kW: "W", Wh: "kWh" }[unit] ?? unit;
  if (slot.purpose === "flow" && slot.key === null)
    return converts(entity.unit, "W") || ["Wh", "kWh"].includes(entity.unit) ? null : "unit";
  if (!converts(entity.unit, family as StoredUnit)) return "unit";
  return converted || entity.unit === (shownUnit[unit] ?? unit) ? null : "unconverted";
}

// ---------------------------------------------------------------------------------------------
// Edits

/** The part of a new key that names the device, room or roof side. */
function subject(draft: unknown, path: Path): string {
  const [area, , id = ""] = path;
  if (area === "pvforecast" && path[1] === "adaptive") return "all";
  if (area === "pvforecast")
    return textAt(draft, [...path.slice(0, 3), "name"]) ?? `side${Number(id) + 1}`;
  if (area === "measurement") return textAt(draft, [...path.slice(0, -1), "branch"]) ?? "home";
  return id;
}
const slug = (text: string): string =>
  text
    .toLowerCase()
    .replaceAll("ä", "ae")
    .replaceAll("ö", "oe")
    .replaceAll("ü", "ue")
    .replaceAll("ß", "ss")
    .normalize("NFD")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 60) || "home";

function newKey(draft: unknown, path: Path, ending: string): string {
  const taken = new Set([
    ...Object.keys(objectAt(draft, linksPath)),
    ...Object.keys(objectAt(draft, channelsPath)),
    ...deviceKeys(draft),
    ...allSlots(draft).flatMap(({ key }) => key ?? []),
    ...allMeters.flatMap((meter) => listAt(draft, meterKeys(meter))),
  ]);
  const start = slug(subject(draft, path));
  for (let n = 1; ; n += 1) {
    const key = `${start}${n > 1 ? `-${n}` : ""}-${ending}`;
    if (!taken.has(key)) return key;
  }
}

/** The connection reads once per run. A few missed readings are no gap yet. */
const longestGap = (draft: unknown): number =>
  Math.max(600, 3 * Number(getAt(draft, ["ems", "interval"]) ?? 300));

/** The description of a sensor for the current power. */
export const powerChannel = (draft: unknown): Record<string, unknown> => ({
  quantity: "power",
  unit: "W",
  integration_method: "hold",
  max_gap_seconds: longestGap(draft),
});

/** What the readings under the key mean, where a setting needs it and nothing says so yet. */
function meaningEdits(
  draft: unknown,
  { kind, purpose }: Slot,
  key: string,
  unit?: string | null,
): Edit[] {
  if (!kind.meaning || Object.hasOwn(objectAt(draft, channelsPath), key)) return [];
  if (usesOf(draft, key).some((path) => meterOf(path) !== undefined)) return [];
  // The server knows the values of devices. Only power has to say how it is added up.
  if (kind.meaning === "signal" && purpose === "charge" && deviceKeys(draft).includes(key))
    return [];
  const channel =
    kind.meaning === "signal"
      ? { quantity: "presence", unit: "1" }
      : unit === "Wh" || unit === "kWh"
        ? { quantity: "cumulative_energy", unit }
        : powerChannel(draft);
  return [[[...channelsPath, key], channel]];
}

export const guardLimit = (path: Path | null): Path | null =>
  path?.at(-1)?.endsWith("learning_guard_key")
    ? [...path.slice(0, -1), path.at(-1)!.replace("_key", "_max")]
    : null;
/** The charge level below which the solar forecast learns, for a new sensor. */
export const learnBelow = 0.95;

/** The key of a value the entity supplies already and that has the right unit. */
function keyFor(draft: unknown, slot: Slot, entity: string): string | null {
  if (slot.purpose === "flow" && isMeterEntity(draft, entity)) return entity;
  const unit = { power: "W", temperature: "degC", charge: "factor" }[slot.purpose as string];
  const linked = Object.entries(objectAt(draft, linksPath)).filter(([, id]) => id === entity);
  for (const [link] of linked) {
    const key = deviceKeys(draft).find((own) => linkOf(draft, own) === link) ?? link;
    if (unit ? unitOfEnding(key) === unit : purposeOfKey(draft, key) === slot.purpose) return key;
  }
  return null;
}

/**
 * Home Assistant supplies the value from this entity.
 *
 * @param entity - The entity as Home Assistant reports it, or only its ID.
 * @param again - Start with a new key, because readings under the present one are not converted.
 */
export function choose(
  draft: unknown,
  slot: Slot,
  entity: string | HomeAssistantEntity,
  again = false,
): Edit[] {
  const id = typeof entity === "string" ? entity : entity.entity_id;
  const unit = typeof entity === "string" ? null : entity.unit;
  // The key of a meter is the ID of its entity and cannot stand for another one.
  const fixed = slot.key !== null && isMeterEntity(draft, slot.key) && slot.key !== id;
  const present = again || fixed ? null : slot.key;
  const energy = slot.purpose === "flow" && (unit === "Wh" || unit === "kWh");
  const ending = energy ? "energy" : slot.kind.ending;
  const key =
    present ?? (again ? null : keyFor(draft, slot, id)) ?? newKey(draft, slot.path!, ending);
  const edits: Edit[] = [];
  if (key !== slot.key && slot.path) edits.push(...unlink(draft, slot), [slot.path, key]);
  edits.push(...meaningEdits(draft, slot, key, energy ? unit : null));
  const limit = guardLimit(slot.path);
  if (limit && getAt(draft, limit) == null) edits.push([limit, learnBelow]);
  if (key !== id) edits.push([[...linksPath, linkOf(draft, key) ?? key], id]);
  return edits;
}

/** A program sends the value under this name. */
export function receive(draft: unknown, slot: Slot, key: string): Edit[] {
  if (!slot.path || key === slot.key) return [];
  const limit = guardLimit(slot.path);
  return [
    ...unlink(draft, slot),
    [slot.path, key],
    ...meaningEdits(draft, slot, key),
    ...(limit && getAt(draft, limit) == null ? [[limit, learnBelow] as const] : []),
  ];
}

const without = (object: Json, key: string): Json =>
  Object.fromEntries(Object.entries(object).filter(([name]) => name !== key));

/** Home Assistant no longer supplies the value. The key stays, for a program that sends it. */
export function disconnect(draft: unknown, key: string): Edit[] {
  const link = linkOf(draft, key);
  if (link === null) return [];
  const links = without(objectAt(draft, linksPath), link);
  return [[linksPath, Object.keys(links).length ? links : null]];
}

/** What only this setting needs of its present key: the link and what the readings mean. */
function unlink(draft: unknown, slot: Slot): Edit[] {
  const { key, path } = slot;
  if (key === null || usesOf(draft, key).some((use) => !deepEqual(use, path))) return [];
  const channels = objectAt(draft, channelsPath);
  return [
    ...disconnect(draft, key),
    ...(Object.hasOwn(channels, key) ? [[channelsPath, without(channels, key)] as const] : []),
  ];
}

/** Nothing measures the value. What other settings use stays. */
export function clear(draft: unknown, slot: Slot): Edit[] {
  if (!slot.path) return slot.key === null ? [] : disconnect(draft, slot.key);
  const limit = guardLimit(slot.path);
  return [
    ...unlink(draft, slot),
    ...(textAt(draft, slot.path) === null ? [] : [[slot.path, null] as const]),
    ...(limit && getAt(draft, limit) != null ? [[limit, null] as const] : []),
  ];
}

/**
 * The meters of Home Assistant. Wattwerk adds their IDs to the keys by itself but never removes
 * them, so a meter that is taken out leaves the keys here too.
 */
export function chooseMeters(draft: unknown, meter: Meter, next: readonly string[]): Edit[] {
  const [before, keys] = [listAt(draft, meterEntities(meter)), listAt(draft, meterKeys(meter))];
  const gone = before.filter(
    (id) =>
      !next.includes(id) && usesOf(draft, id).every((path) => deepEqual(path, meterKeys(meter))),
  );
  const kept = keys.filter((key) => !gone.includes(key));
  return [
    [meterEntities(meter), next.length ? next : null],
    ...(kept.length < keys.length ? [[meterKeys(meter), kept.length ? kept : null] as const] : []),
  ];
}

/** Why a program cannot use this name. */
export function keyProblem(key: string): "blank" | "invalid" | null {
  if (key.trim() === "") return "blank";
  return key !== key.trim() || /^_|[/\s]/.test(key) || key.length > 128 ? "invalid" : null;
}
