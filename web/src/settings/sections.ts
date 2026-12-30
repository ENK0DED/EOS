/** The settings pages: every setting of the configuration belongs to exactly one of them. */
import {
  Archive02Icon,
  BatteryCharging01Icon,
  BracesIcon,
  CalendarClockIcon,
  Car01Icon,
  DashboardSpeed01Icon,
  EuroIcon,
  FireIcon,
  Home01Icon,
  Location01Icon,
  MagicWand01Icon,
  PaintBoardIcon,
  Plug01Icon,
  ServerStack01Icon,
  SolarPanel01Icon,
  SunCloud01Icon,
  TransactionIcon,
  UserIcon,
  WashingMachineIcon,
} from "@hugeicons/core-free-icons";
import type { Change } from "./draft";
import { getAt, pathText, touches } from "./draft";
import { meterKeys, meters, type Meter } from "./measurements";
import { nodeAt, providerSettings, usesPlanes, type Path } from "./schema";
import { isMissing, rowsOf, withInside, type Row } from "./rows";

export type SectionId =
  | "setup"
  | "location"
  | "solar"
  | "battery"
  | "car"
  | "appliances"
  | "inverter"
  | "heating"
  | "presence"
  | "prices"
  | "consumption"
  | "weather"
  | "planning"
  | "adapters"
  | "sensors"
  | "appearance"
  | "system"
  | "advanced"
  | "backups";

/**
 * One part of a page, named by its configuration path.
 * - `settings`: the settings below the path
 * - `provider`: the choice of a source and the settings of the chosen one
 * - `entries`: devices, rooms or areas by name
 * - `planes`: the sides of the roof
 * - `panels`: whether there are solar panels at all, which decides about the source
 */
export interface Block {
  kind: "settings" | "provider" | "entries" | "planes" | "panels";
  path: Path;
  /** The settings are in the control of another part of the page. */
  inside?: boolean;
}

export interface Section {
  id: SectionId;
  icon: typeof Archive02Icon;
  blocks: readonly Block[];
}

const settings = (path: string): Block => ({ kind: "settings", path: path.split("/") });
/** Keys of meters are in the row of their meters. */
const meterKeyBlocks = Object.keys(meters).map((meter): Block => ({
  kind: "settings",
  path: meterKeys(meter as Meter),
  inside: true,
}));
const provider = (path: string): Block => ({ kind: "provider", path: [path] });
const entries = (path: string): Block => ({ kind: "entries", path: path.split("/") });
export const panels: Block = { kind: "panels", path: ["pvforecast", "provider"] };

/** The pages by the question they answer. */
export const sectionGroups: readonly {
  id: "start" | "home" | "electricity" | "wattwerk";
  sections: readonly Section[];
}[] = [
  { id: "start", sections: [{ id: "setup", icon: MagicWand01Icon, blocks: [] }] },
  {
    id: "home",
    sections: [
      { id: "location", icon: Location01Icon, blocks: [settings("general")] },
      {
        id: "solar",
        icon: SolarPanel01Icon,
        blocks: [
          panels,
          { kind: "planes", path: ["pvforecast", "planes"] },
          provider("pvforecast"),
        ],
      },
      {
        id: "battery",
        icon: BatteryCharging01Icon,
        blocks: [entries("devices/batteries"), settings("devices/max_batteries")],
      },
      {
        id: "car",
        icon: Car01Icon,
        blocks: [entries("devices/electric_vehicles"), settings("devices/max_electric_vehicles")],
      },
      {
        id: "appliances",
        icon: WashingMachineIcon,
        blocks: [entries("devices/home_appliances"), settings("devices/max_home_appliances")],
      },
      {
        id: "inverter",
        icon: TransactionIcon,
        blocks: [
          entries("devices/inverters"),
          settings("devices/grid_connection"),
          settings("devices/max_inverters"),
        ],
      },
      {
        id: "heating",
        icon: FireIcon,
        blocks: [entries("devices/heat_sources"), entries("thermal/zones"), settings("thermal")],
      },
      {
        id: "presence",
        icon: UserIcon,
        blocks: [entries("presence/zones"), provider("presence")],
      },
    ],
  },
  {
    id: "electricity",
    sections: [
      {
        id: "prices",
        icon: EuroIcon,
        blocks: [
          provider("elecprice"),
          provider("elecfee"),
          provider("feedintariff"),
          settings("prediction/price_lookback_days"),
          settings("prediction/keep_price_history"),
        ],
      },
      { id: "consumption", icon: Home01Icon, blocks: [provider("load")] },
    ],
  },
  {
    id: "wattwerk",
    sections: [
      {
        id: "planning",
        icon: CalendarClockIcon,
        blocks: [settings("ems"), settings("optimization"), settings("prediction")],
      },
      {
        id: "weather",
        icon: SunCloud01Icon,
        blocks: [
          provider("weather"),
          settings("prediction/weather_fallback_providers"),
          settings("prediction/weather_max_age_hours"),
        ],
      },
      {
        id: "adapters",
        icon: Plug01Icon,
        blocks: [provider("adapter")],
      },
      {
        id: "sensors",
        icon: DashboardSpeed01Icon,
        blocks: [
          settings("adapter/homeassistant/load_emr_entity_ids"),
          settings("adapter/homeassistant/pv_production_emr_entity_ids"),
          settings("adapter/homeassistant/grid_import_emr_entity_ids"),
          settings("adapter/homeassistant/grid_export_emr_entity_ids"),
          settings("adapter/homeassistant/device_measurement_entity_ids"),
          settings("measurement"),
          ...meterKeyBlocks,
        ],
      },
      { id: "appearance", icon: PaintBoardIcon, blocks: [settings("eosdash/home")] },
      {
        id: "system",
        icon: ServerStack01Icon,
        blocks: [
          settings("general/config_save_mode"),
          settings("general/config_save_interval_sec"),
          settings("general/data_folder_path"),
          settings("general/data_output_subpath"),
          settings("general/version"),
          settings("database"),
          settings("logging"),
          settings("cache"),
          settings("server"),
          settings("eosdash"),
          settings("utils"),
        ],
      },
      { id: "advanced", icon: BracesIcon, blocks: [] },
      { id: "backups", icon: Archive02Icon, blocks: [] },
    ],
  },
];
export const sections: readonly Section[] = sectionGroups.flatMap((group) => group.sections);

const isBelow = (path: Path, prefix: Path): boolean =>
  prefix.length <= path.length && prefix.every((key, index) => key === path[index]);

const owners = sections
  .flatMap(({ id, blocks }) => blocks.map((block) => ({ id, block })))
  .toSorted((a, b) => b.block.path.length - a.block.path.length);

/** The part of a page that shows the setting: the one with the longest path. */
const ownerOf = (path: Path) => owners.find(({ block }) => isBelow(path, block.path));

/** The page a setting belongs to. */
export const sectionOf = (path: Path): SectionId => ownerOf(path)?.id ?? "advanced";

/** The rows of a part, without those that another part shows. */
export const blockRows = (block: Block): Row[] =>
  rowsOf(block.path, (path) => {
    const owner = ownerOf(path)?.block;
    return owner !== undefined && owner !== block && owner.path.length > block.path.length;
  }).map((row) =>
    // On a page with several parts, the part is the heading of its own settings.
    row.group.length === 0 && row.path.length > block.path.length
      ? { ...row, group: block.path }
      : row,
  );

/** Pages of earlier versions, which other pages and bookmarks may still link to. */
const formerSections: Readonly<Record<string, SectionId>> = { devices: "battery" };

/** Check a route parameter against the known settings sections. */
export const isSectionId = (value: unknown): value is SectionId =>
  sections.some((section) => section.id === value);

/** The page of a route: the one of its setting first, because settings can move to another page. */
export function sectionOfRoute(section: unknown, path: unknown): SectionId | null {
  if (typeof path === "string" && path !== "" && section !== "advanced" && section !== "setup") {
    const keys = path.split("/");
    if (nodeAt(keys)) return sectionOf(keys);
  }
  if (isSectionId(section)) return section;
  return typeof section === "string" ? (formerSections[section] ?? null) : null;
}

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

/** The adapters by the value of `adapter/provider` with their settings. */
const adapterSettings: Readonly<Record<string, string>> = {
  HomeAssistant: "homeassistant",
  NodeRED: "nodered",
  MQTT: "mqtt",
};

/** The paths with the settings of the chosen source or sources. */
export function activeSettings(draft: unknown, section: string): Path[] {
  const selected = getAt(draft, [section, "provider"]);
  if (section === "adapter") {
    const chosen = Array.isArray(selected) ? selected.map(String) : [];
    return Object.entries(adapterSettings)
      .filter(([id, key]) => chosen.includes(id) && getAt(draft, [section, key]) !== undefined)
      .map(([, key]) => [section, key]);
  }
  return providerSettings(typeof selected === "string" ? selected : null, providerSections);
}

/** Whether the chosen solar forecast needs the sides of the roof. */
export const planesUsed = (draft: unknown): boolean =>
  usesPlanes(getAt(draft, ["pvforecast", "provider"]) as string | null | undefined);

/** The open changes at or below one of the paths, or above it. */
export const changesIn = (open: readonly Pick<Change, "path">[], paths: readonly Path[]) =>
  open.filter((change) => paths.some((path) => touches(change, path)));

/** The open changes of a page. */
export const changesOf = (open: readonly Pick<Change, "path">[], section: SectionId) =>
  open.filter((change) => sectionOf(change.path) === section);

/** Whether a page has a setting that is needed and has no value. Sources not chosen do not count. */
export function hasGap({ blocks }: Section, draft: unknown): boolean {
  return blocks.some((block) => {
    const rows =
      block.kind === "provider"
        ? activeSettings(draft, block.path[0]!).flatMap((path) => rowsOf(path))
        : block.kind === "planes" && !planesUsed(draft)
          ? []
          : withInside(draft, blockRows(block));
    return rows.some((row) => isMissing(row, draft));
  });
}

/**
 * The page with a setting. Only the list of all settings has those of a source that is not
 * chosen.
 */
export function routeTo(draft: unknown, path: Path) {
  const [part = ""] = path;
  const id = sectionOf(path);
  const blocks = sections.find((section) => section.id === id)?.blocks ?? [];
  const around = blocks.filter((block) => touches({ path }, block.path));
  const listed =
    path.length < 3 ||
    around.some(({ kind }) => kind !== "provider") ||
    activeSettings(draft, part).some((at) => touches({ path }, at));
  const query = { path: pathText(path) };
  return listed
    ? { name: "settings", params: { section: id }, query }
    : { name: "settings", params: { section: "advanced" }, query: { part, ...query } };
}
