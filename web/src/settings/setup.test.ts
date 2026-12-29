import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { Config } from "@/api";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import { blockPaths } from "./sections";
import { needsSetup, openSteps, plansAutomatically, setupBlocks, setupGaps, steps } from "./setup";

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

  it("accepts a site at PVNode instead of panels", () => {
    const pvnode = { provider: "PVForecastPVNode", planes: null, pvnode: { site_id: "s-1" } };
    expect(needsSetup(withSection(decode(configured), "pvforecast", pvnode))).toBe(false);
    const nothing = { ...pvnode, pvnode: { site_id: null } };
    expect(needsSetup(withSection(decode(configured), "pvforecast", nothing))).toBe(true);
  });

  it("follows the answer of the server, and its own rules only without one", () => {
    const areas = { pv: [], weather: ["No weather provider is selected."], devices: ["x"] };
    expect(openSteps(decode(fresh), { ready: false, areas, hints: {} })).toEqual(["weather"]);
    expect(openSteps(decode(fresh), "failed")).toEqual(["solar", "load", "prices"]);
    expect(openSteps(decode(configured), "absent")).toEqual([]);
    const short = withSection(decode(configured), "prediction", { hours: 1 });
    expect(openSteps(short, "absent")).toEqual(["planning"]);
    expect(needsSetup(short)).toBe(false);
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
    const short = { prediction: { hours: 24 }, optimization: { horizon_hours: 48 } };
    expect(paths("planning", short)).toEqual([
      "ems/mode",
      "ems/interval",
      "prediction/hours",
      "optimization/horizon_hours",
    ]);
  });
  it("keeps the parts with an edit, and leaves the settings of a deselected provider", () => {
    const step = (id: string) => steps.find((step) => step.id === id)!;
    const kinds = (id: string, draft: unknown, config: unknown) =>
      setupBlocks(step(id), draft, config).map((block) =>
        "section" in block ? block.section : block.kind,
      );
    const fees = { elecfee: { provider: "ElecFeeFixed", elecfeefixed: { fee: 1 } } };
    const cleared = { elecfee: { provider: null, elecfeefixed: { fee: 2 } } };
    expect(kinds("prices", cleared, fees)).toContain("elecfee");
    expect(kinds("prices", cleared, cleared)).not.toContain("elecfee");
    const fields = setupBlocks(step("prices"), cleared, fees);
    expect(blockPaths(fields, cleared)).toContainEqual(["elecfee", "provider"]);
    expect(blockPaths(fields, cleared)).not.toContainEqual(["elecfee", "elecfeefixed"]);
    const hours = (value: number) => ({
      prediction: { hours: value },
      optimization: { horizon_hours: 24 },
    });
    expect(kinds("planning", hours(24), hours(48))).toHaveLength(2);
    expect(kinds("planning", hours(48), hours(48))).toHaveLength(1);
    const planes = (list: unknown[]) => ({
      pvforecast: { provider: "PVForecastImport", planes: list },
    });
    expect(kinds("solar", planes([]), planes([{}]))).toContain("planes");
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
        elecfee: { provider: "ElecFeeFixed" },
      }),
    ).toEqual([
      "elecprice/provider",
      "elecprice/elecpricefixed",
      "feedintariff/provider",
      "elecprice/tibber",
      "elecfee/provider",
      "elecfee/elecfeefixed",
    ]);
  });
});
