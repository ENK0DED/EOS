import { describe, expect, it } from "vitest";
import { deriveHome, type DeriveInput } from "./derive";
import { fixture, RECORDED } from "./fixtures";
import { segments } from "./segments";
import type { Device, Home } from "./types";

const empty = { statuses: {}, measurements: {}, predictions: {} };

function configured(overrides: Partial<DeriveInput> = {}): Home {
  return deriveHome({
    config: fixture("configured/config.json"),
    plan: fixture("configured/plan.json"),
    solution: fixture("configured/solution.json"),
    thermal: fixture("configured/thermal.json"),
    report: fixture("configured/report.json"),
    now: RECORDED,
    ...empty,
    ...overrides,
  });
}

function run(overrides: Partial<DeriveInput> = {}): Home {
  return deriveHome({
    config: fixture("run/config.json"),
    plan: fixture("run/plan.json"),
    solution: fixture("run/solution.json"),
    thermal: [],
    report: fixture("run/report.json"),
    now: RECORDED,
    ...empty,
    ...overrides,
  });
}

const device = (home: Home, id: string): Device => {
  const found = home.devices.find((item) => item.id === id);
  if (!found) throw new Error(`no device ${id}`);
  return found;
};

const at = (iso: string) => Date.parse(iso);

describe("deriveHome on the configured run (two batteries, vehicle, dishwasher, 15 min)", () => {
  const home = configured();

  it("lays the axis on the 96 slots of the solution", () => {
    expect(home.interval).toBe(15 * 60_000);
    expect(home.slots).toHaveLength(96);
    expect(home.slots[0]!.start).toBe(at("2026-09-16T10:15:00+02:00"));
    expect(home.slots.at(-1)!.end).toBe(at("2026-09-17T10:15:00+02:00"));
    expect(home.planned).toEqual({ start: home.slots[0]!.start, end: home.slots.at(-1)!.end });
    for (let i = 1; i < home.slots.length; i++) {
      expect(home.slots[i]!.start).toBe(home.slots[i - 1]!.end);
    }
    expect(home.timezone).toBe("Europe/Berlin");
  });

  it("divides the first slot by the part after the run", () => {
    const first = home.slots[0]!;
    // 169.1775 Wh forecast over 15 min; 107.12 Wh imported over the 63 % after the run.
    expect(first.load).toBeCloseTo(0.67671, 9);
    expect(first.grid).toBeCloseTo(0.67671, 6);
    expect(first.battery).toBe(0);
    expect(first.solar).toBe(0);
    expect(first.price).toBeCloseTo(0.3384, 12);
    expect(first.tariff).toBeCloseTo(0.07, 12);
    expect(first.cost).toBeCloseTo(0.03625026867248256, 12);
    expect(first.sources).toMatchObject({ solar: "forecast", load: "planned", grid: "planned" });
  });

  it("derives grid charging, discharging and the vehicle from the balance", () => {
    const charge = home.slots.find((slot) => slot.start === at("2026-09-17T00:15:00+02:00"))!;
    expect(charge.battery).toBeCloseTo(5.169926590833614, 9);
    expect(charge.grid).toBeCloseTo(8.064776590833613, 9);
    expect(charge.vehicle).toBeCloseTo(7, 9);
    expect(charge.load).toBeCloseTo(1.91367, 9);
    expect(charge.soc).toBeCloseTo(4.159708416306067, 9);
    const discharge = home.slots.find((slot) => slot.start === at("2026-09-17T02:15:00+02:00"))!;
    expect(discharge.battery).toBeCloseTo(-3.5828892742314973, 9);
    for (const slot of [charge, discharge]) {
      const supply = slot.solar! + slot.grid!;
      expect(supply).toBeCloseTo(slot.load! + slot.battery! + slot.vehicle!, 9);
    }
  });

  it("lists the configured devices in a fixed order with limits and links", () => {
    expect(home.devices.map((d) => [d.id, d.kind])).toEqual([
      ["bat1", "battery"],
      ["bat2", "battery"],
      ["ev1", "vehicle"],
      ["inv1", "inverter"],
      ["inv2", "inverter"],
      ["dishwasher", "appliance"],
    ]);
    expect(device(home, "bat1").limits).toEqual({
      capacity: 8,
      minSoc: 10,
      maxSoc: 100,
      charge: 5,
      discharge: 4,
    });
    expect(device(home, "inv2").links).toEqual(["bat2"]);
    expect(device(home, "inv1").entries).toEqual([]);
    expect(home.solarConfigured).toBe(true);
  });

  it("calls a device by the name of the settings page", () => {
    const plan = { device_alias: { bat1: "Basement" } };
    const config = { ...(fixture("configured/config.json") as object), eosdash: { plan } };
    const named = configured({ config } as Partial<DeriveInput>);
    expect(device(named, "bat1").name).toBe("Basement");
    expect(device(named, "bat2").name).toBe("bat2");
    const same = configured({ config, nameOf: () => "Basement" } as Partial<DeriveInput>);
    expect(device(same, "bat1").name).toBe("Basement (bat1)");
    expect(device(same, "bat2").name).toBe("Basement (bat2)");
    const spaced = configured({
      config,
      nameOf: ({ id }: { id: string }) => (id === "bat2" ? "Basement  1" : "Basement 1"),
    } as Partial<DeriveInput>);
    expect(device(spaced, "bat2").name).toBe("Basement 1 (bat2)");
  });

  it("gives every device its modes per slot with stable codes", () => {
    const bat1 = device(home, "bat1");
    expect(bat1.origin).toBe("solution");
    expect(bat1.entries).toHaveLength(96);
    const grid = bat1.entries.find((e) => e.start === at("2026-09-17T00:15:00+02:00"))!;
    expect(grid).toMatchObject({ mode: "FORCED_CHARGE", code: "battery.grid_charge", factor: 1 });
    expect(grid.power).toBeCloseTo(4.7833421945826355, 9);
    const ev = device(home, "ev1").entries.find(
      (e) => e.start === at("2026-09-16T21:15:00+02:00"),
    )!;
    expect(ev).toMatchObject({ mode: "GRID_SUPPORT_IMPORT", code: "vehicle.charge", soc: 10 });
    expect(ev.power).toBeCloseTo(7, 9);
    const dish = device(home, "dishwasher").entries;
    const runs = segments(dish).filter((s) => s.code === "appliance.run");
    expect(runs).toHaveLength(1);
    expect(runs[0]!.start).toBe(at("2026-09-16T23:15:00+02:00"));
    expect(runs[0]!.energy).toBeCloseTo(1.5, 9);
  });

  it("agrees with the instructions of the plan", () => {
    const plan = fixture("configured/plan.json") as {
      instructions: {
        resource_id: string;
        execution_time: string;
        operation_mode_id: string;
        operation_mode_factor: number;
      }[];
    };
    for (const id of ["bat1", "bat2", "ev1"]) {
      const expected = plan.instructions
        .filter((i) => i.resource_id === id)
        .map((i) => [Date.parse(i.execution_time), i.operation_mode_id, i.operation_mode_factor]);
      const derived = segments(device(home, id).entries, true).map((s) => [
        s.start,
        s.mode,
        s.factor,
      ]);
      expect(derived).toEqual(expected);
    }
  });

  it("puts planning warnings next to the device they name", () => {
    expect(device(home, "bat1").warnings).toEqual(["battery_soc_missing"]);
    expect(device(home, "bat1").notices[0]!.message).toContain("bat1");
    expect(device(home, "ev1").warnings).toEqual([]);
    expect(home.warnings).toEqual([]);
  });

  it("totals the money and the losses", () => {
    expect(home.totals.cost).toBeCloseTo(9.008448758921581, 12);
    expect(home.totals.revenue).toBe(0);
    expect(home.totals.lossKwh).toBeCloseTo(2.184509518464537, 12);
  });

  it("holds the plan for now when nothing is measured", () => {
    expect(home.current?.start).toBe(home.slots[0]!.start);
    expect(home.current?.sources.battery).toBe("planned");
  });
});

describe("deriveHome on the hourly run with one battery", () => {
  it("reads the first slot and the state of charge at slot start", () => {
    const home = run();
    expect(home.interval).toBe(3_600_000);
    expect(home.slots).toHaveLength(24);
    const [first] = home.slots;
    expect(first!.battery).toBeCloseTo(-0.12279, 6);
    expect(first!.soc).toBeCloseTo(55, 9);
    expect(first!.load).toBeCloseTo(1.05307, 9);
    const export_ = home.slots[4]!;
    expect(export_.grid).toBeCloseTo(-0.4853803955296671, 9);
    expect(export_.battery).toBeCloseTo(4.369769604470332, 9);
    expect(export_.revenue).toBeGreaterThan(0);
    expect(home.totals.revenue).toBeCloseTo(0.718789064102214, 12);
  });

  it.each([
    [0, 0.72, 72, "measured"],
    [30, 0, 0, "measured"],
    [31, 0.83, 55, "planned"],
    [1, 1.42, 55, "planned"],
    [1, -0.01, 55, "planned"],
    [-1, 0.9, 55, "planned"],
  ] as const)(
    "checks live charge at age %s seconds with factor %s",
    (age, factor, expected, source) => {
      const config = fixture("run/config.json") as { optimization: Record<string, number> };
      config.optimization.measurement_max_age_seconds = 30;
      const series = { data: { [new Date(RECORDED - age * 1000).toISOString()]: factor } };
      const current = run({ config, measurements: { "bat1-soc-factor": series } }).current!;
      expect(current.soc).toBeCloseTo(expected);
      expect(current.sources.soc).toBe(source);
    },
  );

  it("does not promote an old or impossible charge to a live value without a plan", () => {
    const measurements = { "bat1-soc-factor": { data: { "2026-09-16T08:14:30Z": 0.83 } } };
    const home = run({ plan: null, solution: null, report: null, measurements });
    expect(home.current?.soc ?? null).toBeNull();
    expect(home.current?.sources.soc).toBeUndefined();
  });

  it("shows a fresh power measurement of the battery as now", () => {
    const status = fixture("status-power.json");
    const home = run({ statuses: { bat1: status }, now: Date.parse("2026-09-16T08:02:00Z") });
    expect(device(home, "bat1").reading).toMatchObject({
      power: -0.3,
      powerFresh: true,
      modeFresh: false,
    });
    // The solution starts at 08:00Z; now is in its first slot.
    expect(home.current?.battery).toBeCloseTo(-0.3, 12);
    expect(home.current?.sources.battery).toBe("measured");
    expect(home.current?.sources.grid).toBe("planned");
  });

  it("uses a measured resource even without a plan or predictions", () => {
    const home = run({
      plan: null,
      solution: null,
      report: null,
      statuses: { bat1: fixture("status-power.json") },
      now: Date.parse("2026-09-16T08:02:00Z"),
    });
    expect(home.current?.battery).toBeCloseTo(-0.3);
    expect(home.current?.sources.battery).toBe("measured");
    expect(home.current?.grid).toBeNull();
  });
  it("ignores a stale power measurement", () => {
    const status = fixture("status-power.json");
    const home = run({ statuses: { bat1: status } });
    expect(device(home, "bat1").reading?.powerFresh).toBe(false);
    expect(home.current?.sources.battery).toBe("planned");
  });
});

describe("deriveHome with measurements and forecasts", () => {
  const meter = (from: string, count: number, stepMinutes: number, kwhPerStep: number) => {
    const data: Record<string, number> = {};
    for (let i = 0; i < count; i++) {
      data[new Date(Date.parse(from) + i * stepMinutes * 60_000).toISOString()] =
        100 + i * kwhPerStep;
    }
    return { data, dtype: "float64", tz: "UTC" };
  };
  const config = {
    general: { timezone: "Europe/Berlin" },
    optimization: { interval_sec: 3600 },
    measurement: {
      load_emr_keys: ["load0_emr"],
      grid_import_emr_keys: ["grid_import_emr"],
      grid_export_emr_keys: ["grid_export_emr"],
    },
    devices: { batteries: { bat1: { device_id: "bat1", effective_nominal_capacity_wh: 10000 } } },
  };

  it("keeps the previous schedule without counting a removed battery in current totals", () => {
    const config = fixture("configured/config.json") as {
      devices: { batteries: Record<string, unknown> };
    };
    delete config.devices.batteries.bat2;
    const home = configured({
      config,
      measurements: {
        "bat1-charge-power-w": { data: { "2026-09-16T08:20:25Z": 1200 } },
        "bat1-soc-factor": { data: { "2026-09-16T08:20:25Z": 0.67 } },
      },
    });
    expect(device(home, "bat2").configured).toBe(false);
    expect(device(home, "bat2").entries).toHaveLength(96);
    expect(home.current).toMatchObject({
      battery: 1.2,
      soc: 67,
      sources: { battery: "measured", soc: "measured" },
    });
  });

  it("keeps partial device readings visible and counts each device just once", () => {
    const stamp = "2026-09-16T08:20:25Z";
    const measurements = { "bat1-charge-power-w": { data: { [stamp]: 1200 } } };
    expect(configured({ measurements }).current).toMatchObject({
      battery: 1.2,
      sources: { battery: "partialMeasurement" },
    });
    const status = { ...(fixture("status-power.json") as object), measurement_timestamp: stamp };
    expect(configured({ statuses: { bat1: status } }).current).toMatchObject({
      battery: -0.3,
      sources: { battery: "partialMeasurement" },
    });
    const current = configured({ measurements, statuses: { bat2: status } }).current!;
    expect(current.battery).toBeCloseTo(0.9);
    expect(current.sources.battery).toBe("measured");
    expect(
      configured({ measurements, statuses: { bat1: status, bat2: status } }).current?.battery,
    ).toBeCloseTo(-0.6);
  });

  it("labels incomplete counters and planes in history even for zero power", () => {
    const start = "2026-09-16T04:00:00Z";
    const slot = run({
      config: {
        ...config,
        measurement: { ...config.measurement, load_emr_keys: ["load0_emr", "load1_emr"] },
        pvforecast: { planes: [{ measurement_key: "east" }, { measurement_key: "west" }] },
      },
      measurements: {
        load0_emr: meter(start, 5, 15, 0),
        grid_import_emr: meter(start, 5, 15, 0.25),
        east: { data: { [start]: 700 } },
      },
    }).slots.find((slot) => slot.start === at(start))!;
    expect(slot).toMatchObject({
      load: 0,
      grid: 1,
      solar: 0.7,
      sources: {
        load: "partialMeasurement",
        grid: "partialMeasurement",
        solar: "partialMeasurement",
      },
    });
  });

  it("counts a shared solar meter once", () => {
    const home = run({
      config: {
        ...config,
        pvforecast: { planes: [{ measurement_key: "east" }, { measurement_key: "east" }] },
      },
      measurements: { east: { data: { "2026-09-16T08:20:00Z": 700 } } },
    });
    expect(home.current).toMatchObject({ solar: 0.7, sources: { solar: "measured" } });
  });

  it("counts a solar plane without a measurement key as missing", () => {
    const home = run({
      config: {
        ...config,
        pvforecast: { planes: [{ measurement_key: "east" }, { measurement_key: null }] },
      },
      measurements: { east: { data: { "2026-09-16T08:20:00Z": 700 } } },
    });
    expect(home.current).toMatchObject({ solar: 0.7, sources: { solar: "partialMeasurement" } });
  });

  it("marks export-only data as partial when a configured import meter is missing", () => {
    const start = "2026-09-16T04:00:00Z";
    const history = (imports: string[]) =>
      run({
        config: {
          ...config,
          measurement: { ...config.measurement, grid_import_emr_keys: imports },
        },
        measurements: {
          grid_export_emr: meter(start, 5, 15, 0.25),
          load0_emr: meter(start, 5, 15, 0),
        },
      }).slots.find((slot) => slot.start === at(start))!;
    const exporting = history([]);
    expect(exporting.grid).toBeCloseTo(-1);
    expect(exporting.sources.grid).toBe("measured");
    const partial = history(["grid_import_emr"]);
    expect(partial.grid).toBeCloseTo(-1);
    expect(partial.sources.grid).toBe("partialMeasurement");
    expect(partial.load).toBe(0);
  });

  it("distinguishes idle equipment from missing readings and converts watts to signed kW", () => {
    const start = "2026-09-16T04:00:00Z";
    const reading = (watts: number) => ({ data: { [start]: watts } });
    const measured = run({
      config: {
        ...config,
        pvforecast: { planes: [{ measurement_key: "east" }] },
        devices: {
          ...config.devices,
          heat_sources: { pump: { device_id: "pump", electric_power_measurement_key: "hp" } },
        },
      },
      measurements: { "bat1-discharge-power-w": reading(450), hp: reading(0), east: reading(700) },
    }).slots.find((slot) => slot.start === at(start))!;
    expect(measured).toMatchObject({
      battery: -0.45,
      heat: 0,
      solar: 0.7,
      vehicle: null,
      sources: { battery: "measured", heat: "measured", solar: "measured" },
    });
    expect(measured.sources.vehicle).toBeUndefined();
  });

  it("builds measured history before the plan and replaces the past of the plan", () => {
    const now = Date.parse("2026-09-16T10:30:00Z");
    const home = run({
      config,
      now,
      measurements: {
        // 1 kW load and 0.5 kW import from 04:00Z to 10:30Z, in 15-minute readings.
        load0_emr: meter("2026-09-16T04:00:00Z", 27, 15, 0.25),
        grid_import_emr: meter("2026-09-16T04:00:00Z", 27, 15, 0.125),
        grid_export_emr: meter("2026-09-16T04:00:00Z", 27, 15, 0),
        "bat1-soc-factor": { data: { "2026-09-16T06:10:00Z": 0.4 }, dtype: "float64", tz: "UTC" },
      },
    });
    const history = home.slots.filter((slot) => slot.end <= at("2026-09-16T08:00:00Z"));
    expect(history.map((slot) => new Date(slot.start).toISOString())).toEqual([
      "2026-09-16T04:00:00.000Z",
      "2026-09-16T05:00:00.000Z",
      "2026-09-16T06:00:00.000Z",
      "2026-09-16T07:00:00.000Z",
    ]);
    for (const slot of history) {
      expect(slot.load).toBeCloseTo(1, 9);
      expect(slot.grid).toBeCloseTo(0.5, 9);
      expect(slot.sources).toMatchObject({ load: "measured", grid: "measured" });
    }
    expect(history[2]!.soc).toBeCloseTo(40, 9);
    expect(history[2]!.sources.soc).toBe("measured");
    // Planned slots that have passed show what was measured.
    const past = home.slots.find((slot) => slot.start === at("2026-09-16T09:00:00Z"))!;
    expect(past.load).toBeCloseTo(1, 9);
    expect(past.sources.load).toBe("measured");
    expect(past.sources.battery).toBe("planned");
    // Now: the mean power of the last interval of the meters.
    expect(home.current?.start).toBe(at("2026-09-16T10:00:00Z"));
    expect(home.current?.grid).toBeCloseTo(0.5, 9);
    expect(home.current?.sources.grid).toBe("measured");
  });

  it("replaces a planned load with a measured zero only in a completed slot", () => {
    const home = run({
      config,
      now: at("2026-09-16T10:30:00Z"),
      measurements: { load0_emr: meter("2026-09-16T09:00:00Z", 9, 15, 0) },
    });
    const past = home.slots.find((slot) => slot.start === at("2026-09-16T09:00:00Z"));
    const active = home.slots.find((slot) => slot.start === at("2026-09-16T10:00:00Z"));
    expect(past).toMatchObject({ load: 0, sources: { load: "measured" } });
    expect(active?.sources.load).toBe("planned");
    expect(home.current).toMatchObject({ load: 0, sources: { load: "measured" } });
  });

  it("skips counter resets and gaps", () => {
    const now = Date.parse("2026-09-16T10:30:00Z");
    const series = {
      data: {
        "2026-09-16T05:00:00Z": 10,
        "2026-09-16T05:30:00Z": 10.5,
        "2026-09-16T06:00:00Z": 0.2,
        "2026-09-16T06:30:00Z": 0.7,
        "2026-09-16T07:00:00Z": 1.2,
      },
      dtype: "float64",
      tz: "UTC",
    };
    const home = run({ config, now, measurements: { load0_emr: series } });
    const five = home.slots.find((slot) => slot.start === at("2026-09-16T05:00:00Z"))!;
    expect(five.load).toBeCloseTo(1, 9); // only the half before the reset
    const six = home.slots.find((slot) => slot.start === at("2026-09-16T06:00:00Z"))!;
    expect(six.load).toBeCloseTo(1, 9);
  });

  it("continues with forecasts after the plan, prices converted from money per Wh", () => {
    const hourly = (from: string, count: number, value: (i: number) => number) => {
      const data: Record<string, number | null> = {};
      for (let i = 0; i < count; i++)
        data[new Date(Date.parse(from) + i * 3_600_000).toISOString()] = value(i);
      return { data, dtype: "float64", tz: "UTC" };
    };
    const home = run({
      predictions: {
        pvforecast_ac_power: hourly("2026-09-16T08:00:00Z", 48, () => 2000),
        loadforecast_power_w: hourly("2026-09-16T08:00:00Z", 48, () => 500),
        elecprice_marketprice_wh: hourly("2026-09-16T08:00:00Z", 48, () => 0.0003),
        feed_in_tariff_wh: hourly("2026-09-16T08:00:00Z", 48, () => 0.00008),
      },
    });
    expect(home.slots).toHaveLength(48);
    const later = home.slots[30]!;
    expect(later.start).toBe(at("2026-09-17T14:00:00Z"));
    expect(later).toMatchObject({ grid: null, battery: null, soc: null });
    expect(later.solar).toBeCloseTo(2, 12);
    expect(later.load).toBeCloseTo(0.5, 12);
    expect(later.price).toBeCloseTo(0.3, 12);
    expect(later.tariff).toBeCloseTo(0.08, 12);
    expect(later.sources).toEqual({ solar: "forecast", load: "forecast" });
  });

  it("includes the final hour of a long hourly provider series on 15-minute slots", () => {
    const home = configured({
      predictions: { pvforecast_ac_power: meter("2026-09-16T08:00:00Z", 360, 60, 1) },
    });
    expect(home.slots.at(-1)?.end).toBe(at("2026-10-01T08:00:00Z"));
    expect(home.slots.at(-1)?.solar).toBeCloseTo(0.459);
  });

  it("works without a plan from forecasts alone, and with nothing at all", () => {
    const forecastOnly = deriveHome({
      config,
      plan: null,
      solution: null,
      thermal: null,
      now: RECORDED,
      ...empty,
      predictions: { pvforecast_ac_power: fixture("prediction-series.json") },
    });
    expect(forecastOnly.planned).toBeNull();
    expect(forecastOnly.slots.map((s) => [new Date(s.start).toISOString(), s.solar])).toEqual([
      ["2026-09-16T09:00:00.000Z", 0.01],
      ["2026-09-16T10:00:00.000Z", 0.01],
      ["2026-09-16T11:00:00.000Z", (30 + 333) / 2 / 1000],
      ["2026-09-16T12:00:00.000Z", 0.04],
    ]);
    expect(forecastOnly.current).toBeNull();
    const nothing = deriveHome({
      config: null,
      plan: null,
      solution: null,
      thermal: null,
      now: RECORDED,
      ...empty,
    });
    expect(nothing).toMatchObject({
      slots: [],
      devices: [],
      current: null,
      planned: null,
      solarConfigured: false,
    });
    expect(nothing.totals).toEqual({ cost: null, revenue: null, lossKwh: null });
  });
});

describe("deriveHome from the plan alone", () => {
  it("turns instructions into entries that last until the next one", () => {
    const home = configured({ solution: null, report: null });
    const bat1 = device(home, "bat1");
    expect(bat1.origin).toBe("plan");
    expect(bat1.entries[0]).toMatchObject({
      start: at("2026-09-16T10:15:00+02:00"),
      end: at("2026-09-16T17:15:00+02:00"),
      mode: "IDLE",
      code: "battery.hold",
      power: null,
    });
    expect(bat1.entries.at(-1)!.end).toBe(at("2026-09-17T10:15:00+02:00"));
    expect(home.planned).toEqual({
      start: at("2026-09-16T10:15:00+02:00"),
      end: at("2026-09-17T10:15:00+02:00"),
    });
    expect(home.slots).toEqual([]);
  });

  it("keeps the limit for charging a battery from solar surplus", () => {
    const recorded = fixture("configured/plan.json") as { instructions: object[] };
    const instructions = recorded.instructions.map((item) => ({
      ...item,
      pv_charge_limit_w: 2500,
    }));
    const plan = { ...recorded, instructions };
    const home = configured({ plan, solution: null, report: null });
    expect(device(home, "bat1").entries[0]).toMatchObject({ solarLimit: 2.5 });
    const unlimited = configured({ solution: null, report: null });
    expect(device(unlimited, "bat1").entries[0]).not.toHaveProperty("solarLimit");
  });

  it("keeps the configured kind and lists plan-only devices once", () => {
    const home = configured({
      config: { devices: { electric_vehicles: { ev1: {} } } },
      solution: null,
      report: null,
    });
    expect(home.devices.map((d) => [d.id, d.kind, d.configured])).toEqual([
      ["ev1", "vehicle", true],
      ["bat1", "battery", false],
      ["bat2", "battery", false],
      ["dishwasher", "appliance", false],
    ]);
  });

  it("keeps devices of the plan without a configuration", () => {
    const home = configured({ config: null, solution: null, report: null });
    expect(home.devices.map((d) => [d.id, d.kind, d.configured])).toEqual([
      ["bat1", "battery", false],
      ["bat2", "battery", false],
      ["ev1", "battery", false],
      ["dishwasher", "appliance", false],
    ]);
    expect(home.timezone).toBe("UTC");
  });
});

describe("deriveHome with a heat pump", () => {
  const start = Date.parse("2026-01-10T06:00:00Z");
  const iso = (i: number) =>
    new Date(start + i * 3_600_000).toISOString().replace(".000Z", "+00:00");
  const solution = {
    id: "optimization-ohmrakel42@x",
    generated_at: iso(0),
    total_costs_amt: 1,
    total_revenues_amt: 0,
    total_losses_energy_wh: 0,
    solution: {
      data: Object.fromEntries(
        [0, 1].map((i) => [
          iso(i),
          {
            date_time: iso(i),
            load_energy_wh: 1500,
            grid_consumption_energy_wh: 1500,
            grid_feedin_energy_wh: 0,
            costs_amt: 0.5,
            revenue_amt: 0,
          },
        ]),
      ),
      dtypes: {},
      tz: "UTC",
      datetime_columns: ["date_time"],
    },
    prediction: {
      data: Object.fromEntries(
        [0, 1].map((i) => [
          iso(i),
          {
            date_time: iso(i),
            pvforecast_ac_energy_wh: 0,
            loadforecast_energy_wh: 500,
            elec_price_amt_kwh: 0.3,
            feed_in_tariff_amt_kwh: 0.08,
            hp1_planned_heat_w: i ? 0 : 3000,
            hp1_planned_electric_w: i ? 0 : 1000,
            hp1_room_temperature_c: 21 - i,
          },
        ]),
      ),
      dtypes: {},
      tz: "UTC",
      datetime_columns: ["date_time"],
    },
  };
  const thermal = [
    {
      zone_id: "living",
      plan_id: "hp1@2026-01-10T06:00:00+00:00",
      intervals: [0, 1].map((i) => ({
        start_datetime: iso(i),
        end_datetime: iso(i + 1),
        min_temperature_c: 19,
        target_temperature_c: 21,
        max_temperature_c: 23,
        heating_allowed: i === 0,
      })),
    },
  ];
  const config = {
    general: { timezone: "Europe/Berlin" },
    devices: {
      heat_sources: { hp1: { device_id: "hp1", kind: "heat_pump", zone_ids: ["living"] } },
    },
  };
  const report = {
    interval_seconds: 3600,
    first_slot_fraction: 1,
    warnings: [
      { code: "thermal_protection_violated", message: "Zone living.", devices: ["hp1"] },
      { code: "other_note", message: "General." },
    ],
  };

  it("plans heat, electric power and the temperature band", () => {
    const home = deriveHome({
      config,
      plan: null,
      solution,
      thermal,
      report,
      now: start + 60_000,
      ...empty,
    });
    const hp1 = device(home, "hp1");
    expect(hp1.kind).toBe("heat");
    expect(hp1.links).toEqual(["living"]);
    expect(hp1.entries.map((e) => [e.code, e.power, e.heat, e.room])).toEqual([
      ["heat.on", 1, 3, 21],
      ["heat.blocked", 0, 0, 20],
    ]);
    expect(hp1.entries[0]!.temperature).toEqual({ low: 19, target: 21, high: 23, allowed: true });
    expect(home.slots[0]).toMatchObject({ heat: 1, load: 0.5 });
    expect(home.slots[0]!.sources.heat).toBe("planned");
    expect(hp1.warnings).toEqual(["thermal_protection_violated"]);
    expect(home.warnings.map((w) => w.code)).toEqual(["other_note"]);
    expect(home.solarConfigured).toBe(false);
  });

  it("shows the thermal plan alone as targets", () => {
    const home = deriveHome({ config, plan: null, solution: null, thermal, now: start, ...empty });
    expect(device(home, "hp1").origin).toBe("thermal");
    expect(device(home, "hp1").entries.map((e) => e.code)).toEqual(["heat.target", "heat.blocked"]);
  });
});

describe("deriveHome across changes of the clock", () => {
  const hourlyFrom = (from: string, count: number) => {
    const data: Record<string, number> = {};
    for (let i = 0; i < count; i++)
      data[new Date(Date.parse(from) + i * 3_600_000).toISOString()] = 1000;
    return { data, dtype: "float64", tz: "UTC" };
  };
  const make = (zone: string, from: string, count: number, now: number) =>
    deriveHome({
      config: { general: { timezone: zone }, optimization: { interval_sec: 3600 } },
      plan: null,
      solution: null,
      thermal: null,
      now,
      ...empty,
      predictions: { pvforecast_ac_power: hourlyFrom(from, count) },
    });

  it("has 25 hours on the last Sunday of October in Berlin", async () => {
    const { dayKey } = await import("./time");
    const home = make(
      "Europe/Berlin",
      "2026-10-24T20:00:00Z",
      30,
      Date.parse("2026-10-24T20:00:00Z"),
    );
    const day = home.slots.filter((slot) => dayKey(slot.start, "Europe/Berlin") === "2026-10-25");
    expect(day).toHaveLength(25);
    expect(new Set(day.map((slot) => slot.end - slot.start))).toEqual(new Set([3_600_000]));
  });

  it("has 23 hours on the last Sunday of March in Berlin", async () => {
    const { dayKey } = await import("./time");
    const home = make(
      "Europe/Berlin",
      "2026-03-28T20:00:00Z",
      30,
      Date.parse("2026-03-28T20:00:00Z"),
    );
    expect(
      home.slots.filter((slot) => dayKey(slot.start, "Europe/Berlin") === "2026-03-29"),
    ).toHaveLength(23);
  });

  it("starts hourly slots at full local hours in a half-hour zone", () => {
    const home = make(
      "Asia/Kolkata",
      "2026-09-16T00:00:00Z",
      6,
      Date.parse("2026-09-16T00:00:00Z"),
    );
    expect(new Date(home.slots[0]!.start).toISOString()).toBe("2026-09-15T23:30:00.000Z");
    expect(home.slots[0]!.solar).toBeCloseTo(1, 12);
  });
});
