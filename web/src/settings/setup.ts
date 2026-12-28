/** Identify the providers and solar planes required for first-run planning. */
import { Array as Arr } from "effect";
import type { Config } from "@/api";
import { getAt } from "./draft";
import type { Block } from "./sections";
import { usesPlanes } from "./schema";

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
    ],
  },
  {
    id: "planning",
    area: "horizon",
    blocks: [{ kind: "fields", path: ["ems"], fields: ["mode", "interval"] }],
  },
];

/** Inactive providers' plane lists belong to the full settings page. */
export function setupBlocks(step: (typeof steps)[number], draft: unknown) {
  const provider = getAt(draft, ["pvforecast", "provider"]);
  return step.blocks.filter(
    (block) => block.kind !== "planes" || (typeof provider === "string" && usesPlanes(provider)),
  );
}

export type SetupGap =
  | { step: "solar" | "load" | "prices"; reason: "provider"; section: ForecastSection }
  | { step: "solar"; reason: "planes"; section: "pvforecast" };

type Section = { provider?: unknown; planes?: unknown } | null | undefined;

const sectionOf = (config: Config, key: ForecastSection): Section =>
  (config as Record<string, unknown>)[key] as Section;

const stepOf: Record<ForecastSection, "solar" | "load" | "prices"> = {
  pvforecast: "solar",
  load: "load",
  elecprice: "prices",
};

/** What is missing before EOS can plan, in the order of the set-up. */
export function setupGaps(config: Config): SetupGap[] {
  return Arr.flatMap(forecastSections, (key): SetupGap[] => {
    const section = sectionOf(config, key);
    const provider = section?.provider;
    if (typeof provider !== "string" || provider === "") {
      return [{ step: stepOf[key], reason: "provider", section: key }];
    }
    const planes = section?.planes;
    if (
      key === "pvforecast" &&
      usesPlanes(provider) &&
      !(Array.isArray(planes) && planes.length > 0)
    ) {
      return [{ step: "solar", reason: "planes", section: "pvforecast" }];
    }
    return [];
  });
}

/** Whether the first-run set-up has to be shown: a forecast every run needs has no source. */
export const needsSetup = (config: Config): boolean => setupGaps(config).length > 0;

/** Whether EOS plans by itself; `PREDICTION` only updates forecasts, `DISABLED` does nothing. */
export const plansAutomatically = (config: Config): boolean => config.ems?.mode === "OPTIMIZATION";
