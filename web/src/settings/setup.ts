/** Find out what a first plan needs, and lead through it in steps. */
import type { Config } from "@/api";
import { getAt, touches, type Change } from "./draft";
import { idsAt, looseBatteries } from "./entries";
import { settingOf, type ReadinessState } from "./readiness";
import { usesPlanes } from "./schema";
import { hasGap, panels, sections, type Block, type SectionId } from "./sections";

export type SetupStep = "found" | "location" | "solar" | "devices" | "prices" | "load" | "finish";

const settings = (path: string): Block => ({ kind: "settings", path: path.split("/") });
const entries = (group: string): Block => ({ kind: "entries", path: ["devices", group] });
const provider = (path: string): Block => ({ kind: "provider", path: [path] });

/** The steps with the areas of the server's readiness that each one completes. */
export const steps: readonly {
  id: SetupStep;
  areas: readonly string[];
  /** The pages whose missing answers count for the step. */
  pages?: readonly SectionId[];
  blocks: readonly Block[];
}[] = [
  { id: "found", areas: [], blocks: [] },
  {
    id: "location",
    areas: ["location", "weather"],
    pages: ["location"],
    blocks: [settings("general"), provider("weather")],
  },
  {
    id: "solar",
    areas: ["pv"],
    pages: ["solar"],
    blocks: [panels, { kind: "planes", path: ["pvforecast", "planes"] }, provider("pvforecast")],
  },
  {
    id: "devices",
    areas: ["devices"],
    pages: ["battery", "inverter", "car"],
    // The plan needs an inverter for each battery.
    blocks: [entries("batteries"), entries("inverters")],
  },
  {
    id: "prices",
    areas: ["prices"],
    pages: ["prices"],
    blocks: [provider("elecprice"), provider("elecfee"), provider("feedintariff")],
  },
  { id: "load", areas: ["load"], pages: ["consumption"], blocks: [provider("load")] },
  { id: "finish", areas: ["horizon"], blocks: [] },
];

/** The parts of the settings that decide about an area of the server's readiness. */
const areaRoots: Readonly<Record<string, readonly string[]>> = {
  location: ["general"],
  weather: ["weather"],
  pv: ["pvforecast"],
  devices: ["devices"],
  prices: ["elecprice", "elecfee", "feedintariff"],
  load: ["load", "measurement"],
  horizon: ["prediction", "optimization", "ems"],
};
/** Whether the server's answer still holds for these areas. An edit elsewhere does not matter. */
export const holdsFor = (
  areas: readonly string[],
  pending: readonly Pick<Change, "path">[],
): boolean =>
  !pending.some(({ path }) => areas.some((area) => areaRoots[area]?.includes(path[0]!)));

/** Whether the forecasts end before the plan does, so that every run fails. */
const horizonTooLong = (config: unknown): boolean => {
  const horizon = getAt(config, ["optimization", "horizon_hours"]);
  return (
    typeof horizon === "number" && Number(getAt(config, ["prediction", "hours"]) ?? 0) < horizon
  );
};

export interface SetupGap {
  step: SetupStep;
  /** The key of the text and, for a source, the part of the configuration. */
  reason:
    | "location"
    | "weather"
    | "pvforecast"
    | "planes"
    | "devices"
    | "inverter"
    | "load"
    | "meters"
    | "elecprice"
    | "fees"
    | "horizon";
}

const isEmpty = (value: unknown): boolean =>
  value == null || value === "" || (Array.isArray(value) && value.length === 0);

/** Whether an inverter exists and each battery has exactly one. */
const invertersFit = (config: unknown): boolean => {
  const inverters = idsAt(config, ["devices", "inverters"]);
  const batteries = idsAt(config, ["devices", "batteries"]);
  const connected = inverters
    .map((id) => getAt(config, ["devices", "inverters", id, "battery_id"]))
    .filter((id) => id != null)
    .map(String);
  return (
    inverters.length > 0 &&
    looseBatteries(config).length === 0 &&
    new Set(connected).size === connected.length &&
    connected.every((id) => batteries.includes(id))
  );
};

/** What keeps Wattwerk from planning, in the order of the set-up. */
export function setupGaps(config: unknown): SetupGap[] {
  const source = (section: string) => {
    const chosen = getAt(config, [section, "provider"]);
    return typeof chosen === "string" && chosen !== "" ? chosen : null;
  };
  const gaps: SetupGap[] = [];
  const located = ["latitude", "longitude"].every(
    (key) => typeof getAt(config, ["general", key]) === "number",
  );
  if (!located) gaps.push({ step: "location", reason: "location" });
  if (!source("weather")) gaps.push({ step: "location", reason: "weather" });
  const solar = source("pvforecast");
  const planes = getAt(config, ["pvforecast", "planes"]);
  if (!solar) gaps.push({ step: "solar", reason: "pvforecast" });
  else if (
    usesPlanes(solar) &&
    // The site at PVNode can describe the panels.
    !(solar === "PVForecastPVNode" && getAt(config, ["pvforecast", "pvnode", "site_id"])) &&
    !(Array.isArray(planes) && planes.length > 0)
  )
    gaps.push({ step: "solar", reason: "planes" });
  const plannable = ["batteries", "electric_vehicles", "home_appliances"];
  if (plannable.every((group) => !idsAt(config, ["devices", group]).length))
    gaps.push({ step: "devices", reason: "devices" });
  if (!invertersFit(config)) gaps.push({ step: "devices", reason: "inverter" });
  if (!source("elecprice")) gaps.push({ step: "prices", reason: "elecprice" });
  const fees = [
    "consumption_amt_kwh",
    "consumption_percent_amt",
    "feedin_amt_kwh",
    "feedin_percent_amt",
  ];
  if (
    source("elecfee") === "ElecFeeFixed" &&
    fees.every((fee) => isEmpty(getAt(config, ["elecfee", "elecfeefixed", fee, "windows"])))
  )
    gaps.push({ step: "prices", reason: "fees" });
  if (!source("load")) gaps.push({ step: "load", reason: "load" });
  else if (
    source("load") === "LoadAkkudoktorAdjusted" &&
    isEmpty(getAt(config, ["measurement", "load_emr_keys"]))
  )
    gaps.push({ step: "load", reason: "meters" });
  if (horizonTooLong(config)) gaps.push({ step: "finish", reason: "horizon" });
  return gaps;
}

/** Whether the first-run set-up has to be shown: a forecast every run needs has no source. */
export const needsSetup = (config: Config): boolean =>
  setupGaps(config).some(({ reason }) =>
    ["pvforecast", "planes", "elecprice", "load"].includes(reason),
  );

/**
 * The steps with something missing.
 *
 * @param draft - The settings with the open edits.
 * @param pending - The open edits. The server's answer is about the settings in effect, so it
 *   counts only for steps without one.
 */
export function openSteps(
  draft: unknown,
  readiness: ReadinessState,
  pending: readonly Pick<Change, "path">[] = [],
): SetupStep[] {
  const gaps = setupGaps(draft);
  const server = typeof readiness === "object" ? readiness.areas : null;
  return steps
    .filter(({ id, areas, pages }) =>
      server && holdsFor(areas, pending)
        ? areas.some((area) => server[area]?.length)
        : gaps.some(({ step }) => step === id) ||
          sections.some((section) => pages?.includes(section.id) && hasGap(section, draft)),
    )
    .map(({ id }) => id);
}

/** Solar forecasts with requirements that only the server checks. */
const checkedByServer = [
  "PVForecastAdaptiveAkkudoktor",
  "PVForecastHomeAssistant",
  "PVForecastPVNode",
];

/**
 * Whether a step without a gap is known to be complete, so that it can have a tick. The rules of
 * this page are fewer than those of the server. What the server missed before still counts until
 * an edit reaches its setting.
 */
export function isConfirmed(
  { id, areas, pages }: (typeof steps)[number],
  draft: unknown,
  readiness: ReadinessState,
  pending: readonly Pick<Change, "path">[] = [],
): boolean {
  const server = typeof readiness === "object" ? readiness.areas : null;
  if (server && holdsFor(areas, pending)) return true;
  if (!pages) return false;
  if (id === "solar" && checkedByServer.includes(String(getAt(draft, ["pvforecast", "provider"]))))
    return false;
  return !areas
    .flatMap((area) => server?.[area] ?? [])
    .some((sentence) => {
      const path = settingOf(sentence, draft);
      return path && !pending.some((change) => touches(change, path));
    });
}

/** Whether Wattwerk plans by itself; `PREDICTION` only updates forecasts, `DISABLED` does nothing. */
export const plansAutomatically = (config: Config): boolean => config.ems?.mode === "OPTIMIZATION";
