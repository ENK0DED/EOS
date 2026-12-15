import { describe, expect, it } from "vitest";
import { fixture } from "./fixtures";
import { counterPower, readStatus, sampleAt, sampleMean } from "./measured";
import { modeCode, modeCodes } from "./modes";
import { requests } from "./requests";
import { segments } from "./segments";
import { alignStart, dayKey, windows, zoneOffset } from "./time";
import { deviceEntries, epoch, frameRows, seriesPoints } from "./wire";

describe("wire readers", () => {
  it("parses the date-times the server writes", () => {
    expect(epoch("2026-09-16T08:20:30.123456Z")).toBe(Date.parse("2026-09-16T08:20:30.123Z"));
    expect(epoch("2026-09-16T10:15:00+02:00")).toBe(Date.parse("2026-09-16T08:15:00Z"));
    expect(epoch("2026-09-16 10:15:00+0200")).toBe(Date.parse("2026-09-16T08:15:00Z"));
    expect(epoch("2026-09-16T08:15:00")).toBe(Date.parse("2026-09-16T08:15:00Z"));
    expect(epoch("soon")).toBeNull();
    expect(epoch(42)).toBeNull();
  });

  it("drops missing values of a series and sorts it", () => {
    expect(seriesPoints(fixture("measurement-series.json"))).toEqual([
      { at: Date.parse("2026-09-16T01:00:00Z"), value: 1001 },
      { at: Date.parse("2026-09-16T03:00:00Z"), value: 1003.5 },
    ]);
    expect(seriesPoints({ data: {}, dtype: "object", tz: null })).toEqual([]);
    expect(seriesPoints(null)).toEqual([]);
  });

  it("reads the rows of a data frame by time", () => {
    const rows = frameRows({
      data: { "2026-09-16T11:00:00+02:00": { a: 2 }, "2026-09-16T10:00:00+02:00": { a: 1 } },
    });
    expect(rows.map((row) => row.cells["a"])).toEqual([1, 2]);
  });

  it("reads device collections as maps and as lists", () => {
    expect(deviceEntries({ bat1: { device_id: "bat1" }, x: 3 }).map(([id]) => id)).toEqual([
      "bat1",
    ]);
    expect(deviceEntries([{ device_id: "a" }, { nope: 1 }]).map(([id]) => id)).toEqual(["a"]);
    expect(deviceEntries(null)).toEqual([]);
  });
});

describe("time axis", () => {
  it("knows the offset of the home zone", () => {
    expect(zoneOffset(Date.parse("2026-07-01T00:00:00Z"), "Europe/Berlin")).toBe(2 * 3_600_000);
    expect(zoneOffset(Date.parse("2026-12-01T00:00:00Z"), "Europe/Berlin")).toBe(3_600_000);
    expect(zoneOffset(Date.parse("2026-12-01T00:00:00Z"), "Not/AZone")).toBe(0);
  });

  it("keeps the original instant when the slot length is invalid", () => {
    const now = Date.parse("2026-03-29T01:00:00.500Z");
    for (const step of [0, -1]) expect(alignStart(now, step, "Europe/Berlin")).toBe(now);
  });

  it("aligns slots to the local wall clock", () => {
    const quarter = 15 * 60_000;
    expect(alignStart(Date.parse("2026-09-16T08:20:30Z"), quarter, "Europe/Berlin")).toBe(
      Date.parse("2026-09-16T08:15:00Z"),
    );
    expect(alignStart(Date.parse("2026-09-16T10:20:00Z"), 3_600_000, "Asia/Kolkata")).toBe(
      Date.parse("2026-09-16T09:30:00Z"),
    );
    // In the repeated hour after the clock falls back.
    expect(alignStart(Date.parse("2026-10-25T01:30:00Z"), 3_600_000, "Europe/Berlin")).toBe(
      Date.parse("2026-10-25T01:00:00Z"),
    );
  });

  it("names the local day and counts its slots", () => {
    expect(dayKey(Date.parse("2026-09-16T22:30:00Z"), "Europe/Berlin")).toBe("2026-09-17");
    const day = windows(
      Date.parse("2026-10-24T22:00:00Z"),
      Date.parse("2026-10-25T23:00:00Z"),
      3_600_000,
      "Europe/Berlin",
    );
    expect(day).toHaveLength(25);
  });
});

describe("mode codes", () => {
  it("say what a device does", () => {
    expect(modeCode("battery", "FORCED_CHARGE")).toBe("battery.grid_charge");
    expect(modeCode("battery", "non_export")).toBe("battery.solar_charge");
    expect(modeCode("vehicle", "GRID_SUPPORT_IMPORT")).toBe("vehicle.charge");
    expect(modeCode("appliance", "RUN")).toBe("appliance.run");
    expect(modeCode("battery", "SOMETHING_NEW")).toBe("battery.other");
    expect(modeCodes).toContain("heat.blocked");
    expect(new Set(modeCodes).size).toBe(modeCodes.length);
  });
});

describe("meters and statuses", () => {
  const points = (pairs: [string, number][]) =>
    pairs.map(([iso, value]) => ({ at: Date.parse(iso), value }));

  it("spreads counter steps over the window", () => {
    const readings = points([
      ["2026-09-16T00:00:00Z", 10],
      ["2026-09-16T02:00:00Z", 12],
    ]);
    const start = Date.parse("2026-09-16T00:30:00Z");
    expect(counterPower(readings, start, start + 3_600_000, 3 * 3_600_000)).toBeCloseTo(1, 12);
    expect(counterPower(readings, start, start + 3_600_000, 3_600_000)).toBeNull();
  });

  it("averages and holds samples", () => {
    const samples = points([
      ["2026-09-16T00:10:00Z", 100],
      ["2026-09-16T00:40:00Z", 300],
    ]);
    const start = Date.parse("2026-09-16T00:00:00Z");
    expect(sampleMean(samples, start, start + 3_600_000)).toBe(200);
    expect(sampleAt(samples, start + 3_600_000, start + 7_200_000, 3_600_000)).toBe(300);
    expect(sampleAt(samples, start + 9_000_000, start + 9_900_000, 3_600_000)).toBeNull();
  });

  it("sums the electric phases of a power measurement", () => {
    expect(readStatus(fixture("status-power.json"))).toEqual({
      power: -0.3,
      mode: null,
      factor: null,
      at: Date.parse("2026-09-16T08:00:00Z"),
    });
    const phases = readStatus({
      type: "PowerMeasurement",
      measurement_timestamp: "2026-09-16T10:00:00+02:00",
      values: [
        { commodity_quantity: "ELECTRIC.POWER.L1", value: 1000 },
        { commodity_quantity: "ELECTRIC.POWER.L2", value: 1000 },
        { commodity_quantity: "HEAT.THERMAL_POWER", value: 5000 },
      ],
    });
    expect(phases.power).toBe(2);
    expect(
      readStatus({
        type: "FRBCActuatorStatus",
        active_operation_mode_id: "IDLE",
        operation_mode_factor: 1,
      }),
    ).toMatchObject({ mode: "IDLE", factor: 1 });
    expect(readStatus(fixture("configured/status-missing.json")).power).toBeNull();
  });
});

describe("requests", () => {
  it("asks for the statuses and available series of the configured devices", () => {
    const config = fixture("configured/config.json") as Record<string, unknown>;
    const keys = (config["devices"] as { measurement_keys: string[] }).measurement_keys;
    expect(
      requests(config, keys, [
        "pvforecast_ac_power",
        "loadakkudoktor_mean_power_w",
        "elecprice_marketprice_wh",
        "date_time",
      ]),
    ).toEqual({
      chargeKeys: new Set(["bat1-soc-factor", "bat2-soc-factor", "ev1-soc-factor"]),
      statuses: ["bat1", "bat2", "ev1", "dishwasher"],
      measurements: [
        "bat1-soc-factor",
        "bat1-charge-power-w",
        "bat1-discharge-power-w",
        "bat2-soc-factor",
        "bat2-charge-power-w",
        "bat2-discharge-power-w",
        "ev1-soc-factor",
        "ev1-charge-power-w",
        "ev1-discharge-power-w",
      ],
      predictions: [
        "pvforecast_ac_power",
        "loadakkudoktor_mean_power_w",
        "elecprice_marketprice_wh",
      ],
    });
    expect(requests(null, [], [])).toEqual({
      statuses: [],
      chargeKeys: new Set(),
      measurements: [],
      predictions: [],
    });
  });

  it("asks for configured meter readings", () => {
    const config = {
      measurement: { load_emr_keys: ["load0_emr"], grid_import_emr_keys: ["grid_import_emr"] },
      pvforecast: { planes: [{ measurement_key: "pv1_power_w" }] },
    };
    expect(requests(config, ["load0_emr", "pv1_power_w"], []).measurements).toEqual([
      "load0_emr",
      "pv1_power_w",
    ]);
  });
});

describe("segments", () => {
  const entry = (start: number, mode: string, factor: number, energy: number | null) => ({
    start,
    end: start + 1,
    mode,
    code: mode,
    factor,
    soc: start * 10,
    power: energy,
    heat: null,
    energy,
    room: null,
    temperature: null,
  });

  it("merges runs of one mode", () => {
    const merged = segments([
      entry(0, "A", 1, 1),
      entry(1, "A", 0.5, 2),
      entry(2, "B", 1, null),
      entry(3, "B", 1, 1),
    ]);
    expect(
      merged.map((s) => [s.start, s.end, s.mode, s.energy, s.peak, s.socStart, s.socEnd]),
    ).toEqual([
      [0, 2, "A", 3, 2, 0, 10],
      [2, 4, "B", null, 1, 20, 30],
    ]);
    expect(segments([entry(0, "A", 1, 1), entry(1, "A", 0.5, 2)], true)).toHaveLength(2);
  });
});
