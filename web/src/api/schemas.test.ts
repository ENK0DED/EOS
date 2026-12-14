import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import recorded from "./fixtures/recorded.json";
import {
  Absence,
  Absences,
  AbsencesEnded,
  AdminReport,
  Config,
  ConfigBackups,
  Health,
  Instruction,
  Keys,
  Logs,
  Models,
  Ohmrakel42Solution,
  Plan,
  RestartReport,
  Series,
  Solution,
  Status,
  Thermal,
} from "./schemas";

type Name = keyof typeof recorded.answers;

/** Parse the recorded body of an answer. */
function body(name: Name): unknown {
  const text = recorded.answers[name].body;
  return text === null || text === "" ? null : JSON.parse(text);
}

function decode<S extends Schema.Codec<unknown, unknown, never, never>>(
  schema: S,
  value: unknown,
): S["Type"] {
  return Schema.decodeUnknownSync(schema)(value);
}

function fails(schema: Schema.Codec<unknown, unknown, never, never>, value: unknown): boolean {
  try {
    Schema.decodeUnknownSync(schema)(value);
    return false;
  } catch {
    return true;
  }
}

describe("native weather forecasts", () => {
  it("accepts only ordered, distinct online providers and whole hours from 0 to 24", () => {
    const providers = ["BrightSky", "OpenMeteo", "ClearOutside"];
    for (const [order, hours] of [
      [providers, 24],
      [[], 0],
    ]) {
      const prediction = { weather_fallback_providers: order, weather_max_age_hours: hours };
      expect(decode(Config, { prediction })).toEqual({ prediction });
    }
    for (const order of [
      ["WeatherImport"],
      ["Unknown"],
      ["BrightSky", "BrightSky"],
      null,
      "OpenMeteo",
    ]) {
      expect(fails(Config, { prediction: { weather_fallback_providers: order } })).toBe(true);
    }
    for (const hours of [-1, 25, 1.5, "1", null]) {
      expect(fails(Config, { prediction: { weather_max_age_hours: hours } })).toBe(true);
    }
  });

  it("preserves nullable weather details and checks timestamps and states", () => {
    const weather = {
      state: "disabled",
      provider: null,
      active_provider: null,
      last_success_at: null,
      coverage_end: null,
      remaining_hours: null,
      reason: null,
    };
    const snapshot = { models: [], weather };
    expect(decode(Models, snapshot)).toEqual(snapshot);
    expect(fails(Models, { models: [], weather: { ...weather, state: "other" } })).toBe(true);
    expect(fails(Models, { models: [], weather: { ...weather, last_success_at: "invalid" } })).toBe(
      true,
    );
  });
});

describe("native price forecasts", () => {
  it("validates optional price settings without inserting missing keys", () => {
    expect(decode(Config, { prediction: {} })).toEqual({ prediction: {} });
    for (const days of [1, 35, 365]) {
      const prediction = { price_lookback_days: days, keep_price_history: false };
      expect(decode(Config, { prediction }).prediction).toEqual(prediction);
    }
    for (const days of [0, 366, 1.5, "35", null]) {
      expect(fails(Config, { prediction: { price_lookback_days: days } })).toBe(true);
    }
    expect(fails(Config, { prediction: { keep_price_history: "false" } })).toBe(true);
  });

  it("allows an inactive provider and rejects negative absolute errors", () => {
    const forecast = { provider: null, lookback_days: 35, keep_history: false, benchmark: [] };
    const snapshot = { models: [], price_forecast: forecast };
    expect(decode(Models, snapshot)).toEqual(snapshot);
    const benchmark = [{ days: 56, mae_eur_mwh: -1 }];
    expect(fails(Models, { models: [], price_forecast: { ...forecast, benchmark } })).toBe(true);
  });
});

describe("recorded answers of the reference server", () => {
  it("decodes the health answer", () => {
    const health = decode(Health, body("health"));
    expect(health.status).toBe("alive");
    expect(health.version).toBe("0.4.0rc7.dev2612111285354784");
    expect(health["energy-management"]?.last_run_datetime).toBe("2026-09-16T08:20:30.123456Z");
    expect(health.pid).toBe(4242);
  });

  it("decodes the plan with its instructions unchanged", () => {
    const raw = body("plan") as { instructions: unknown[] };
    const plan = decode(Plan, raw);
    expect(plan.id).toBe("plan-ohmrakel42@2026-09-16T08:20:30.123456Z");
    expect(plan.valid_until).toBe("2026-09-17T10:00:00+02:00");
    expect(plan.instructions).toHaveLength(raw.instructions.length);
    const first = plan.instructions[0];
    expect(first?.type).toBe("FRBCInstruction");
    expect(first?.resource_id).toBe("bat1");
    expect(first?.execution_time).toBe("2026-09-16T10:00:00+02:00");
    if (first?.type === "FRBCInstruction") {
      expect(first.operation_mode_id).toBe("SELF_CONSUMPTION");
      expect(first.operation_mode_factor).toBe(1);
      expect(first.peak_shaving_threshold_w).toBeNull();
    }
    // Decoding keeps the wire shape: encoding the decoded plan gives back the recorded JSON.
    expect(plan).toEqual(raw);
  });

  it("decodes the optimization solution with both tables", () => {
    const raw = body("solution");
    const solution = decode(Solution, raw);
    expect(solution.total_costs_amt).toBeCloseTo(1.0134447098306065, 12);
    expect(solution.total_revenues_amt).toBeCloseTo(0.718789064102214, 12);
    expect(solution.total_losses_energy_wh).toBeCloseTo(1401.3222221932554, 9);
    const rows = Object.entries(solution.solution.data);
    expect(rows.length).toBeGreaterThan(0);
    const [stamp, row] = rows[0]!;
    expect(stamp).toBe("2026-09-16T10:00:00+02:00");
    // The reference server splits the grid into two columns and reports the battery modes
    // one-hot (`<id>_<mode>_op_mode`, `<id>_<mode>_op_factor`).
    expect(row.grid_feedin_energy_wh).toBe(0);
    expect(row.grid_consumption_energy_wh).toBe(0);
    expect(row.bat1_soc_factor).toBe(0.55);
    expect(row.bat1_self_consumption_op_mode).toBe(1);
    expect(row.date_time).toBe(stamp);
    expect(solution.solution.dtypes?.date_time).toBe("datetime64[us, Europe/Berlin]");
    expect(solution.prediction.data[stamp]?.elec_price_amt_kwh).toBe(0.228);
    expect(solution).toEqual(raw);
  });

  it("keeps undeclared keys of the OHMRAKEL42 detail", () => {
    const raw = body("ohmrakel42") as Record<string, unknown>;
    const detail = decode(Ohmrakel42Solution, raw);
    expect(detail.interval_seconds).toBe(3600);
    expect(detail.battery_ids).toEqual(["bat1"]);
    expect(detail.storage_limits?.bat1?.capacity_wh).toBe(8000);
    expect(detail.warnings).toEqual(raw.warnings);
    expect(detail.terminal_value).toEqual(raw.terminal_value);
    expect(detail).toEqual(raw);
  });

  it("decodes the thermal plan list", () => {
    expect(decode(Thermal, body("thermalEmpty"))).toEqual([]);
    const plan = {
      zone_id: "living",
      plan_id: "p1",
      source: "OHMRAKEL42",
      revision: 1,
      basis_control_revision: 0,
      issued_at: "2026-09-16T08:20:30Z",
      valid_until: "2026-09-16T08:50:30Z",
      intervals: [
        {
          min_temperature_c: 19,
          target_temperature_c: 21,
          max_temperature_c: 23,
          start_datetime: "2026-09-16T10:00:00+02:00",
          end_datetime: "2026-09-16T11:00:00+02:00",
          heating_allowed: true,
          defrost_probability: null,
        },
      ],
      defrost_flags: [],
    };
    expect(decode(Thermal, [plan])).toEqual([plan]);
    expect(
      fails(Thermal, [{ ...plan, intervals: [{ ...plan.intervals[0], end_datetime: 3 }] }]),
    ).toBe(true);
  });

  it("decodes the default configuration and keeps every key", () => {
    const raw = body("configDefault") as Record<string, Record<string, unknown>>;
    const config = decode(Config, raw);
    expect(config.general?.timezone).toBe("Europe/Berlin");
    expect(config.devices?.batteries).toBeNull();
    expect(config.general?.data_folder_path).toBe(raw.general!.data_folder_path);
    expect(config.pvforecast?.akkudoktor).toEqual(raw.pvforecast!.akkudoktor);
    // Masked secrets stay masked as sent.
    expect((config.pvforecast?.vrm as { token?: string } | undefined)?.token).toBe("***");
    expect(config).toEqual(raw);
  });

  it("decodes a configuration with devices keyed by id", () => {
    const raw = body("configConfigured");
    const config = decode(Config, raw);
    const batteries = config.devices?.batteries;
    expect(batteries).toBeDefined();
    expect(Array.isArray(batteries)).toBe(false);
    const vehicles = config.devices?.electric_vehicles as Record<string, { device_id?: string }>;
    expect(Object.keys(vehicles)).toEqual(["ev1"]);
    const appliances = config.devices?.home_appliances as Record<
      string,
      { consumption_wh?: number | null }
    >;
    expect(appliances.dishwasher?.consumption_wh).toBe(1500);
    expect(config).toEqual(raw);
  });

  it("decodes PV planes", () => {
    const raw = body("configPlanes");
    const config = decode(Config, raw);
    expect(config.pvforecast?.planes?.[0]?.peakpower).toBe(5);
    expect(config.pvforecast?.planes?.[0]?.pvtechchoice).toBe("crystSi");
    expect(config).toEqual(raw);
  });

  it("accepts devices given as a list", () => {
    const config = decode(Config, {
      devices: { batteries: [{ device_id: "bat1", min_soc_percentage: 10, vendor: "x" }] },
    });
    expect(config.devices?.batteries).toEqual([
      { device_id: "bat1", min_soc_percentage: 10, vendor: "x" },
    ]);
  });

  it("refuses a configuration whose declared values have the wrong type", () => {
    expect(fails(Config, { general: { timezone: 7 } })).toBe(true);
    expect(fails(Config, { devices: { batteries: "bat1" } })).toBe(true);
    expect(fails(Config, [])).toBe(true);
  });

  it("decodes backups, keys, providers, series and values", () => {
    expect(decode(ConfigBackups, body("backups"))).toEqual({});
    expect(
      decode(ConfigBackups, {
        "20260916082030": { date_time: "2026-09-16T08:20:30.123456Z", version: "unknown" },
      }),
    ).toEqual({
      "20260916082030": { date_time: "2026-09-16T08:20:30.123456Z", version: "unknown" },
    });
    expect(decode(Keys, body("measurementKeys"))).toEqual(["date_time"]);
    expect(decode(Keys, body("providers"))).toContain("PVForecastAkkudoktor");
    const series = decode(Series, body("predictionSeries"));
    expect(series.data["2026-09-16T09:00:00Z"]).toBe(10);
    expect(decode(Series, body("measurementValue"))).toEqual({
      data: { "2026-09-16T01:00:00Z": 1e-7 },
      dtype: "float64",
      tz: "UTC",
    });
    expect(decode(Series, { data: { a: null, b: "2026-09-16T08:00:00Z" }, tz: null })).toEqual({
      data: { a: null, b: "2026-09-16T08:00:00Z" },
      tz: null,
    });
    expect(fails(Series, { data: { a: { nested: 1 } } })).toBe(true);
  });

  it("decodes the resource status union", () => {
    const status = decode(Status, body("statusPower"));
    expect(status.type).toBe("PowerMeasurement");
    if (status.type === "PowerMeasurement") {
      expect(status.values[0]?.commodity_quantity).toBe("ELECTRIC.POWER.L1");
      expect(status.values[0]?.value).toBe(1200);
    }
    expect(decode(Status, { type: "FRBCStorageStatus", present_fill_level: 0.4 })).toEqual({
      type: "FRBCStorageStatus",
      present_fill_level: 0.4,
    });
    expect(fails(Status, { type: "FRBCStorageStatus" })).toBe(true);
    expect(fails(Status, { type: "Unknown", value: 1 })).toBe(true);
  });

  it("decodes logs, administration and absences", () => {
    const logs = decode(Logs, body("logs"));
    expect(logs).toHaveLength(3);
    expect(logs[1]?.level).toEqual({ name: "WARNING" });
    expect(decode(AdminReport, body("cache"))).toEqual({});
    const database = decode(AdminReport, body("database"));
    expect(database).toEqual(body("database"));
    expect(decode(RestartReport, body("restart"))).toEqual({
      message: "Restarting EOS...",
      pid: 4243,
    });
    expect(decode(Absences, body("absences")).timezone).toBe("Europe/Berlin");
    expect(decode(Absence, body("absenceAdded")).id).toBe("8915dcd5efb9");
    expect(decode(Absence, body("absenceDeleted")).label).toBe("trip");
    expect(decode(AbsencesEnded, body("back"))).toEqual({ ended: [] });
  });
});

describe("instructions", () => {
  const base = {
    id: "x@1",
    execution_time: "2026-09-16T10:00:00+02:00",
    resource_id: "x",
  };

  it("decodes every documented instruction type", () => {
    const instructions = [
      { ...base, type: "OMBCInstruction", operation_mode_id: "RUN", operation_mode_factor: 1 },
      {
        ...base,
        type: "DDBCInstruction",
        actuator_id: "x",
        operation_mode_id: "ON",
        operation_mode_factor: 0.5,
      },
      {
        ...base,
        type: "PPBCScheduleInstruction",
        power_profile_id: "p",
        sequence_container_id: "c",
        power_sequence_id: "s",
      },
      {
        ...base,
        type: "PEBCInstruction",
        power_constraints_id: "pc",
        power_envelopes: [{ id: "e", commodity_quantity: "ELECTRIC.POWER.L1" }],
      },
    ];
    for (const instruction of instructions) {
      expect(decode(Instruction, instruction)).toEqual(instruction);
    }
  });

  it("keeps an instruction of an unknown type", () => {
    const future = { ...base, type: "FutureInstruction", detail: { a: 1 } };
    expect(decode(Instruction, future)).toEqual(future);
  });

  it("refuses a malformed instruction of a known type", () => {
    expect(fails(Instruction, { ...base, type: "FRBCInstruction", actuator_id: "x" })).toBe(true);
    expect(
      fails(Instruction, {
        ...base,
        execution_time: "tomorrow",
        type: "OMBCInstruction",
        operation_mode_id: "RUN",
        operation_mode_factor: 1,
      }),
    ).toBe(true);
  });
});
