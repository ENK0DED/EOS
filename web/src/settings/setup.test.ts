import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { Config } from "@/api";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import { isConfirmed, needsSetup, openSteps, plansAutomatically, setupGaps, steps } from "./setup";

const decode = (value: unknown): Config => Schema.decodeUnknownSync(Config)(value);
const withSection = (base: Config, section: string, patch: Record<string, unknown>): Config =>
  decode({
    ...base,
    [section]: { ...(base as Record<string, Record<string, unknown>>)[section], ...patch },
  });

/** An inverter whose type gives its power. */
const rated = { inverter_profile: "x", effective_nominal_power_w: 5000 };

describe("needsSetup", () => {
  it("asks for every forecast a plan needs on a fresh server (recorded a/config)", () => {
    const config = decode(fresh);
    expect(needsSetup(config)).toBe(true);
    expect(setupGaps(config).map((gap) => gap.reason)).toEqual([
      "weather",
      "pvforecast",
      "devices",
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
        inverters: { inv1: { ...rated, device_id: "inv1", battery_id: "bat1" } },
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

  it("asks for one complete inverter for each battery, and for something to plan", () => {
    const home = (inverters: Record<string, object>, batteries: object = { bat1: battery }) =>
      openSteps(withSection(decode(configured), "devices", { batteries, inverters }), "failed");
    const size = { effective_nominal_capacity_wh: 8000, effective_max_charge_power_w: 5000 };
    const battery = { battery_profile: "x", profile_adjustment: {}, ...size };
    const inverter = { ...rated, battery_id: "bat1" };
    expect(home({ inv1: inverter })).not.toContain("devices");
    expect(home({ inv1: { battery_id: "bat1", profile_adjustment: {} } })).toContain("devices");
    expect(home({ inv1: inverter, inv2: inverter })).toContain("devices");
    expect(home({ inv1: { ...inverter, battery_id: "gone" } })).toContain("devices");
    const empty = { batteries: {}, inverters: { inv1: rated } };
    const others = { electric_vehicles: {}, home_appliances: {} };
    const nothing = withSection(decode(configured), "devices", { ...empty, ...others });
    expect(setupGaps(nothing)).toContainEqual({ step: "devices", reason: "devices" });
  });

  it("asks for meters and fees only where the chosen source needs them", () => {
    const load = withSection(decode(configured), "load", { provider: "LoadAkkudoktorAdjusted" });
    const meters = { step: "load", reason: "meters" };
    expect(setupGaps(withSection(load, "measurement", { load_emr_keys: null }))).toContainEqual(
      meters,
    );
    expect(
      setupGaps(withSection(load, "measurement", { load_emr_keys: ["a"] })),
    ).not.toContainEqual(meters);
    const fees = withSection(decode(configured), "elecfee", { provider: "ElecFeeFixed" });
    expect(setupGaps(fees)).toContainEqual({ step: "prices", reason: "fees" });
  });

  it("confirms a step only when nothing the server missed is left", () => {
    const step = (id: string) => steps.find((item) => item.id === id)!;
    const edit = (path: string) => [{ path: path.split("/"), value: 1 }];
    const areas = {
      location: ["Latitude and longitude are not set."],
      load: ["measurement.load_emr_keys is not set."],
    };
    const readiness = { ready: false, areas, hints: {} };
    const config = decode(configured);
    expect(isConfirmed(step("prices"), config, readiness)).toBe(true);
    expect(isConfirmed(step("location"), config, readiness, edit("general/latitude"))).toBe(true);
    expect(isConfirmed(step("location"), config, readiness, edit("weather/provider"))).toBe(false);
    expect(isConfirmed(step("load"), config, readiness, edit("load/provider"))).toBe(false);
    expect(isConfirmed(step("load"), config, readiness, edit("measurement/load_emr_keys"))).toBe(
      true,
    );
    const own = withSection(config, "pvforecast", { provider: "PVForecastHomeAssistant" });
    expect(isConfirmed(step("solar"), own, "failed")).toBe(false);
    expect(isConfirmed(step("finish"), config, readiness, edit("ems/mode"))).toBe(false);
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
