/** Identify the providers and solar planes required for first-run planning. */
import { Array as Arr } from "effect";
import type { Config } from "@/api";
import { usesPlanes } from "./schema";

/**
 * The forecasts every planning run reads (`PlanningRequest._forecasts` in
 * `src/akkudoktoreos/optimization/request/request.py`): without a provider a series is missing
 * and the run fails.
 */
export const forecastSections = ["pvforecast", "load", "elecprice", "feedintariff"] as const;
export type ForecastSection = (typeof forecastSections)[number];

export type SetupStep = "location" | "solar" | "load" | "prices" | "planning";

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
  feedintariff: "prices",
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
