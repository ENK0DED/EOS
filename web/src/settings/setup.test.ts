import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { Config } from "@/api";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import { needsSetup, plansAutomatically, setupGaps } from "./setup";

const decode = (value: unknown): Config => Schema.decodeUnknownSync(Config)(value);
const withSection = (base: Config, section: string, patch: Record<string, unknown>): Config =>
  decode({
    ...base,
    [section]: { ...(base as Record<string, Record<string, unknown>>)[section], ...patch },
  });

describe("needsSetup", () => {
  it("asks for every forecast provider on a fresh server (recorded a/config)", () => {
    const config = decode(fresh);
    expect(needsSetup(config)).toBe(true);
    expect(setupGaps(config).map((gap) => gap.section)).toEqual([
      "pvforecast",
      "load",
      "elecprice",
      "feedintariff",
    ]);
  });

  it("is done when the four forecasts have providers (recorded e/configured)", () => {
    const config = decode(configured);
    expect(needsSetup(config)).toBe(false);
    expect(setupGaps(config)).toEqual([]);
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
