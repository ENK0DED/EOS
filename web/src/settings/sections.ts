/** Map common settings and their pending changes to navigation sections. */
import {
  Archive02Icon,
  BatteryCharging01Icon,
  BracesIcon,
  CalendarClockIcon,
  SunCloud01Icon,
  EuroIcon,
  FireIcon,
  Home01Icon,
  Location01Icon,
  Plug01Icon,
  SolarPanel01Icon,
  MagicWand01Icon,
} from "@hugeicons/core-free-icons";
import type { Change } from "./draft";
import { getAt, touches } from "./draft";
import { providerSettings, type Path } from "./schema";

/** One part of a settings page. Paths are configuration paths, field paths are relative. */
export type Block =
  | { kind: "fields"; path: Path; fields: readonly string[] }
  | { kind: "provider"; section: string }
  | { kind: "entries"; path: Path; fields: readonly string[] }
  | { kind: "planes" };

export type SectionId =
  | "setup"
  | "appearance"
  | "location"
  | "solar"
  | "consumption"
  | "prices"
  | "weather"
  | "devices"
  | "heating"
  | "planning"
  | "adapters"
  | "advanced"
  | "backups";

export interface Section {
  id: SectionId;
  icon: typeof Archive02Icon;
  blocks: readonly Block[];
}

export const planeFields = [
  "name",
  "peakpower",
  "surface_azimuth",
  "surface_tilt",
  "loss",
  "inverter_paco",
  "measurement_key",
] as const;

const batteryFields = [
  "battery_profile",
  "profile_adjustment/nominal_capacity_wh",
  "profile_adjustment/max_charge_power_w",
  "profile_adjustment/max_discharge_power_w",
  "min_soc_percentage",
  "max_soc_percentage",
  "levelized_cost_of_storage_amt_kwh",
];

export const sections: readonly Section[] = [
  { id: "setup", icon: MagicWand01Icon, blocks: [] },
  {
    id: "location",
    icon: Location01Icon,
    blocks: [
      {
        kind: "fields",
        path: ["general"],
        fields: [
          "latitude",
          "longitude",
          "timezone_override",
          "config_save_mode",
          "config_save_interval_sec",
        ],
      },
    ],
  },
  {
    id: "appearance",
    icon: Home01Icon,
    blocks: [{ kind: "fields", path: ["eosdash"], fields: ["home"] }],
  },
  {
    id: "solar",
    icon: SolarPanel01Icon,
    blocks: [{ kind: "provider", section: "pvforecast" }, { kind: "planes" }],
  },
  { id: "consumption", icon: Home01Icon, blocks: [{ kind: "provider", section: "load" }] },
  {
    id: "prices",
    icon: EuroIcon,
    blocks: [
      { kind: "provider", section: "elecprice" },
      {
        kind: "fields",
        path: ["prediction"],
        fields: ["price_lookback_days", "keep_price_history"],
      },
      { kind: "provider", section: "feedintariff" },
      { kind: "provider", section: "elecfee" },
    ],
  },
  {
    id: "weather",
    icon: SunCloud01Icon,
    blocks: [
      { kind: "provider", section: "weather" },
      {
        kind: "fields",
        path: ["prediction"],
        fields: ["weather_fallback_providers", "weather_max_age_hours"],
      },
    ],
  },
  {
    id: "devices",
    icon: BatteryCharging01Icon,
    blocks: [
      { kind: "entries", path: ["devices", "batteries"], fields: batteryFields },
      {
        kind: "entries",
        path: ["devices", "electric_vehicles"],
        fields: batteryFields.filter((field) => !field.endsWith("discharge_power_w")),
      },
      {
        kind: "entries",
        path: ["devices", "inverters"],
        fields: [
          "inverter_profile",
          "battery_id",
          "profile_adjustment/nominal_power_w",
          "profile_adjustment/max_power_w",
          "profile_adjustment/max_ac_charge_power_w",
        ],
      },
      {
        kind: "entries",
        path: ["devices", "home_appliances"],
        fields: [
          "consumption_wh",
          "duration_h",
          "num_cycles",
          "schedule_mode",
          "time_windows",
          "cycle_time_windows",
          "earliest_start_datetime",
          "deadline_datetime",
        ],
      },
      {
        kind: "fields",
        path: ["devices", "grid_connection"],
        fields: ["import_limit_w", "export_limit_w"],
      },
    ],
  },
  {
    id: "heating",
    icon: FireIcon,
    blocks: [
      {
        kind: "entries",
        path: ["devices", "heat_sources"],
        fields: ["kind", "enabled", "max_electric_power_w", "min_electric_power_w", "zone_ids"],
      },
      {
        kind: "entries",
        path: ["thermal", "zones"],
        fields: [
          "enabled",
          "room_temperature_measurement_key",
          "presence_measurement_key",
          "comfort",
        ],
      },
    ],
  },
  {
    id: "planning",
    icon: CalendarClockIcon,
    blocks: [
      { kind: "fields", path: ["ems"], fields: ["mode", "interval", "startup_delay"] },
      { kind: "fields", path: ["optimization"], fields: ["horizon_hours", "interval_sec"] },
      { kind: "fields", path: ["prediction"], fields: ["hours", "historic_hours"] },
    ],
  },
  {
    id: "adapters",
    icon: Plug01Icon,
    blocks: [
      { kind: "provider", section: "adapter" },
      { kind: "fields", path: ["adapter", "nodered"], fields: ["host", "port"] },
      {
        kind: "fields",
        path: ["adapter", "mqtt"],
        fields: ["host", "port", "username", "password", "homeassistant_discovery"],
      },
    ],
  },
  { id: "advanced", icon: BracesIcon, blocks: [] },
  { id: "backups", icon: Archive02Icon, blocks: [] },
];

/** Sections whose settings a provider may read and that a settings page shows. */
const providerSections = [
  "pvforecast",
  "load",
  "elecprice",
  "feedintariff",
  "elecfee",
  "weather",
  "measurement",
] as const;

const sectionIds = sections.map((section) => section.id);

/** Check a route parameter against the known settings sections. */
export const isSectionId = (value: unknown): value is SectionId =>
  typeof value === "string" && (sectionIds as readonly string[]).includes(value);

/** Use the same provider paths for rendering, step writes and navigation counts. */
export function activeSettings(draft: unknown, section: string): Path[] {
  // Several adapters can be chosen at once. Home Assistant reads its access settings without one.
  if (section === "adapter") return [["adapter", "homeassistant"]];
  const selected = getAt(draft, [section, "provider"]);
  return providerSettings(typeof selected === "string" ? selected : null, providerSections);
}

/** The configuration paths shown by a set of settings blocks. */
export function blockPaths(blocks: readonly Block[], draft: unknown): Path[] {
  return blocks.flatMap((block): Path[] => {
    switch (block.kind) {
      case "fields":
        return block.fields.map((field) => [...block.path, ...field.split("/")]);
      case "entries":
        return [block.path];
      case "planes":
        return [["pvforecast", "planes"]];
      case "provider":
        return [[block.section, "provider"], ...activeSettings(draft, block.section)];
    }
  });
}

/** The open changes that belong to one of the paths. */
export const changesIn = (open: readonly Pick<Change, "path">[], paths: readonly Path[]) =>
  open.filter((change) => paths.some((path) => touches(change, path)));
