/** Identify the providers and solar planes required for first-run planning. */
import { Array as Arr } from "effect";
import type { Config } from "@/api";
import { deepEqual, getAt } from "./draft";
import type { ReadinessState } from "./readiness";
import { blockPaths, type Block } from "./sections";
import { usesPlanes, type Path } from "./schema";

/** The forecasts without which a planning run fails. A missing feed-in tariff counts as 0. */
const forecastSections = ["pvforecast", "load", "elecprice"] as const;
export type ForecastSection = (typeof forecastSections)[number];

export type SetupStep = "location" | "solar" | "weather" | "load" | "prices" | "planning";

/** The steps with the area of the server's readiness that each one completes. */
export const steps: readonly { id: SetupStep; area: string; blocks: readonly Block[] }[] = [
  {
    id: "location",
    area: "location",
    blocks: [
      { kind: "fields", path: ["general"], fields: ["latitude", "longitude", "timezone_override"] },
    ],
  },
  {
    id: "solar",
    area: "pv",
    blocks: [{ kind: "provider", section: "pvforecast" }, { kind: "planes" }],
  },
  {
    id: "weather",
    area: "weather",
    blocks: [{ kind: "provider", section: "weather" }],
  },
  {
    id: "load",
    area: "load",
    blocks: [{ kind: "provider", section: "load" }],
  },
  {
    id: "prices",
    area: "prices",
    blocks: [
      { kind: "provider", section: "elecprice" },
      { kind: "provider", section: "feedintariff" },
      { kind: "provider", section: "elecfee" },
    ],
  },
  {
    id: "planning",
    area: "horizon",
    blocks: [
      { kind: "fields", path: ["ems"], fields: ["mode", "interval"] },
      { kind: "fields", path: ["prediction"], fields: ["hours"] },
      { kind: "fields", path: ["optimization"], fields: ["horizon_hours"] },
    ],
  },
];

/** Whether the forecasts end before the plan does, so that every run fails. */
const horizonTooLong = (config: unknown): boolean => {
  const horizon = getAt(config, ["optimization", "horizon_hours"]);
  return (
    typeof horizon === "number" && Number(getAt(config, ["prediction", "hours"]) ?? 0) < horizon
  );
};

/**
 * The parts of a step. What only some homes have to complete is left to the full settings page
 * otherwise: the planes of an inactive provider, fees nobody chose and horizons that fit. A part
 * with an edit stays, so that the edit can be seen and changed until it is applied.
 */
export function setupBlocks(step: (typeof steps)[number], draft: unknown, config: unknown = draft) {
  const provider = getAt(draft, ["pvforecast", "provider"]);
  const edited = (path: Path) =>
    !deepEqual(getAt(draft, path) ?? null, getAt(config, path) ?? null);
  return step.blocks.filter((block) => {
    if (block.kind === "planes")
      return (
        (typeof provider === "string" && usesPlanes(provider)) || edited(["pvforecast", "planes"])
      );
    if (block.kind === "provider" && block.section === "elecfee")
      return !!getAt(draft, ["elecfee", "provider"]) || edited(["elecfee"]);
    if (block.kind === "fields" && block.path[0] !== "ems" && block.path[0] !== "general")
      return horizonTooLong(config) || block.fields.some((field) => edited([...block.path, field]));
    return true;
  });
}

/**
 * The paths a step writes: its fields, and everything of the forecasts it chooses a source for.
 * So the settings of a provider that was just deselected are not left behind.
 */
export const setupPaths = (blocks: readonly Block[], draft: unknown): Path[] => [
  ...blockPaths(blocks, draft),
  ...blocks.flatMap((block) => (block.kind === "provider" ? [[block.section]] : [])),
];

export type SetupGap =
  | { step: "solar" | "load" | "prices"; reason: "provider"; section: ForecastSection }
  | { step: "solar"; reason: "planes"; section: "pvforecast" }
  | { step: "planning"; reason: "horizon"; section: "optimization" };

type Section = { provider?: unknown; planes?: unknown } | null | undefined;

const sectionOf = (config: Config, key: ForecastSection): Section =>
  (config as Record<string, unknown>)[key] as Section;

const stepOf: Record<ForecastSection, "solar" | "load" | "prices"> = {
  pvforecast: "solar",
  load: "load",
  elecprice: "prices",
};

/** What keeps EOS from planning, in the order of the set-up. */
export function setupGaps(config: Config): SetupGap[] {
  const sources = Arr.flatMap(forecastSections, (key): SetupGap[] => {
    const section = sectionOf(config, key);
    const provider = section?.provider;
    if (typeof provider !== "string" || provider === "") {
      return [{ step: stepOf[key], reason: "provider", section: key }];
    }
    const planes = section?.planes;
    if (
      key === "pvforecast" &&
      usesPlanes(provider) &&
      // The site at PVNode can describe the panels.
      !(provider === "PVForecastPVNode" && getAt(section, ["pvnode", "site_id"])) &&
      !(Array.isArray(planes) && planes.length > 0)
    ) {
      return [{ step: "solar", reason: "planes", section: "pvforecast" }];
    }
    return [];
  });
  return horizonTooLong(config)
    ? [...sources, { step: "planning", reason: "horizon", section: "optimization" }]
    : sources;
}

/** Whether the first-run set-up has to be shown: a forecast every run needs has no source. */
export const needsSetup = (config: Config): boolean =>
  setupGaps(config).some(({ reason }) => reason !== "horizon");

/** The steps with something missing: as the server says, else as far as this page can tell. */
export function openSteps(config: Config, readiness: ReadinessState): SetupStep[] {
  if (typeof readiness === "object")
    return steps.filter(({ area }) => readiness.areas[area]?.length).map(({ id }) => id);
  const gaps = setupGaps(config);
  return steps.filter(({ id }) => gaps.some(({ step }) => step === id)).map(({ id }) => id);
}

/** Whether EOS plans by itself; `PREDICTION` only updates forecasts, `DISABLED` does nothing. */
export const plansAutomatically = (config: Config): boolean => config.ems?.mode === "OPTIMIZATION";
