/** Find out what a first plan needs, and lead through it in steps. */
import type { Config } from "@/api";
import { getAt } from "./draft";
import type { ReadinessState } from "./readiness";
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
  /** The page whose missing answers count for the step. */
  page?: SectionId;
  blocks: readonly Block[];
}[] = [
  { id: "found", areas: [], blocks: [] },
  {
    id: "location",
    areas: ["location", "weather"],
    page: "location",
    blocks: [settings("general"), provider("weather")],
  },
  {
    id: "solar",
    areas: ["pv"],
    page: "solar",
    blocks: [panels, { kind: "planes", path: ["pvforecast", "planes"] }, provider("pvforecast")],
  },
  {
    id: "devices",
    areas: ["devices"],
    page: "battery",
    // The plan needs an inverter for each battery.
    blocks: [entries("batteries"), entries("inverters")],
  },
  {
    id: "prices",
    areas: ["prices"],
    page: "prices",
    blocks: [provider("elecprice"), provider("elecfee"), provider("feedintariff")],
  },
  { id: "load", areas: ["load"], page: "consumption", blocks: [provider("load")] },
  { id: "finish", areas: ["horizon"], blocks: [] },
];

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
  reason: "location" | "weather" | "pvforecast" | "planes" | "load" | "elecprice" | "horizon";
}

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
  if (!source("elecprice")) gaps.push({ step: "prices", reason: "elecprice" });
  if (!source("load")) gaps.push({ step: "load", reason: "load" });
  if (horizonTooLong(config)) gaps.push({ step: "finish", reason: "horizon" });
  return gaps;
}

/** Whether the first-run set-up has to be shown: a forecast every run needs has no source. */
export const needsSetup = (config: Config): boolean =>
  setupGaps(config).some(
    ({ reason }) => reason !== "horizon" && reason !== "weather" && reason !== "location",
  );

/**
 * The steps with something missing.
 *
 * @param draft - The settings with the open edits. The server's answer is about those in effect,
 *   so it counts only while nothing is edited.
 */
export function openSteps(
  draft: unknown,
  readiness: ReadinessState,
  edited: boolean = false,
): SetupStep[] {
  const gaps = setupGaps(draft);
  const server = typeof readiness === "object" && !edited ? readiness.areas : null;
  return steps
    .filter(
      ({ id, areas, page }) =>
        (server
          ? areas.some((area) => server[area]?.length)
          : gaps.some(({ step }) => step === id)) ||
        sections.some((section) => section.id === page && hasGap(section, draft)),
    )
    .map(({ id }) => id);
}

/** Whether Wattwerk plans by itself; `PREDICTION` only updates forecasts, `DISABLED` does nothing. */
export const plansAutomatically = (config: Config): boolean => config.ems?.mode === "OPTIMIZATION";
