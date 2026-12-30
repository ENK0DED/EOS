/** Sources, contract and roof: what there is, what fits this home, and what an answer sets. */
import raw from "./catalog/providers.json";
import { providers, type Provider, type Text } from "./catalog";
import { deepEqual, getAt, pathText } from "./draft";
import { clockOf, lengthOf, type Stored } from "./controls/windows";
import { withRecommended } from "./rows";
import type { Path } from "./schema";

/** One open edit that belongs to an answer. */
export type Edit = readonly [path: Path, value: unknown];
export const editOf = (path: string, value: unknown): Edit => [path.split("/"), value];
/** Only the edits that change something. */
export const changing = (draft: unknown, edits: readonly Edit[]): Edit[] =>
  edits.filter(([path, value]) => !deepEqual(getAt(draft, path) ?? null, value));

const at = (value: unknown, path: string): unknown => getAt(value, path.split("/"));
const ranking = raw.ranking as unknown as Readonly<
  Record<string, readonly { provider: string; rank: number; reason: Text }[]>
>;

export interface Source {
  id: string;
  /** Missing for a source of a newer server, which the catalog does not know. */
  known: Provider | undefined;
  reason: Text | undefined;
  recommended: boolean;
}

const filled = (value: unknown): boolean =>
  Array.isArray(value) ? value.length > 0 : Boolean(value);

/** The source that fits this home, null when it depends on something only the person knows. */
function fitting(draft: unknown, area: string): string | null {
  if (area === "weather") return "OpenMeteo";
  if (area === "load")
    return filled(at(draft, "measurement/load_emr_keys")) ||
      filled(at(draft, "adapter/homeassistant/load_emr_entity_ids"))
      ? "LoadAkkudoktorAdjusted"
      : "LoadAkkudoktor";
  if (area === "pvforecast") {
    const planes = at(draft, "pvforecast/planes");
    const measured =
      filled(at(draft, "pvforecast/adaptive/total_measurement_key")) ||
      (Array.isArray(planes) &&
        planes.length > 0 &&
        planes.every((plane) => filled(at(plane, "measurement_key"))));
    return measured && filled(at(draft, "database/provider"))
      ? "PVForecastAdaptiveAkkudoktor"
      : "PVForecastAkkudoktor";
  }
  if (area === "presence")
    return Object.keys((at(draft, "presence/zones") as object | null) ?? {}).length > 0
      ? "PresenceHistory"
      : null;
  return null;
}

/**
 * The sources of an area, the one that fits best first. The server names what it has. An older
 * one does not, then the catalog counts. A stored source always stays a choice.
 */
export function sourcesOf(draft: unknown, area: string): Source[] {
  const reported = at(draft, `${area}/providers`);
  const listed =
    Array.isArray(reported) && reported.length > 0
      ? reported.map(String)
      : Object.keys(providers).filter((id) => providers[id]!.area === area);
  const stored = at(draft, `${area}/provider`);
  const all = [
    ...new Set([
      ...listed,
      ...(Array.isArray(stored) ? stored.map(String) : stored ? [String(stored)] : []),
    ]),
  ];
  const best = fitting(draft, area);
  const ranks = ranking[area] ?? [];
  const place = (id: string) => {
    const index = ranks.findIndex(({ provider }) => provider === id);
    return id === best ? -1 : index < 0 ? ranks.length : index;
  };
  return all
    .map((id) => ({
      id,
      known: providers[id],
      reason: ranks.find(({ provider }) => provider === id)?.reason,
      recommended: id === best,
    }))
    .toSorted((a, b) => place(a.id) - place(b.id));
}

const families = /^(PVForecast|ElecPrice|ElecFee|FeedInTariff|Load|Weather|Presence)(?=[A-Z])/;
/** A readable name for a source without an entry in the catalog. */
export const readableSource = (id: string): string =>
  id
    .replace(families, "")
    .replace(/([a-z\d])([A-Z])/g, "$1 $2")
    .replace(/_/g, " ");

/** Areas that also work without a source. */
export const optionalSource = (area: string): boolean =>
  ["elecfee", "feedintariff", "presence", "adapter"].includes(area);

// --- No solar panels ---

const importing = "pvforecast/pvforecastimport";
const powerKey = "pvforecast_ac_power";
const allZero = (value: unknown): value is number[] =>
  Array.isArray(value) && value.length > 0 && value.every((item) => item === 0);

/** For how many hours the settings say that there is no solar power, null for any other source. */
export function hoursWithoutPanels(draft: unknown): number | null {
  if (at(draft, "pvforecast/provider") !== "PVForecastImport") return null;
  if (at(draft, `${importing}/import_file_path`)) return null;
  const text = at(draft, `${importing}/import_json`);
  if (typeof text !== "string") return null;
  try {
    const content: unknown = JSON.parse(text);
    if (content === null || typeof content !== "object") return null;
    const { [powerKey]: power, ...others } = content as Record<string, unknown>;
    return allZero(power) && Object.keys(others).length === 0 ? power.length : null;
  } catch {
    return null;
  }
}
export const hasNoPanels = (draft: unknown): boolean => hoursWithoutPanels(draft) !== null;

/** The hours a forecast has to cover. */
export const forecastHours = (draft: unknown): number => {
  const hours = at(draft, "prediction/hours");
  return typeof hours === "number" && Number.isInteger(hours) && hours > 0 && hours <= 10_000
    ? hours
    : 48;
};

/** A forecast without any solar power: one zero for each hour. A stored text of that length stays. */
function zeros(hours: number, stored: readonly unknown[]): unknown {
  const fits = stored.find((config) => hoursWithoutPanels(config) === hours);
  return fits
    ? at(fits, `${importing}/import_json`)
    : JSON.stringify({ [powerKey]: Array.from({ length: hours }, () => 0) });
}

/** Whether own forecast data would be replaced by the zeros. */
export const hasOwnForecast = (draft: unknown): boolean =>
  !hasNoPanels(draft) &&
  Boolean(at(draft, `${importing}/import_json`) || at(draft, `${importing}/import_file_path`));

export const withoutPanels = (draft: unknown, base: unknown): Edit[] =>
  changing(draft, [
    editOf("pvforecast/provider", "PVForecastImport"),
    editOf(`${importing}/import_file_path`, null),
    editOf(`${importing}/import_json`, zeros(forecastHours(draft), [base])),
  ]);

/** Back to what was stored before. When the zeros were stored, the source is open again. */
export function withPanels(draft: unknown, base: unknown): Edit[] {
  const from = hasNoPanels(base) ? undefined : base;
  return changing(
    draft,
    ["pvforecast/provider", `${importing}/import_file_path`, `${importing}/import_json`].map(
      (path) => editOf(path, at(from, path) ?? null),
    ),
  );
}

// --- Electricity contract ---

export type Contract = "fixed" | "tibber" | "dynamic" | "own";
/** Which contract the source of the price stands for. */
export function contractOf(draft: unknown): Contract | null {
  switch (at(draft, "elecprice/provider") ?? null) {
    case null:
    case "":
      return null;
    case "ElecPriceFixed":
      return "fixed";
    case "ElecPriceTibber":
      return "tibber";
    case "ElecPriceImport":
      return "own";
    default:
      return "dynamic";
  }
}

const hasWindows = (draft: unknown, fee: string): boolean =>
  filled(at(draft, `elecfee/elecfeefixed/${fee}/windows`));
/** Deductions from the feed-in payment are in the same place as the fees. */
const hasFeedInFees = (draft: unknown): boolean =>
  at(draft, "elecfee/provider") === "ElecFeeFixed" &&
  ["feedin_amt_kwh", "feedin_percent_amt"].some((fee) => hasWindows(draft, fee));

/** Whether fees come on top of a price that contains them already. */
export function countsFeesTwice(draft: unknown): boolean {
  const contract = contractOf(draft);
  if (contract !== "fixed" && contract !== "tibber") return false;
  const fees = at(draft, "elecfee/provider");
  if (fees === "ElecFeeFixed")
    return ["consumption_amt_kwh", "consumption_percent_amt"].some((fee) => hasWindows(draft, fee));
  return Boolean(fees);
}

/** Where a dynamic price comes from: another list of countries needs another source. */
export type Exchange = "germany" | "other";
const exchangeSource = { germany: "ElecPriceResidualLoad", other: "ElecPriceEnergyCharts" };

/** The edits for a contract. Going back to the stored contract brings its own source back. */
export function contractEdits(
  draft: unknown,
  base: unknown,
  contract: "fixed" | "tibber" | "dynamic",
  exchange?: Exchange,
): Edit[] {
  const [price, fees] = ["elecprice/provider", "elecfee/provider"];
  if (contract !== "dynamic") {
    if (contractOf(base) === contract)
      return changing(draft, [
        editOf(price, at(base, price)),
        editOf(fees, at(base, fees) ?? null),
      ]);
    return changing(draft, [
      editOf(price, contract === "fixed" ? "ElecPriceFixed" : "ElecPriceTibber"),
      ...(hasFeedInFees(draft) ? [] : [editOf(fees, null)]),
    ]);
  }
  return changing(draft, [
    editOf(
      price,
      !exchange && contractOf(base) === "dynamic"
        ? at(base, price)
        : exchangeSource[exchange ?? "germany"],
    ),
    ...(at(draft, fees) ? [] : [editOf(fees, at(base, fees) ?? "ElecFeeFixed")]),
  ]);
}

export type FeedIn = "fixed" | "exchange" | "none" | "own";
export function feedInOf(draft: unknown): FeedIn {
  switch (at(draft, "feedintariff/provider") ?? null) {
    case null:
    case "":
      return "none";
    case "FeedInTariffFixed":
      return "fixed";
    case "FeedInTariffImport":
      return "own";
    default:
      return "exchange";
  }
}
export function feedInEdits(
  draft: unknown,
  base: unknown,
  choice: "fixed" | "exchange" | "none",
  exchange?: Exchange,
): Edit[] {
  const [source, sale] = ["feedintariff/provider", "feedintariff/direct_marketing_enabled"];
  if (feedInOf(base) === choice && !exchange)
    return changing(draft, [
      editOf(source, at(base, source) ?? null),
      editOf(sale, at(base, sale)),
    ]);
  const to = {
    fixed: "FeedInTariffFixed",
    exchange: exchange === "other" ? "FeedInTariffEnergyCharts" : "FeedInTariffSMARD",
    none: null,
  }[choice];
  return changing(draft, [editOf(source, to), editOf(sale, choice === "exchange")]);
}

/** The edits that stop counting fees twice. Deductions from the feed-in payment stay. */
export const withoutDoubleFees = (draft: unknown): Edit[] =>
  hasFeedInFees(draft)
    ? changing(draft, [
        editOf("elecfee/elecfeefixed/consumption_amt_kwh/windows", []),
        editOf("elecfee/elecfeefixed/consumption_percent_amt/windows", []),
      ])
    : [editOf("elecfee/provider", null)];

/** The edits for a source picked by name, together with what belongs to it. */
export function sourceEdits(
  draft: unknown,
  base: unknown,
  area: string,
  id: string | null,
): Edit[] {
  const own = editOf(`${area}/provider`, id);
  const picked = { [area]: { provider: id } };
  if (area === "elecprice") {
    const contract = contractOf(picked);
    if (contract === "fixed" || contract === "tibber") return contractEdits(draft, base, contract);
    if (contract === "dynamic")
      return changing(draft, [
        own,
        ...contractEdits(draft, base, contract).filter(([path]) => path[0] === "elecfee"),
      ]);
  }
  if (id === "FeedInTariffFixed" || (area === "feedintariff" && id === null))
    return feedInEdits(draft, base, id ? "fixed" : "none");
  const sells = id === "FeedInTariffSMARD" || id === "FeedInTariffEnergyCharts";
  return changing(draft, [
    own,
    ...(sells ? [editOf("feedintariff/direct_marketing_enabled", true)] : []),
  ]);
}

// --- Prices by time of day ---

export interface TimeWindow {
  start_time?: unknown;
  end_time?: unknown;
  duration?: unknown;
  day_of_week?: unknown;
  date?: unknown;
  month?: unknown;
  value?: unknown;
}
const daily = (window: TimeWindow): boolean =>
  [window.day_of_week, window.date, window.month].every(
    (part) => part === null || part === undefined,
  );

/** The windows as minutes of a day, null when one is bound to days or its length is not known. */
function spans(windows: readonly TimeWindow[]) {
  const found = windows.map((window) => {
    const start = clockOf(window.start_time);
    const length = lengthOf(window as Stored);
    if (!daily(window) || start === null || length === null) return null;
    return { start: start / 60, end: (start + length) / 60, value: Number(window.value ?? 0) };
  });
  return found.every((span) => span !== null) ? found : null;
}

/**
 * The values of a day for every quarter of an hour: the first matching window counts, none is 0.
 * Null when they depend on the day.
 */
export function valuesOfDay(windows: unknown): number[] | null {
  const parts = spans(Array.isArray(windows) ? (windows as TimeWindow[]) : []);
  if (!parts) return null;
  return Array.from({ length: 96 }, (_, index) => {
    const minute = index * 15;
    const inside = parts.find(
      ({ start, end }) =>
        (minute >= start && minute < end) || (minute + 1440 >= start && minute + 1440 < end),
    );
    return inside?.value ?? 0;
  });
}

export interface Bill {
  /** Lowest and highest value of the day. */
  fee: readonly [number, number];
  percent: readonly [number, number];
  total: readonly [number, number];
}
const range = (values: readonly number[]) => [Math.min(...values), Math.max(...values)] as const;
/** What a kilowatt-hour costs at an exchange price. Fees come first, then the percentage. */
export function billOf(draft: unknown, exchange: number): Bill | null {
  const windows = (fee: string) => valuesOfDay(at(draft, `elecfee/elecfeefixed/${fee}/windows`));
  const [fees, percents] = [windows("consumption_amt_kwh"), windows("consumption_percent_amt")];
  if (!fees || !percents) return null;
  return {
    fee: range(fees),
    percent: range(percents),
    total: range(fees.map((fee, index) => ((exchange + fee) * (100 + percents[index]!)) / 100)),
  };
}

// --- What follows from an edit ---

const allDetails = [
  "integration_method",
  "max_gap_seconds",
  "interval_seconds",
  "timestamp_reference",
] as const;
/** The units and details the server takes for each kind of reading, the usual unit first. */
const readings: Readonly<
  Record<string, { units: readonly string[]; details: readonly (typeof allDetails)[number][] }>
> = {
  power: { units: ["W", "kW"], details: ["integration_method", "max_gap_seconds"] },
  cumulative_energy: { units: ["kWh", "Wh"], details: ["max_gap_seconds"] },
  interval_energy: { units: ["kWh", "Wh"], details: ["interval_seconds", "timestamp_reference"] },
  temperature: { units: ["degC"], details: [] },
  presence: { units: ["1"], details: [] },
};

const isChannel = (path: Path) =>
  path.length === 3 && path[0] === "measurement" && path[1] === "channels";
/** What a sensor needs for another kind of reading: the stored value if it was of that kind. */
function detailFor(now: unknown, stored: unknown, quantity: unknown, key: string): unknown {
  const own = getAt(now, [key]) ?? null;
  const kind = readings[String(quantity)];
  if (!kind) return own;
  if (getAt(stored, ["quantity"]) === quantity) return getAt(stored, [key]) ?? null;
  // The server refuses a unit or a detail that belongs to another kind.
  if (key === "unit") return kind.units.includes(String(own)) ? own : kind.units[0];
  return kind.details.some((detail) => detail === key) ? own : null;
}

/** What the server only takes in one combination. */
const combinations: readonly [parent: RegExp, keys: readonly string[]][] = [
  [/^devices\/home_appliances\/[^/]+$/, ["consumption_wh", "duration_h", "load_profile_power_w"]],
  [/^devices\/heat_sources\/[^/]+$/, ["kind", "heat_pump"]],
  [/^devices\/heat_sources\/[^/]+\/heat_pump$/, ["preset", "custom_profile"]],
];
/** The settings that go back to the values of the server together with the one at the path. */
export function coupled(path: Path, draft: unknown, server: unknown): Path[] {
  const parent = path.slice(0, -1);
  // The unit and the details of a sensor belong to what it measures.
  const measures = (settings: unknown) => getAt(settings, [...parent, "quantity"]);
  if (isChannel(parent)) return measures(draft) === measures(server) ? [path] : [parent];
  // The electricity and the length of a run only depend on each other through its sections.
  const sections = (settings: unknown) =>
    getAt(settings, [...parent, "load_profile_power_w"]) != null;
  if (parent[1] === "home_appliances" && sections(draft) === sections(server)) return [path];
  const keys = combinations.find(([rule]) => rule.test(pathText(parent)))?.[1];
  return keys?.includes(path.at(-1)!) ? keys.map((key) => [...parent, key]) : [path];
}

/** Further edits that keep the settings together after one of them changes. */
export function followUps(draft: unknown, base: unknown, path: Path, value: unknown): Edit[] {
  const text = pathText(path);
  if (text === "prediction/hours" && hasNoPanels(draft)) {
    const hours = forecastHours({ prediction: { hours: value } });
    if (value !== hours) return [];
    return changing(draft, [editOf(`${importing}/import_json`, zeros(hours, [draft, base]))]);
  }
  // The server only accepts the data of a heat pump together with that kind of heating.
  const heater = /^(devices\/heat_sources\/[^/]+)\/kind$/.exec(text)?.[1];
  if (heater) {
    const data = `${heater}/heat_pump`;
    const pump = at(draft, data) ?? null;
    if (value === "heat_pump" && pump === null)
      return [editOf(data, at(base, data) ?? { preset: null })];
    if (value !== "heat_pump" && pump !== null) return [editOf(data, null)];
  }
  // The server takes either a model or own data.
  const pump = /^(devices\/heat_sources\/[^/]+\/heat_pump)\/(preset|custom_profile)$/.exec(text);
  if (pump && value != null) {
    const other = `${pump[1]}/${pump[2] === "preset" ? "custom_profile" : "preset"}`;
    return changing(draft, [editOf(other, null)]);
  }
  if (isChannel(path.slice(0, -1)) && path.at(-1) === "quantity") {
    const sensor = path.slice(0, -1);
    const now = getAt(draft, sensor);
    return ["unit", ...allDetails]
      .map((key): Edit => [[...sensor, key], detailFor(now, getAt(base, sensor), value, key)])
      .filter(([[...at], next]) => !deepEqual(getAt(draft, at) ?? null, next));
  }
  return [];
}

// --- The roof ---

/** A new side without direction, tilt and power: only the person knows them. */
export const newSide = (): Record<string, unknown> =>
  withRecommended(["pvforecast", "planes", "0"], {
    name: null,
    surface_azimuth: null,
    surface_tilt: null,
    peakpower: null,
  });
/** A copy under another name. Each side has a sensor of its own, so the copy starts without. */
export const copyOfSide = (side: unknown, name: string): Record<string, unknown> => ({
  ...(structuredClone(side) as Record<string, unknown>),
  name,
  measurement_key: null,
});
/** The peak power of all sides [kWp]. */
export const totalPower = (sides: readonly unknown[]): number =>
  Number(
    sides.reduce<number>((sum, side) => sum + (Number(at(side, "peakpower")) || 0), 0).toFixed(3),
  );
