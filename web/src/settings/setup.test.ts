import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { Config } from "@/api";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import { needsSetup, openSteps, plansAutomatically, setupGaps } from "./setup";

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
    expect(setupGaps(config).map((gap) => gap.reason)).toEqual([
      "weather",
      "pvforecast",
      "inverter",
      "elecprice",
      "load",
    ]);
  });

  it("is done when the forecasts have providers (recorded e/configured)", () => {
    const config = decode(configured);
    expect(needsSetup(config)).toBe(false);
    expect(setupGaps(config)).toEqual([{ step: "location", reason: "weather" }]);
    expect(needsSetup(withSection(config, "feedintariff", { provider: null }))).toBe(false);
  });

  it("asks for panels when the solar provider computes from planes", () => {
    const config = withSection(decode(configured), "pvforecast", {
      provider: "PVForecastAkkudoktor",
      planes: [],
    });
    expect(setupGaps(config)).toContainEqual({ step: "solar", reason: "planes" });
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

  it("follows the answer of the server, but its own rules without one or with open edits", () => {
    const areas = { pv: [], weather: ["No weather provider is selected."], measurements: ["x"] };
    const readiness = { ready: false, areas, hints: {} };
    const rules = ["location", "solar", "devices", "prices", "load"];
    expect(openSteps(fresh, readiness)).toEqual(["location"]);
    const edit = (path: string) => [{ path: path.split("/"), value: null }];
    // An edit replaces the answer only for its own step.
    expect(openSteps(fresh, readiness, edit("pvforecast/provider"))).toEqual(["location", "solar"]);
    const devices = { ...readiness, areas: { devices: ["No inverter is configured."] } };
    expect(openSteps(fresh, devices, edit("general/latitude"))).toEqual(["location", "devices"]);
    expect(openSteps(fresh, "failed")).toEqual(rules);
    const short = withSection(decode(configured), "prediction", { hours: 1 });
    expect(openSteps(short, "absent")).toEqual(["location", "finish"]);
    expect(needsSetup(short)).toBe(false);
  });

  it("asks for the data of a battery only where its type does not give them", () => {
    const battery = (own: object) =>
      withSection(decode(configured), "devices", {
        batteries: { bat1: { device_id: "bat1", profile_adjustment: {}, ...own } },
        inverters: { inv1: { device_id: "inv1", inverter_profile: "x", battery_id: "bat1" } },
      });
    const ready = { ready: true, areas: {}, hints: {} };
    const given = { effective_nominal_capacity_wh: 8000, effective_max_charge_power_w: 5000 };
    expect(openSteps(battery({}), "failed")).toContain("devices");
    expect(openSteps(battery({}), ready)).toEqual([]);
    expect(openSteps(battery(given), "failed")).toContain("devices");
    expect(openSteps(battery({ ...given, battery_profile: "x" }), "failed")).not.toContain(
      "devices",
    );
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
