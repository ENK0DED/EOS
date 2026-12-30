import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { Config } from "@/api";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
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

describe("parts of a step", () => {
  const parts = (id: string, draft: unknown, config: unknown = draft) =>
    setupBlocks(
      steps.find((step) => step.id === id)!,
      draft,
      config,
    ).map(({ path }) => path.join("/"));
  it("leaves what only some homes need to the settings pages, but keeps parts with an edit", () => {
    const fees = { elecfee: { provider: "ElecFeeFixed" } };
    const none = { elecfee: { provider: null } };
    expect(parts("prices", none, fees)).toContain("elecfee");
    expect(parts("prices", none)).toEqual(["elecprice", "feedintariff"]);
    const hours = (value: number) => ({
      prediction: { hours: value },
      optimization: { horizon_hours: 24 },
    });
    expect(parts("planning", hours(48))).toEqual(["ems"]);
    expect(parts("planning", hours(24), hours(48))).toEqual(["ems", "prediction"]);
    expect(parts("planning", hours(12))).toEqual(["ems", "prediction", "optimization"]);
    const planes = (list: unknown[]) => ({
      pvforecast: { provider: "PVForecastImport", planes: list },
    });
    expect(parts("solar", planes([]), planes([{}]))).toContain("pvforecast/planes");
    expect(parts("solar", planes([]))).toEqual(["pvforecast/provider", "pvforecast"]);
  });
});
