/**
 * Pure helpers of the devices pages: what the configuration says about a device, which
 * readings can be entered for it, and the body of a planning run.
 *
 * The configuration is read as plain JSON (the wire shape of `GET /v1/config`), so that a
 * field the schema of the client does not know yet still shows.
 */

import { fromLocalInput, slotStart, toIso } from "./zoned";

export type DeviceKind = "battery" | "vehicle" | "appliance" | "heat" | "inverter";

/** Lists of `devices` in the configuration, per kind. */
export const deviceSections = {
  battery: "batteries",
  vehicle: "electric_vehicles",
  appliance: "home_appliances",
  heat: "heat_sources",
  inverter: "inverters",
} as const satisfies Record<DeviceKind, string>;

export const kindOrder: readonly DeviceKind[] = [
  "battery",
  "vehicle",
  "heat",
  "appliance",
  "inverter",
];

type Json = Record<string, unknown>;

/** Read a JSON object, returning null for arrays, primitives and missing values. */
export function asRecord(value: unknown): Json | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Json)
    : null;
}

function numberOf(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function stringOf(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function strings(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === "string")
    : [];
}

interface SectionEntry {
  id: string;
  /** Key of the entry in the config: the object key, or the list index. */
  key: string;
  settings: Json;
}

/**
 * The devices of one kind. A section is an object keyed by device id or a list of settings
 * with a `device_id`; for an object, a `device_id` in the settings wins over the key.
 */
function section(config: unknown, kind: DeviceKind): SectionEntry[] {
  const value = asRecord(asRecord(config)?.devices)?.[deviceSections[kind]];
  if (Array.isArray(value)) {
    return value.flatMap((item, index) => {
      const settings = asRecord(item);
      const id = stringOf(settings?.device_id);
      return settings && id ? [{ id, key: String(index), settings }] : [];
    });
  }
  return Object.entries(asRecord(value) ?? {}).flatMap(([key, item]) => {
    const settings = asRecord(item);
    return settings ? [{ id: stringOf(settings.device_id) ?? key, key, settings }] : [];
  });
}

/** The settings of one device, or null when it is not configured. */
export function deviceSettings(config: unknown, kind: DeviceKind, id: string): Json | null {
  return section(config, kind).find((entry) => entry.id === id)?.settings ?? null;
}

/** Key of a device in its config section (list index or object key), for config paths. */
export function deviceKey(config: unknown, kind: DeviceKind, id: string): string {
  return section(config, kind).find((entry) => entry.id === id)?.key ?? id;
}

export interface ConfiguredDevice {
  id: string;
  kind: DeviceKind;
}

/** Every device of the configuration, in the order of the kinds. */
export function configuredDevices(config: unknown): ConfiguredDevice[] {
  return kindOrder.flatMap((kind) => section(config, kind).map(({ id }) => ({ id, kind })));
}

/** Config path of a device or one of its settings, as `PUT /v1/config/{path}` takes it. */
export function configPath(kind: DeviceKind, key: string, field?: string): string {
  return ["devices", deviceSections[kind], key, ...(field ? [field] : [])].join("/");
}

export type FactUnit =
  | "wh"
  | "w"
  | "percent"
  | "h"
  | "count"
  | "text"
  | "datetime"
  | "money_kwh"
  | "list"
  | "windows";

export interface Fact {
  /** Message key under `devices.fact`. */
  key: string;
  value: number | string | readonly string[] | readonly WindowGroup[] | null;
  unit: FactUnit;
  /** Config path of the value, for the link to the settings. */
  path: string;
}

interface FactSpec {
  key: string;
  unit: FactUnit;
  /** Field that holds the value; the first that is set wins. */
  fields: readonly string[];
  /** Field the user changes, when the shown one is computed. */
  edit?: string;
}

const factSpecs: Record<DeviceKind, readonly FactSpec[]> = {
  battery: [
    {
      key: "capacity",
      unit: "wh",
      fields: ["effective_nominal_capacity_wh"],
      edit: "profile_adjustment/nominal_capacity_wh",
    },
    {
      key: "minSoc",
      unit: "percent",
      fields: ["effective_min_soc_percentage", "min_soc_percentage"],
      edit: "min_soc_percentage",
    },
    {
      key: "maxSoc",
      unit: "percent",
      fields: ["effective_max_soc_percentage", "max_soc_percentage"],
      edit: "max_soc_percentage",
    },
    {
      key: "maxCharge",
      unit: "w",
      fields: ["effective_max_charge_power_w"],
      edit: "profile_adjustment/max_charge_power_w",
    },
    {
      key: "maxDischarge",
      unit: "w",
      fields: ["effective_max_discharge_power_w"],
      edit: "profile_adjustment/max_discharge_power_w",
    },
    { key: "reserveSoc", unit: "percent", fields: ["reserve_soc_percentage"] },
    { key: "storageCost", unit: "money_kwh", fields: ["levelized_cost_of_storage_amt_kwh"] },
  ],
  vehicle: [
    {
      key: "capacity",
      unit: "wh",
      fields: ["effective_nominal_capacity_wh"],
      edit: "profile_adjustment/nominal_capacity_wh",
    },
    { key: "target", unit: "percent", fields: ["min_soc_percentage"] },
    { key: "deadline", unit: "datetime", fields: ["min_soc_deadline_datetime"] },
    { key: "deadlineHours", unit: "h", fields: ["min_soc_max_duration_h"] },
    { key: "chargeStart", unit: "datetime", fields: ["charge_start_datetime"] },
    {
      key: "maxCharge",
      unit: "w",
      fields: ["effective_max_charge_power_w"],
      edit: "profile_adjustment/max_charge_power_w",
    },
    {
      key: "maxSoc",
      unit: "percent",
      fields: ["effective_max_soc_percentage", "max_soc_percentage"],
      edit: "max_soc_percentage",
    },
  ],
  appliance: [
    { key: "consumption", unit: "wh", fields: ["consumption_wh"] },
    { key: "duration", unit: "h", fields: ["duration_h"] },
    {
      key: "cycles",
      unit: "count",
      fields: ["effective_num_cycles", "num_cycles"],
      edit: "num_cycles",
    },
    { key: "scheduleMode", unit: "text", fields: ["schedule_mode"] },
    { key: "earliestStart", unit: "datetime", fields: ["earliest_start_datetime"] },
    { key: "deadline", unit: "datetime", fields: ["deadline_datetime"] },
    { key: "windows", unit: "windows", fields: ["time_windows"] },
    { key: "cycleWindows", unit: "windows", fields: ["cycle_time_windows"] },
  ],
  heat: [
    { key: "heatKind", unit: "text", fields: ["kind"] },
    { key: "enabled", unit: "text", fields: ["enabled"] },
    { key: "maxElectric", unit: "w", fields: ["max_electric_power_w"] },
    { key: "minElectric", unit: "w", fields: ["min_electric_power_w"] },
    { key: "zones", unit: "list", fields: ["zone_ids"] },
  ],
  inverter: [
    {
      key: "nominalPower",
      unit: "w",
      fields: ["effective_nominal_power_w"],
      edit: "profile_adjustment/nominal_power_w",
    },
    {
      key: "maxAcCharge",
      unit: "w",
      fields: ["effective_max_ac_charge_power_w"],
      edit: "profile_adjustment/max_ac_charge_power_w",
    },
    { key: "battery", unit: "text", fields: ["battery_id"] },
  ],
};

/** One configured time window (`TimeWindow`), read for display. */
export interface WindowInfo {
  /** Start as wall-clock `HH:MM` in the home zone. */
  start: string;
  /** Effective end as `HH:MM`, or null for a window of no length. */
  end: string | null;
  /** Days the end lies after the start day (0: same day). */
  days: number;
  /** Weekday the window must start on: 0 is Monday, or a name as configured. */
  weekday: number | string | null;
  /** Calendar date (`YYYY-MM-DD`) the window must start on. */
  date: string | null;
  /** Month (1–12) the window must start in. */
  month: number | null;
}

/** Windows of all runs (`cycle` null) or of one run (0-based cycle index). */
export interface WindowGroup {
  cycle: number | null;
  windows: WindowInfo[];
}

function minutesOfDay(value: unknown): number | null {
  const match = /^(\d{1,2}):(\d{2})/.exec(stringOf(value) ?? "");
  if (!match) return null;
  const hours = Number(match[1]);
  const minutes = Number(match[2]);
  return hours < 24 && minutes < 60 ? hours * 60 + minutes : null;
}

const durationUnits: Record<string, number> = {
  d: 1440,
  day: 1440,
  days: 1440,
  h: 60,
  hour: 60,
  hours: 60,
  m: 1,
  min: 1,
  minute: 1,
  minutes: 1,
  s: 1 / 60,
  sec: 1 / 60,
  second: 1 / 60,
  seconds: 1 / 60,
};

/** Minutes of a duration as the config carries it: ISO 8601, "2 hours", or seconds. */
export function durationMinutes(value: unknown): number | null {
  if (typeof value === "number") return Number.isFinite(value) && value >= 0 ? value / 60 : null;
  const text = stringOf(value)?.trim().toLowerCase();
  if (!text) return null;
  const iso =
    /^p(?:(\d+(?:\.\d+)?)d)?(?:t(?:(\d+(?:\.\d+)?)h)?(?:(\d+(?:\.\d+)?)m)?(?:(\d+(?:\.\d+)?)s)?)?$/.exec(
      text,
    );
  if (iso && text !== "p" && text !== "pt") {
    const [, d, h, m, sec] = iso.map((part) => Number(part ?? 0));
    return d! * 1440 + h! * 60 + m! + sec! / 60;
  }
  const clock = /^(\d+):(\d{2})(?::(\d{2}))?$/.exec(text);
  if (clock) return Number(clock[1]) * 60 + Number(clock[2]) + Number(clock[3] ?? 0) / 60;
  const parts = [...text.matchAll(/(\d+(?:\.\d+)?)\s*([a-z]+)/g)];
  if (parts.length === 0) return null;
  let total = 0;
  for (const [, amount, unit] of parts) {
    const factor = durationUnits[unit!];
    if (factor === undefined) return null;
    total += Number(amount) * factor;
  }
  return total;
}

function clockText(minutes: number): string {
  const day = Math.round(minutes) % 1440;
  return `${String(Math.floor(day / 60)).padStart(2, "0")}:${String(day % 60).padStart(2, "0")}`;
}

/**
 * Read a configured time window. The effective end is the later of `end_time` and
 * `start_time + duration`, as `TimeWindow` defines it; an end at or before the start is on
 * the next day.
 */
function windowInfo(value: unknown): WindowInfo | null {
  const record = asRecord(value);
  const start = minutesOfDay(record?.start_time);
  if (!record || start === null) return null;
  const length = durationMinutes(record.duration) ?? 0;
  const endTime = minutesOfDay(record.end_time);
  const ends = [start + length];
  if (endTime !== null) ends.push(endTime > start ? endTime : endTime + 1440);
  const end = Math.max(...ends);
  const weekday = record.day_of_week;
  return {
    start: clockText(start),
    end: end > start ? clockText(end) : null,
    days: Math.floor(end / 1440),
    weekday:
      typeof weekday === "number" && Number.isInteger(weekday) && weekday >= 0 && weekday <= 6
        ? weekday
        : stringOf(weekday),
    date: stringOf(record.date),
    month: numberOf(record.month),
  };
}

/**
 * The windows of a `TimeWindowSequence` (one group) or a `CycleTimeWindowSequence` (one group
 * per cycle, in cycle order; windows without a cycle are ignored, as EOS ignores them).
 */
function windowGroups(value: unknown, perCycle: boolean): WindowGroup[] | null {
  const record = asRecord(value);
  const items = Array.isArray(value) ? value : Array.isArray(record?.windows) ? record.windows : [];
  const groups = new Map<number | null, WindowInfo[]>();
  for (const item of items) {
    const info = windowInfo(item);
    if (!info) continue;
    const raw = numberOf(asRecord(item)?.value);
    if (perCycle && raw === null) continue;
    const cycle = perCycle ? Math.trunc(raw!) : null;
    groups.set(cycle, [...(groups.get(cycle) ?? []), info]);
  }
  const result = [...groups].map(([cycle, windows]) => ({ cycle, windows }));
  result.sort((a, b) => (a.cycle ?? 0) - (b.cycle ?? 0));
  return result.length > 0 ? result : null;
}

function listOf(value: unknown): string[] | null {
  const texts = strings(value);
  return texts.length > 0 ? texts : null;
}

/** The settings worth showing for a device, with the config path to change each. */
export function deviceFacts(config: unknown, kind: DeviceKind, id: string): Fact[] {
  const settings = deviceSettings(config, kind, id);
  if (!settings) return [];
  const key = deviceKey(config, kind, id);
  const facts: Fact[] = [];
  for (const spec of factSpecs[kind]) {
    const field = spec.fields.find(
      (name) => settings[name] !== null && settings[name] !== undefined,
    );
    if (!field) continue;
    const raw = settings[field];
    let value: Fact["value"];
    if (spec.unit === "list") value = listOf(raw);
    else if (spec.unit === "windows") value = windowGroups(raw, field === "cycle_time_windows");
    else if (spec.unit === "text") value = typeof raw === "boolean" ? String(raw) : stringOf(raw);
    else if (spec.unit === "datetime") value = stringOf(raw);
    else value = numberOf(raw);
    if (value === null) continue;
    facts.push({
      key: spec.key,
      value,
      unit: spec.unit,
      path: configPath(kind, key, spec.edit ?? field),
    });
  }
  return facts;
}

export type ReadingUnit = "percent" | "w" | "degc" | "count";

export interface ReadingKey {
  /** Measurement key, as `PUT /v1/measurement/value` takes it. */
  key: string;
  /** Message key under `devices.reading`. */
  label: string;
  unit: ReadingUnit;
  /** Factor from the entered value to the stored one (percent to factor: 0.01). */
  scale: number;
  min: number;
  max: number | null;
}

/** Thermal zones a heat source supplies, with their settings. */
export function zonesOf(config: unknown, heatId: string): { id: string; settings: Json }[] {
  const zones = asRecord(asRecord(asRecord(config)?.thermal)?.zones) ?? {};
  const ids = strings(deviceSettings(config, "heat", heatId)?.zone_ids);
  return ids.map((id) => ({ id, settings: asRecord(zones[id]) ?? {} }));
}

/** All thermal zones of the configuration. */
export function thermalZones(config: unknown): string[] {
  return Object.keys(asRecord(asRecord(asRecord(config)?.thermal)?.zones) ?? {});
}

/** The readings of a device that a user can enter by hand, from its configured keys. */
export function readingKeys(config: unknown, kind: DeviceKind, id: string): ReadingKey[] {
  const settings = deviceSettings(config, kind, id);
  if (!settings) return [];
  const result: ReadingKey[] = [];
  const add = (key: unknown, label: string, unit: ReadingUnit) => {
    const name = stringOf(key);
    if (!name || result.some((item) => item.key === name)) return;
    result.push({
      key: name,
      label,
      unit,
      scale: unit === "percent" ? 0.01 : 1,
      min: unit === "degc" ? -50 : 0,
      max: unit === "percent" ? 100 : null,
    });
  };
  if (kind === "battery" || kind === "vehicle") {
    add(settings.measurement_key_soc_factor, "soc", "percent");
    add(settings.measurement_key_charge_power_w, "chargePower", "w");
    add(settings.measurement_key_discharge_power_w, "dischargePower", "w");
    add(settings.measurement_key_temperature_degc, "temperature", "degc");
  } else if (kind === "appliance") {
    const configured = stringOf(settings.cycles_completed_measurement_key);
    const fallback = strings(settings.measurement_keys).find((key) =>
      key.endsWith(".cycles_completed"),
    );
    add(configured ?? fallback, "cycles", "count");
  } else if (kind === "heat") {
    add(settings.electric_power_measurement_key, "electricPower", "w");
    add(settings.thermal_power_measurement_key, "heatPower", "w");
    for (const zone of zonesOf(config, id)) {
      add(zone.settings.room_temperature_measurement_key, "roomTemperature", "degc");
      add(zone.settings.target_measurement_key, "roomTarget", "degc");
    }
  } else {
    add(settings.measurement_key_temperature_degc, "temperature", "degc");
  }
  return result;
}

export type ReadingProblem = "value" | "range" | "time" | "future";

/** The value to store for an entered reading, or the reason it is refused. */
export function readingValue(
  reading: ReadingKey,
  input: string,
): { value: number } | { problem: ReadingProblem } {
  const text = input.trim().replace(",", ".");
  const entered = text === "" ? Number.NaN : Number(text);
  if (!Number.isFinite(entered)) return { problem: "value" };
  if (entered < reading.min || (reading.max !== null && entered > reading.max))
    return { problem: "range" };
  if (reading.unit === "count" && !Number.isInteger(entered)) return { problem: "value" };
  return { value: Number((entered * reading.scale).toPrecision(12)) };
}

/** The last value of a series (`{data: {datetime: value}}`), with its time. */
export function lastPoint(series: unknown): { at: number; value: number } | null {
  const data = asRecord(asRecord(series)?.data);
  if (!data) return null;
  let best: { at: number; value: number } | null = null;
  for (const [stamp, raw] of Object.entries(data)) {
    const at = Date.parse(stamp);
    const value = numberOf(raw);
    if (!Number.isFinite(at) || value === null) continue;
    if (!best || at > best.at) best = { at, value };
  }
  return best;
}

export interface RunTargets {
  intervalSeconds: number;
  controlSlots: number;
  batteries: { id: string; kind: "battery" | "vehicle"; min: number; max: number }[];
  vehicles: string[];
  heatSources: string[];
  zones: string[];
  /** Devices a run may name in `changed_devices`: planned ones, no inverters. */
  changeable: ConfiguredDevice[];
}

/** What a run request may carry for this configuration. */
export function runTargets(config: unknown): RunTargets {
  const optimization = asRecord(asRecord(config)?.optimization) ?? {};
  const interval = numberOf(optimization.interval_sec) ?? 3600;
  const horizon = numberOf(optimization.horizon_hours) ?? 24;
  const devices = configuredDevices(config);
  const limits = (kind: "battery" | "vehicle", id: string) => {
    const settings = deviceSettings(config, kind, id) ?? {};
    return {
      id,
      kind,
      min:
        numberOf(settings.effective_min_soc_percentage) ??
        numberOf(settings.min_soc_percentage) ??
        0,
      max:
        numberOf(settings.effective_max_soc_percentage) ??
        numberOf(settings.max_soc_percentage) ??
        100,
    };
  };
  return {
    intervalSeconds: interval,
    controlSlots: Math.max(0, Math.round((horizon * 3600) / interval)),
    batteries: devices
      .filter((device) => device.kind === "battery" || device.kind === "vehicle")
      .map((device) => limits(device.kind as "battery" | "vehicle", device.id)),
    vehicles: devices.filter((device) => device.kind === "vehicle").map((device) => device.id),
    heatSources: devices.filter((device) => device.kind === "heat").map((device) => device.id),
    zones: thermalZones(config),
    changeable: devices.filter(
      (device) =>
        device.kind !== "inverter" &&
        (device.kind !== "heat" || deviceSettings(config, "heat", device.id)?.enabled === true),
    ),
  };
}

export interface Period {
  start: string;
  end: string;
}

export interface RunForm {
  soc: Record<string, { enabled: boolean; value: string }>;
  plugged: Record<string, { enabled: boolean } & Period>;
  blocks: Record<string, { enabled: boolean } & Period>;
  absence: { enabled: boolean; start: string; end: string; label: string; zones: string[] };
  changed: string[];
}

export type RunField =
  | `soc.${string}`
  | `plugged.${string}`
  | `blocks.${string}`
  | "absence"
  | "absence.label";

export interface RunProblem {
  field: RunField;
  code: "soc" | "order" | "time" | "label" | "slots";
}

/** A first form: every override off, values from the latest reading or the plan. */
export function initialRunForm(
  targets: RunTargets,
  now: number,
  timeZone: string,
  known: Readonly<Record<string, number | null>>,
  toInput: (ms: number, timeZone: string) => string,
  changed: readonly string[] = [],
): RunForm {
  const hour = 3600000;
  const local = (ms: number) => toInput(ms, timeZone);
  return {
    soc: Object.fromEntries(
      targets.batteries.map((item) => {
        const value = known[item.id];
        return [item.id, { enabled: false, value: value == null ? "" : String(Math.round(value)) }];
      }),
    ),
    plugged: Object.fromEntries(
      targets.vehicles.map((id) => [
        id,
        { enabled: false, start: local(now), end: local(now + 12 * hour) },
      ]),
    ),
    blocks: Object.fromEntries(
      targets.heatSources.map((id) => [
        id,
        { enabled: false, start: local(now + hour), end: local(now + 3 * hour) },
      ]),
    ),
    absence: {
      enabled: false,
      start: local(now),
      end: local(now + 8 * hour),
      label: "",
      zones: [],
    },
    changed: [...changed],
  };
}

/**
 * The body of `POST /v1/energy-management/run` for a form, or the problems that stop it.
 *
 * Only switched-on overrides are sent; an empty body plans with the stored values. The
 * plug-in series has one value per control slot from the slot of `now` on, as the server
 * counts them from local midnight.
 */
export function buildRunBody(
  form: RunForm,
  targets: RunTargets,
  now: number,
  timeZone: string,
): { body: Record<string, unknown>; problems: RunProblem[] } {
  const body: Record<string, unknown> = {};
  const problems: RunProblem[] = [];
  const instant = (value: string) => fromLocalInput(value, timeZone);
  const period = (field: RunField, value: Period, open = false) => {
    const start = instant(value.start);
    const end = value.end.trim() === "" && open ? null : instant(value.end);
    if (start === null || (end === null && !open) || (value.end.trim() !== "" && end === null)) {
      problems.push({ field, code: "time" });
      return null;
    }
    if (end !== null && end <= start) {
      problems.push({ field, code: "order" });
      return null;
    }
    return { start, end };
  };

  const soc: Record<string, number> = {};
  for (const item of targets.batteries) {
    const entry = form.soc[item.id];
    if (!entry?.enabled) continue;
    const value = Number(entry.value.trim().replace(",", "."));
    if (entry.value.trim() === "" || !Number.isFinite(value) || value < 0 || value > 100) {
      problems.push({ field: `soc.${item.id}`, code: "soc" });
      continue;
    }
    soc[item.id] = value;
  }
  if (Object.keys(soc).length > 0) body.soc = soc;

  const plugged: Record<string, boolean[]> = {};
  const first = slotStart(now, targets.intervalSeconds, timeZone);
  const interval = targets.intervalSeconds * 1000;
  for (const id of targets.vehicles) {
    const entry = form.plugged[id];
    if (!entry?.enabled) continue;
    const range = period(`plugged.${id}`, entry);
    if (!range || range.end === null) continue;
    if (targets.controlSlots === 0) {
      problems.push({ field: `plugged.${id}`, code: "slots" });
      continue;
    }
    plugged[id] = Array.from({ length: targets.controlSlots }, (_, slot) => {
      const start = first + slot * interval;
      return start < range.end! && start + interval > range.start;
    });
  }
  if (Object.keys(plugged).length > 0) body.vehicle_available = plugged;

  const blocks: Record<string, Period[]> = {};
  for (const id of targets.heatSources) {
    const entry = form.blocks[id];
    if (!entry?.enabled) continue;
    const range = period(`blocks.${id}`, entry);
    if (!range || range.end === null) continue;
    blocks[id] = [{ start: toIso(range.start), end: toIso(range.end) }];
  }
  if (Object.keys(blocks).length > 0) body.heat_source_blocks = blocks;

  if (form.absence.enabled) {
    const range = period("absence", form.absence, true);
    const label = form.absence.label.trim();
    if (label.length > 80) problems.push({ field: "absence.label", code: "label" });
    else if (range) {
      body.absences = [
        {
          start: toIso(range.start),
          end: range.end === null ? null : toIso(range.end),
          zone_ids: form.absence.zones.filter((zone) => targets.zones.includes(zone)).slice(0, 16),
          label: label === "" ? null : label,
        },
      ];
    }
  }

  const known = new Set(targets.changeable.map((device) => device.id));
  const changed = form.changed.filter((id) => known.has(id));
  if (changed.length > 0) body.changed_devices = changed;
  return { body, problems };
}

export interface Absence {
  id: string;
  start: number;
  end: number | null;
  label: string | null;
  zones: string[];
}

/** The stored absences of `GET /v1/thermal/absences`, latest start first. */
export function absencesOf(response: unknown): {
  absences: Absence[];
  active: string | null;
  next: string | null;
} {
  const record = asRecord(response) ?? {};
  const items = Array.isArray(record.absences) ? record.absences : [];
  const absences = items
    .map((item): Absence | null => {
      const value = asRecord(item);
      const id = stringOf(value?.id);
      const start = Date.parse(stringOf(value?.start) ?? "");
      if (!value || !id || !Number.isFinite(start)) return null;
      const endText = stringOf(value.end);
      const end = endText === null ? null : Date.parse(endText);
      return {
        id,
        start,
        end: end !== null && Number.isFinite(end) ? end : null,
        label: stringOf(value.label),
        zones: strings(value.zone_ids),
      };
    })
    .filter((item): item is Absence => item !== null)
    .sort((a, b) => b.start - a.start);
  return {
    absences,
    active: stringOf(asRecord(record.active)?.id),
    next: stringOf(asRecord(record.next)?.id),
  };
}

export interface Segment {
  start: number;
  end: number;
  mode: string;
  power: number | null;
  heat: number | null;
  /** Energy of the segment [kWh], the sum of its entries. */
  energy: number | null;
  soc: number | null;
  factor: number | null;
}

interface Mean {
  sum: number;
  known: number;
}

function addTo(mean: Mean, value: number | null, duration: number): void {
  if (value === null) return;
  mean.sum += value * duration;
  mean.known += duration;
}

/**
 * Join consecutive entries of a device with the same mode and factor into one segment.
 *
 * Power and heat of a segment are their means over time, the state of charge the one at its
 * start (an entry holds the state at its start).
 */
export function segments(
  entries: readonly {
    start: number;
    end: number;
    mode: string;
    factor: number | null;
    power: number | null;
    heat?: number | null;
    energy?: number | null;
    soc: number | null;
  }[],
): Segment[] {
  const result: { segment: Segment; power: Mean; heat: Mean }[] = [];
  for (const entry of [...entries].sort((a, b) => a.start - b.start)) {
    const last = result.at(-1);
    const duration = entry.end - entry.start;
    let item = last;
    if (
      !last ||
      last.segment.end !== entry.start ||
      last.segment.mode !== entry.mode ||
      last.segment.factor !== entry.factor
    ) {
      item = {
        segment: {
          start: entry.start,
          end: entry.end,
          mode: entry.mode,
          factor: entry.factor,
          soc: entry.soc,
          power: null,
          heat: null,
          energy: null,
        },
        power: { sum: 0, known: 0 },
        heat: { sum: 0, known: 0 },
      };
      result.push(item);
    } else {
      last.segment.end = entry.end;
      last.segment.soc ??= entry.soc;
    }
    addTo(item!.power, entry.power, duration);
    addTo(item!.heat, entry.heat ?? null, duration);
    if (entry.energy != null) item!.segment.energy = (item!.segment.energy ?? 0) + entry.energy;
  }
  return result.map(({ segment, power, heat }) => ({
    ...segment,
    power: power.known > 0 ? power.sum / power.known : null,
    heat: heat.known > 0 ? heat.sum / heat.known : null,
  }));
}

export interface RoomBand {
  start: number;
  end: number;
  min: number;
  target: number;
  max: number;
  heating: boolean;
}

/** Join consecutive slots of a thermal plan with the same band into one. */
export function roomBands(intervals: unknown): RoomBand[] {
  const items = Array.isArray(intervals) ? intervals : [];
  const result: RoomBand[] = [];
  for (const item of items) {
    const value = asRecord(item);
    const start = Date.parse(stringOf(value?.start_datetime) ?? "");
    const end = Date.parse(stringOf(value?.end_datetime) ?? "");
    const min = numberOf(value?.min_temperature_c);
    const target = numberOf(value?.target_temperature_c);
    const max = numberOf(value?.max_temperature_c);
    if (
      !Number.isFinite(start) ||
      !Number.isFinite(end) ||
      min === null ||
      target === null ||
      max === null
    )
      continue;
    const heating = value?.heating_allowed !== false;
    const last = result.at(-1);
    if (
      last &&
      last.end === start &&
      last.min === min &&
      last.target === target &&
      last.max === max &&
      last.heating === heating
    ) {
      last.end = end;
    } else {
      result.push({ start, end, min, target, max, heating });
    }
  }
  return result;
}
