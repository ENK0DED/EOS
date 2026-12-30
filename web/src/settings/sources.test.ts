import { describe, expect, it } from "vitest";
import fresh from "./fixtures/config-default.json";
import { getAt, setAt } from "./draft";
import { allDay } from "./controls/windows";
import {
  billOf,
  contractEdits,
  contractOf,
  countsFeesTwice,
  feedInEdits,
  feedInOf,
  coupled,
  followUps,
  hoursWithoutPanels,
  sourceEdits,
  sourcesOf,
  valuesOfDay,
  withoutPanels,
  withPanels,
  type Edit,
} from "./sources";

const apply = (config: unknown, edits: readonly Edit[]) =>
  edits.reduce((draft, [path, value]) => setAt(draft, path, value), config);
const at = (config: unknown, path: string) => getAt(config, path.split("/"));
const set = (config: unknown, path: string, value: unknown) =>
  setAt(config, path.split("/"), value);
const importJson = "pvforecast/pvforecastimport/import_json";

describe("the sources of an area", () => {
  it("are those of the server, the one that fits first, also when the catalog does not know one", () => {
    const newer = set(fresh, "load/providers", ["LoadFuture", "LoadAkkudoktor"]);
    expect(sourcesOf(newer, "load").map(({ id, recommended }) => [id, recommended])).toEqual([
      ["LoadAkkudoktor", true],
      ["LoadFuture", false],
    ]);
    const stored = set(newer, "load/provider", "LoadVrm");
    expect(sourcesOf(stored, "load").map(({ id }) => id)).toContain("LoadVrm");
    const older = set(fresh, "load/providers", undefined);
    const metered = set(older, "measurement/load_emr_keys", ["load"]);
    expect(sourcesOf(metered, "load")[0]!.id).toBe("LoadAkkudoktorAdjusted");
  });
});

describe("a home without solar panels", () => {
  const none = apply(fresh, withoutPanels(fresh, fresh));
  it("has a forecast of zeros for all hours, which is recognised again", () => {
    expect(at(none, "pvforecast/provider")).toBe("PVForecastImport");
    expect(hoursWithoutPanels(none)).toBe(at(fresh, "prediction/hours"));
    expect(hoursWithoutPanels(set(none, importJson, '{"pvforecast_ac_power":[0,120]}'))).toBe(null);
    expect(hoursWithoutPanels(set(none, importJson, "{"))).toBe(null);
    expect(withoutPanels(none, fresh)).toEqual([]);
  });

  it("follows the length of the forecast and returns to the stored text", () => {
    const path = ["prediction", "hours"];
    const longer = apply(set(none, "prediction/hours", 72), followUps(none, none, path, 72));
    expect(hoursWithoutPanels(longer)).toBe(72);
    const hours = at(none, "prediction/hours");
    const back = apply(
      set(longer, "prediction/hours", hours),
      followUps(longer, none, path, hours),
    );
    expect(back).toEqual(none);
    expect(followUps(none, none, path, null)).toEqual([]);
    expect(followUps(fresh, fresh, path, 72)).toEqual([]);
  });

  it("takes either a model of a heat pump or own data", () => {
    const pump = "devices/heat_sources/hp/heat_pump";
    const own = set(set(fresh, `${pump}/preset`, null), `${pump}/custom_profile`, {});
    const other = (draft: unknown, key: string, value: unknown) =>
      followUps(draft, fresh, `${pump}/${key}`.split("/"), value).map(([path]) => path.at(-1));
    expect(other(own, "preset", "aira_12")).toEqual(["custom_profile"]);
    const model = set(fresh, `${pump}/preset`, "aira_12");
    expect(other(model, "custom_profile", {})).toEqual(["preset"]);
    expect(other(model, "custom_profile", null)).toEqual([]);
    const preset = `${pump}/preset`.split("/");
    expect(coupled(preset, model, own).map((path) => path.at(-1))).toEqual([
      "preset",
      "custom_profile",
    ]);
    // The electricity and the length of a run are separate as long as no sections replace them.
    const run = "devices/home_appliances/washer";
    const plain = set(fresh, run, { consumption_wh: 1500, duration_h: 2 });
    const electricity = `${run}/consumption_wh`.split("/");
    expect(coupled(electricity, plain, plain)).toEqual([electricity]);
    const sections = set(fresh, run, { load_profile_power_w: [900] });
    expect(coupled(electricity, plain, sections)).toHaveLength(3);
  });

  it("gives a sensor what its kind of reading needs, and the stored values back", () => {
    // The key may hold a slash.
    const sensor = ["measurement", "channels", "meter/kitchen"];
    const change = (draft: unknown, base: unknown, quantity: string) =>
      followUps(draft, base, [...sensor, "quantity"], quantity).reduce<unknown>(
        (next, [path, value]) => setAt(next, path, value),
        setAt(draft, [...sensor, "quantity"], quantity),
      );
    const none = { integration_method: null, max_gap_seconds: null };
    const meter = { ...none, quantity: "cumulative_energy", unit: "Wh", max_gap_seconds: 1100 };
    const stored = setAt(fresh as unknown, sensor, meter);
    const warm = change(stored, stored, "temperature");
    expect(getAt(warm, sensor)).toEqual({ ...none, quantity: "temperature", unit: "degC" });
    expect(change(warm, stored, "cumulative_energy")).toEqual(stored);
    const unit = [...sensor, "unit"];
    expect(coupled(unit, warm, stored)).toEqual([sensor]);
    expect(coupled(unit, stored, stored)).toEqual([unit]);
  });

  it("gets the earlier source back, or chooses one", () => {
    const own = set(set(fresh, "pvforecast/provider", "PVForecastImport"), importJson, "{}");
    const switched = apply(own, withoutPanels(own, own));
    expect(apply(switched, withPanels(switched, own))).toEqual(own);
    expect(at(apply(none, withPanels(none, none)), "pvforecast/provider")).toBe(null);
  });
});

describe("the electricity contract", () => {
  const fee = (name: string, value: number, config: unknown) =>
    set(config, `elecfee/elecfeefixed/${name}/windows`, [{ ...allDay, value }]);

  it("sets the source and the fees, and brings the stored ones back", () => {
    const smard = apply(fresh, [
      [["elecprice", "provider"], "ElecPriceSMARD"],
      [["elecfee", "provider"], "ElecFeeFixed"],
    ]);
    const tibber = apply(smard, contractEdits(smard, smard, "tibber"));
    expect(contractOf(tibber)).toBe("tibber");
    expect(at(tibber, "elecfee/provider")).toBe(null);
    const chosen = apply(fresh, contractEdits(fresh, fresh, "dynamic", "other"));
    expect(at(chosen, "elecprice/provider")).toBe("ElecPriceEnergyCharts");
    expect(at(chosen, "elecfee/provider")).toBe("ElecFeeFixed");
    expect(apply(tibber, contractEdits(tibber, smard, "dynamic"))).toEqual(smard);
    expect(apply(tibber, sourceEdits(tibber, smard, "elecprice", "ElecPriceSMARD"))).toEqual(smard);
  });

  it("warns of fees on top of a price with fees, but keeps deductions from the feed-in", () => {
    const base = apply(fresh, [
      [["elecprice", "provider"], "ElecPriceResidualLoad"],
      [["elecfee", "provider"], "ElecFeeFixed"],
    ]);
    const deducted = fee("feedin_amt_kwh", 0.01, base);
    const fixed = apply(deducted, contractEdits(deducted, deducted, "fixed"));
    expect(at(fixed, "elecfee/provider")).toBe("ElecFeeFixed");
    expect(countsFeesTwice(fixed)).toBe(false);
    expect(countsFeesTwice(fee("consumption_percent_amt", 19, fixed))).toBe(true);
    expect(countsFeesTwice(fee("consumption_percent_amt", 19, base))).toBe(false);
  });

  it("sells at exchange prices or for a fixed payment", () => {
    const sold = apply(fresh, feedInEdits(fresh, fresh, "exchange"));
    expect(at(sold, "feedintariff/direct_marketing_enabled")).toBe(true);
    expect(feedInOf(sold)).toBe("exchange");
    expect(apply(sold, feedInEdits(sold, fresh, "none"))).toEqual(fresh);
    const fixed = apply(sold, feedInEdits(sold, fresh, "fixed"));
    expect(at(fixed, "feedintariff/direct_marketing_enabled")).toBe(false);
  });

  it("adds fees before the tax, as the server does", () => {
    const night = [
      { start_time: "22:00", end_time: "06:00", value: 0.1 },
      { start_time: "00:00", end_time: "00:00", value: 0.2 },
    ];
    const fees = fee("consumption_percent_amt", 19, fresh);
    const bill = billOf(set(fees, "elecfee/elecfeefixed/consumption_amt_kwh/windows", night), 0.1)!;
    expect(bill.fee).toEqual([0.1, 0.2]);
    expect(bill.total[0]).toBeCloseTo(0.238);
    expect(bill.total[1]).toBeCloseTo(0.357);
    expect(valuesOfDay([{ start_time: "00:00", end_time: "12:00", day_of_week: 1 }])).toBe(null);
    const whole = [{ start_time: "00:00", duration: "24 hours", value: 3 }];
    expect(new Set(valuesOfDay(whole))).toEqual(new Set([3]));
  });
});
