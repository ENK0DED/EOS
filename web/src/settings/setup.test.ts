import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { Config } from "@/api";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import { blockPaths } from "./sections";
import { needsSetup, plansAutomatically, setupGaps, steps, setupBlocks } from "./setup";

const decode = (value: unknown): Config => Schema.decodeUnknownSync(Config)(value);
const withSection = (base: Config, section: string, patch: Record<string, unknown>): Config =>
  decode({
    ...base,
    [section]: { ...(base as Record<string, Record<string, unknown>>)[section], ...patch },
  });

describe("needsSetup", () => {
  it("asks for every forecast a plan needs on a fresh server (recorded a/config)", () => {
    const config = decode(fresh);
    expect(needsSetup(config)).toBe(true);
    expect(setupGaps(config).map((gap) => gap.section)).toEqual([
      "pvforecast",
      "load",
      "elecprice",
    ]);
  });

  it("is done when the forecasts have providers (recorded e/configured)", () => {
    const config = decode(configured);
    expect(needsSetup(config)).toBe(false);
    expect(setupGaps(config)).toEqual([]);
    expect(needsSetup(withSection(config, "feedintariff", { provider: null }))).toBe(false);
  });

  it("asks for panels when the solar provider computes from planes", () => {
    const config = withSection(decode(configured), "pvforecast", {
      provider: "PVForecastAkkudoktor",
      planes: [],
    });
    expect(setupGaps(config)).toEqual([{ step: "solar", reason: "planes", section: "pvforecast" }]);
    const withPlane = withSection(config, "pvforecast", { planes: [{ peakpower: 5 }] });
    expect(needsSetup(withPlane)).toBe(false);
  });

  it("does not ask for panels of a provider that delivers the forecast itself", () => {
    const config = withSection(decode(configured), "pvforecast", {
      provider: "PVForecastHomeAssistant",
      planes: null,
    });
    expect(needsSetup(config)).toBe(false);
  });

  it("treats an empty provider like a missing one", () => {
    expect(needsSetup(withSection(decode(configured), "load", { provider: "" }))).toBe(true);
  });

  it("tells automatic planning from forecasts only", () => {
    const config = decode(fresh);
    expect(plansAutomatically(config)).toBe(false);
    expect(plansAutomatically(withSection(config, "ems", { mode: "PREDICTION" }))).toBe(false);
    expect(plansAutomatically(withSection(config, "ems", { mode: "OPTIMIZATION" }))).toBe(true);
  });
});

describe("wizard write scope", () => {
  const paths = (id: string, draft: unknown) =>
    blockPaths(
      setupBlocks(
        steps.find((step) => step.id === id)!,
        draft,
      ),
      draft,
    ).map((path) => path.join("/"));
  it("limits location and planning to their named fields", () => {
    expect(paths("location", configured)).toEqual([
      "general/latitude",
      "general/longitude",
      "general/timezone_override",
    ]);
    expect(paths("planning", configured)).toEqual(["ems/mode", "ems/interval"]);
  });
  it("updates solar and load measurements only for providers that use them", () => {
    expect(paths("solar", { pvforecast: { provider: "PVForecastAkkudoktor" } })).toEqual([
      "pvforecast/provider",
      "measurement/pv_production_emr_keys",
      "pvforecast/akkudoktor",
      "pvforecast/planes",
    ]);
    expect(paths("solar", { pvforecast: { provider: "PVForecastImport", planes: [{}] } })).toEqual([
      "pvforecast/provider",
      "pvforecast/pvforecastimport",
    ]);
    expect(paths("load", { load: { provider: "LoadAkkudoktorAdjusted" } })).toEqual([
      "load/provider",
      "load/loadakkudoktor",
      "measurement/load_emr_keys",
    ]);
    expect(paths("load", { load: { provider: "LoadImport" } })).toEqual([
      "load/provider",
      "load/loadimport",
    ]);
  });
  it("includes the selected price providers and their shared settings", () => {
    expect(
      paths("prices", {
        elecprice: { provider: "ElecPriceFixed" },
        feedintariff: { provider: "FeedInTariffTibber" },
      }),
    ).toEqual([
      "elecprice/provider",
      "elecprice/elecpricefixed",
      "feedintariff/provider",
      "elecprice/tibber",
    ]);
  });
});
