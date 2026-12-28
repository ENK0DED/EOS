import { catalog, storageKeys } from "@/domain/devices";
import { bandClass, modeLabel } from "./modes";
import { describe, expect, it } from "vitest";
import {
  absencesOf,
  configPath,
  planningDevices,
  deviceFacts,
  deviceKey,
  durationMinutes,
  lastPoint,
  readingKeys,
  readingValue,
  roomBands,
  runTargets,
  segments,
} from "./model";
import { buildRunBody, initialRunForm, reconcileRunForm, suggestCharge } from "./run";
import { fromLocalInput, slotStart, toLocalInput } from "./zoned";

// Trimmed from the answer of PUT /v1/config in integ/all:parity/rest/golden/e/configured.json,
// with a heat source and a zone added in the shape of HeatSourceSettings and ThermalZoneSettings.
const config = {
  general: { timezone: "Europe/Berlin" },
  optimization: { horizon_hours: 24, interval_sec: 900 },
  devices: {
    batteries: {
      bat1: {
        device_id: "bat1",
        min_soc_percentage: 10,
        max_soc_percentage: 100,
        effective_nominal_capacity_wh: 8000,
        effective_max_charge_power_w: 5000,
        effective_max_discharge_power_w: 4000,
        effective_min_soc_percentage: 10,
        effective_max_soc_percentage: 100,
        reserve_soc_percentage: null,
        levelized_cost_of_storage_amt_kwh: 0,
        measurement_key_soc_factor: "bat1-soc-factor",
        measurement_key_temperature_degc: "bat1-temperature-degc",
        measurement_key_charge_power_w: "bat1-charge-power-w",
        measurement_key_discharge_power_w: "bat1-discharge-power-w",
      },
    },
    electric_vehicles: {
      ev1: {
        device_id: "ev1",
        min_soc_percentage: 80,
        effective_nominal_capacity_wh: 60000,
        effective_max_charge_power_w: 7000,
        effective_min_soc_percentage: 80,
        effective_max_soc_percentage: 100,
        min_soc_deadline_datetime: null,
        charge_start_datetime: null,
        measurement_key_soc_factor: "ev1-soc-factor",
      },
    },
    inverters: {
      inv1: {
        device_id: "inv1",
        battery_id: "bat1",
        effective_nominal_power_w: 8000,
        measurement_key_temperature_degc: "inv1-temperature-degc",
      },
    },
    home_appliances: {
      dishwasher: {
        device_id: "dishwasher",
        consumption_wh: 1500,
        duration_h: 2,
        num_cycles: 1,
        effective_num_cycles: 1,
        schedule_mode: "ONCE",
        time_windows: null,
        cycles_completed_measurement_key: "dishwasher.cycles_completed",
        measurement_keys: ["dishwasher.cycles_completed", "dishwasher.run_started_at"],
      },
    },
    heat_sources: {
      hp1: {
        device_id: "hp1",
        kind: "heat_pump",
        enabled: true,
        max_electric_power_w: 3000,
        min_electric_power_w: 0,
        zone_ids: ["living"],
        electric_power_measurement_key: "hp1-power-w",
      },
    },
  },
  thermal: {
    zones: {
      living: { zone_id: "living", room_temperature_measurement_key: "living-temperature-degc" },
    },
  },
};

describe("configured devices", () => {
  it("lists every device by kind", () => {
    expect(planningDevices(config).map(({ id, kind }) => ({ id, kind }))).toEqual([
      { id: "bat1", kind: "battery" },
      { id: "ev1", kind: "vehicle" },
      { id: "hp1", kind: "heat" },
      { id: "dishwasher", kind: "appliance" },
      { id: "inv1", kind: "inverter" },
    ]);
    expect(planningDevices(null)).toEqual([]);
    expect(planningDevices({ devices: { batteries: null } })).toEqual([]);
  });

  it("shows the effective limits and links the field the user changes", () => {
    const facts = deviceFacts(config, "battery", "bat1");
    expect(facts.map((fact) => fact.key)).toEqual([
      "capacity",
      "minSoc",
      "maxSoc",
      "maxCharge",
      "maxDischarge",
      "storageCost",
    ]);
    expect(facts[0]).toEqual({
      key: "capacity",
      value: 8000,
      unit: "wh",
      path: "devices/batteries/bat1/profile_adjustment/nominal_capacity_wh",
    });
    expect(facts[1]?.path).toBe("devices/batteries/bat1/min_soc_percentage");
    expect(deviceFacts(config, "vehicle", "ev1").find((fact) => fact.key === "target")?.value).toBe(
      80,
    );
    expect(deviceFacts(config, "heat", "hp1").find((fact) => fact.key === "zones")?.value).toEqual([
      "living",
    ]);
    expect(deviceFacts(config, "battery", "missing")).toEqual([]);
    expect(configPath("appliance", "dishwasher")).toBe("devices/home_appliances/dishwasher");
  });

  it("reads the shared and the per-run windows of an appliance", () => {
    const withWindows = structuredClone(config);
    Object.assign(withWindows.devices.home_appliances.dishwasher as Record<string, unknown>, {
      // As GET /v1/config serializes TimeWindow: naive times, ISO 8601 durations.
      time_windows: { windows: [{ start_time: "22:00:00.000000", duration: "PT8H" }] },
      cycle_time_windows: {
        windows: [
          { start_time: "12:00:00.000000", duration: "PT2H", value: 1, day_of_week: 5 },
          { start_time: "06:00", duration: "1 hour", end_time: "09:30", value: 0 },
          { start_time: "07:00", duration: "PT1H", value: null },
        ],
      },
    });
    const facts = deviceFacts(withWindows, "appliance", "dishwasher");
    const window = { weekday: null, date: null, month: null };
    expect(facts.find((fact) => fact.key === "windows")).toMatchObject({
      unit: "windows",
      path: "devices/home_appliances/dishwasher/time_windows",
      value: [{ cycle: null, windows: [{ ...window, start: "22:00", end: "06:00", days: 1 }] }],
    });
    expect(facts.find((fact) => fact.key === "cycleWindows")?.value).toEqual([
      { cycle: 0, windows: [{ ...window, start: "06:00", end: "09:30", days: 0 }] },
      { cycle: 1, windows: [{ ...window, weekday: 5, start: "12:00", end: "14:00", days: 0 }] },
    ]);
  });

  it("reads durations in the forms the config takes", () => {
    expect(durationMinutes("PT1H30M")).toBe(90);
    expect(durationMinutes("P1DT2H")).toBe(1560);
    expect(durationMinutes("2 hours 15 minutes")).toBe(135);
    expect(durationMinutes("01:30:00")).toBe(90);
    expect(durationMinutes(5400)).toBe(90);
    expect(durationMinutes("soon")).toBeNull();
    expect(durationMinutes("PT")).toBeNull();
  });

  it("reads device lists keyed by device_id, with index paths", () => {
    const listed = {
      optimization: { horizon_hours: 1, interval_sec: 3600 },
      devices: {
        batteries: [
          { device_id: "bat1", min_soc_percentage: 10 },
          { min_soc_percentage: 5 },
          { device_id: "bat2", min_soc_percentage: 20 },
        ],
        electric_vehicles: [{ device_id: "ev1", max_soc_percentage: 80 }],
      },
    };
    expect(planningDevices(listed).map(({ id, kind }) => ({ id, kind }))).toEqual([
      { id: "bat1", kind: "battery" },
      { id: "bat2", kind: "battery" },
      { id: "ev1", kind: "vehicle" },
    ]);
    expect(deviceKey(listed, "battery", "bat2")).toBe("2");
    expect(deviceFacts(listed, "battery", "bat2")).toEqual([
      {
        key: "minSoc",
        value: 20,
        unit: "percent",
        path: "devices/batteries/2/min_soc_percentage",
      },
    ]);
    const targets = runTargets(listed);
    expect(targets.vehicles).toEqual(["ev1"]);
    expect(targets.batteries.map((item) => [item.id, item.min, item.max])).toEqual([
      ["bat1", 10, 100],
      ["bat2", 20, 100],
      ["ev1", 0, 80],
    ]);
  });
});

describe("readings", () => {
  it("never infers permission to write an appliance cycle count", () => {
    const appliance = config.devices.home_appliances.dishwasher;
    const devices = {
      home_appliances: { dishwasher: { ...appliance, cycles_completed_measurement_key: null } },
    };
    expect(readingKeys({ ...config, devices }, "appliance", "dishwasher")).toEqual([]);
  });
  it("offers the configured keys with their units", () => {
    expect(
      readingKeys(config, "battery", "bat1").map((item) => [item.key, item.unit, item.scale]),
    ).toEqual([
      ["bat1-soc-factor", "percent", 0.01],
      ["bat1-charge-power-w", "w", 1],
      ["bat1-discharge-power-w", "w", 1],
      ["bat1-temperature-degc", "degc", 1],
    ]);
    expect(readingKeys(config, "appliance", "dishwasher").map((item) => item.key)).toEqual([
      "dishwasher.cycles_completed",
    ]);
    expect(readingKeys(config, "heat", "hp1").map((item) => item.key)).toEqual([
      "hp1-power-w",
      "living-temperature-degc",
    ]);
  });

  it("stores a state of charge as a factor, as the recordings do", () => {
    const [soc] = readingKeys(config, "battery", "bat1");
    expect(readingValue(soc!, "60")).toEqual({ value: 0.6 });
    expect(readingValue(soc!, "57,5")).toEqual({ value: 0.575 });
    expect(readingValue(soc!, "101")).toEqual({ problem: "range" });
    expect(readingValue(soc!, "")).toEqual({ problem: "value" });
    const [cycles] = readingKeys(config, "appliance", "dishwasher");
    expect(readingValue(cycles!, "1.5")).toEqual({ problem: "value" });
  });

  it("finds the latest value of a series", () => {
    expect(
      lastPoint({
        data: { "2026-09-16T08:15:00Z": 0.6, "2026-09-16T07:15:00Z": 0.5 },
        dtype: "float64",
        tz: "UTC",
      }),
    ).toEqual({
      at: Date.parse("2026-09-16T08:15:00Z"),
      value: 0.6,
    });
    expect(lastPoint({ data: {}, dtype: "object", tz: null })).toBeNull();
  });
});

describe("home time", () => {
  it("round-trips wall-clock values in the home zone", () => {
    const ms = Date.parse("2026-09-16T08:20:00Z");
    expect(toLocalInput(ms, "Europe/Berlin")).toBe("2026-09-16T10:20");
    expect(fromLocalInput("2026-09-16T10:20", "Europe/Berlin")).toBe(ms);
    expect(fromLocalInput("2026-02-30T10:20", "Europe/Berlin")).toBeNull();
  });

  it("handles the changes of the clock", () => {
    expect(fromLocalInput("2026-03-29T02:30", "Europe/Berlin")).toBe(
      Date.parse("2026-03-29T01:30:00Z"),
    );
    expect(fromLocalInput("2026-10-25T02:30", "Europe/Berlin")).toBe(
      Date.parse("2026-10-25T00:30:00Z"),
    );
  });

  it("counts slots from local midnight", () => {
    const now = Date.parse("2026-09-16T08:20:30Z");
    expect(slotStart(now, 900, "Europe/Berlin")).toBe(Date.parse("2026-09-16T08:15:00Z"));
    expect(slotStart(now, 3600, "Asia/Kolkata")).toBe(Date.parse("2026-09-16T07:30:00Z"));
  });
});

describe("planning run", () => {
  const now = Date.parse("2026-09-16T08:20:30Z");
  const zone = "Europe/Berlin";
  const targets = runTargets(config);

  it("reads every configured device ID once while preparing the form", () => {
    let reads = 0;
    const batteries = Array.from({ length: 10 }, (_, index) => ({
      get device_id() {
        reads++;
        return "storage-" + index;
      },
    }));
    const result = runTargets({
      devices: {
        batteries,
        heat_sources: { boiler: { enabled: false }, pump: { device_id: "hp", enabled: true } },
      },
    });
    expect(result.batteries).toHaveLength(10);
    expect(result.heatSources).toEqual(["boiler", "hp"]);
    expect(result.changeable).toHaveLength(11);
    expect(result.changeable.at(-1)).toEqual({ id: "hp", kind: "heat" });
    expect(reads).toBe(10);
  });

  it("reads the slots and the devices from the configuration", () => {
    expect(targets.controlSlots).toBe(96);
    expect(targets.batteries.map((item) => item.socKey)).toEqual([
      "bat1-soc-factor",
      "ev1-soc-factor",
    ]);
    expect(targets.batteries.map((item) => [item.id, item.min, item.max])).toEqual([
      ["bat1", 10, 100],
      ["ev1", 80, 100],
    ]);
    expect(targets.changeable.map((item) => item.id)).toEqual(["bat1", "ev1", "hp1", "dishwasher"]);
  });

  it("sends nothing while no override is switched on", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput);
    expect(form.soc.bat1?.value).toBe("");
    expect(buildRunBody(form, targets, now, zone)).toEqual({ body: {}, problems: [] });
  });

  it.each([
    [0, 0, "0"],
    [1, 30, "100"],
    [0.625, 30, "62.5"],
    [0.29, 1, "29"],
    [0.6, 31, ""],
    [0.83, -1, ""],
    [null, 1, ""],
    [1.01, 1, ""],
    [-0.01, 1, ""],
    [NaN, 1, ""],
  ] as const)("checks charge factor %s at age %s seconds", (factor, age, expected) => {
    const series = { data: { [new Date(now - age * 1000).toISOString()]: factor } };
    expect(suggestCharge("soc", series, now, 30).value).toBe(expected);
  });

  it("interprets an offset-free charge timestamp as UTC like the live display", () => {
    const series = { data: { "2026-09-16T08:20:00": 0.65 } };
    expect(suggestCharge("soc", series, now, 300).value).toBe("65");
  });

  it("rechecks the original reading against the current age limit", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput);
    const series = { data: { "2026-09-16T08:20:00Z": 0.625, "2026-09-16T08:25:00Z": 0.77 } };
    form.soc.bat1 = suggestCharge("bat1-soc-factor", series, now, 300);
    expect(buildRunBody(form, targets, now, zone).body.soc).toEqual({ bat1: 62.5 });
    const stricter = runTargets({ ...config, optimization: { measurement_max_age_seconds: 29 } });
    expect(buildRunBody(form, stricter, now, zone)).toEqual({
      body: {},
      problems: [{ field: "soc.bat1", code: "expired" }],
    });
  });

  it("never converts a removed zone into a whole-home absence", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput, ["ev1"]);
    form.absence.enabled = true;
    form.absence.zones = ["living"];
    form.plugged.ev1!.enabled = true;
    form.blocks.hp1!.enabled = true;
    const updated = reconcileRunForm(
      form,
      targets,
      { ...targets, zones: ["hall"] },
      now,
      zone,
      zone,
    );
    expect(updated.absenceChanged).toBe(true);
    expect(updated.form.absence.enabled).toBe(false);
    expect(updated.form.plugged.ev1).toEqual(form.plugged.ev1);
    expect(updated.form.changed).toEqual(["ev1"]);
    const changed = reconcileRunForm(form, targets, targets, now, "UTC", zone);
    expect(changed.removed.sort()).toEqual(["ev1", "hp1"]);
    expect(changed.form.blocks.hp1?.enabled).toBe(false);
    expect(changed.form.absence.enabled).toBe(false);
  });

  it("drops changed device types and suggestions whose meter was replaced", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput, ["ev1"]);
    form.soc.bat1 = { enabled: true, value: "50", suggestion: { key: "old-key", at: now } };
    form.soc.ev1 = { enabled: true, value: "32" };
    const next = {
      ...targets,
      changeable: targets.changeable.filter((d) => d.id !== "ev1"),
      vehicles: [],
    };
    const updated = reconcileRunForm(form, targets, next, now, zone, zone);
    expect(updated.removed.sort()).toEqual(["bat1", "ev1"]);
    expect(updated.form.changed).toEqual([]);
    expect(buildRunBody(updated.form, next, now, zone).body).toEqual({});
  });

  it("sends the switched-on runtime values", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput, ["ev1"]);
    form.soc.ev1 = { enabled: true, value: "10" };
    form.plugged.ev1 = { enabled: true, start: "2026-09-16T10:15", end: "2026-09-16T11:15" };
    form.blocks.hp1 = { enabled: true, start: "2026-09-16T12:00", end: "2026-09-16T14:00" };
    form.absence = {
      enabled: true,
      start: "2026-09-16T12:00",
      end: "",
      label: " Holiday ",
      zones: ["living", "unknown"],
    };
    const { body, problems } = buildRunBody(form, targets, now, zone);
    expect(problems).toEqual([]);
    expect(body.soc).toEqual({ ev1: 10 });
    const plugged = (body.vehicle_available as Record<string, boolean[]>).ev1!;
    expect(plugged).toHaveLength(96);
    expect(plugged.slice(0, 5)).toEqual([true, true, true, true, false]);
    expect(body.heat_source_blocks).toEqual({
      hp1: [{ start: "2026-09-16T10:00:00.000Z", end: "2026-09-16T12:00:00.000Z" }],
    });
    expect(body.absences).toEqual([
      { start: "2026-09-16T10:00:00.000Z", end: null, zone_ids: ["living"], label: "Holiday" },
    ]);
    expect(body.changed_devices).toEqual(["ev1"]);
  });

  it("omits a vehicle override without control slots and an invalid absence", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput);
    form.plugged.ev1 = { enabled: true, start: "2026-09-16T10:15", end: "2026-09-16T11:15" };
    form.absence = {
      ...form.absence,
      enabled: true,
      start: "2026-09-16T12:00",
      end: "",
      label: "x".repeat(81),
    };
    expect(buildRunBody(form, { ...targets, controlSlots: 0 }, now, zone)).toEqual({
      body: {},
      problems: [
        { field: "plugged.ev1", code: "slots" },
        { field: "absence.label", code: "label" },
      ],
    });
    form.plugged.ev1.enabled = false;
    form.absence.label = "";
    form.absence.end = form.absence.start;
    expect(buildRunBody(form, targets, now, zone)).toEqual({
      body: {},
      problems: [{ field: "absence", code: "order" }],
    });
  });

  it("refuses values the server would reject", () => {
    const form = initialRunForm(targets, now, zone, toLocalInput, ["inv1"]);
    form.soc.bat1 = { enabled: true, value: "120" };
    form.blocks.hp1 = { enabled: true, start: "2026-09-16T14:00", end: "2026-09-16T12:00" };
    form.plugged.ev1 = { enabled: true, start: "soon", end: "2026-09-16T12:00" };
    const { body, problems } = buildRunBody(form, targets, now, zone);
    expect(problems).toEqual([
      { field: "soc.bat1", code: "soc" },
      { field: "plugged.ev1", code: "time" },
      { field: "blocks.hp1", code: "order" },
    ]);
    expect(body).toEqual({});
  });
});

describe("absences", () => {
  it("reads the answer of GET /v1/thermal/absences", () => {
    // From integ/all:parity/rest/golden/a/presence.json, "list again".
    const answer = {
      now: "2026-09-16T10:20:30.123456+02:00",
      timezone: "Europe/Berlin",
      active: null,
      next: {
        id: "8915dcd5efb9",
        start: "2026-09-16T12:00:00+02:00",
        end: "2026-09-16T18:00:00+02:00",
        zone_ids: [],
        label: null,
      },
      absences: [
        {
          id: "8915dcd5efb9",
          start: "2026-09-16T12:00:00+02:00",
          end: "2026-09-16T18:00:00+02:00",
          zone_ids: [],
          label: null,
        },
        {
          id: "trip1",
          start: "2026-09-16T12:00:00+02:00",
          end: null,
          zone_ids: ["living"],
          label: "trip",
        },
      ],
    };
    const result = absencesOf(answer);
    expect(result.next).toBe("8915dcd5efb9");
    expect(result.active).toBeNull();
    expect(result.absences.map((item) => [item.id, item.end, item.label])).toEqual([
      ["8915dcd5efb9", Date.parse("2026-09-16T16:00:00Z"), null],
      ["trip1", null, "trip"],
    ]);
  });
});

describe("schedule", () => {
  it("joins equal slots and averages their power", () => {
    const hour = 3600000;
    const entry = (slot: number, mode: string, power: number | null, soc: number | null) => ({
      start: slot * hour,
      end: (slot + 1) * hour,
      mode,
      factor: 1,
      power,
      energy: mode === "FORCED_CHARGE" ? power : null,
      soc,
    });
    expect(
      segments([
        entry(1, "IDLE", 0, 50),
        entry(0, "IDLE", 2, 40),
        entry(2, "FORCED_CHARGE", 5, 80),
      ]),
    ).toEqual([
      {
        start: 0,
        end: 2 * hour,
        mode: "IDLE",
        factor: 1,
        solarLimit: null,
        power: 1,
        heat: null,
        energy: null,
        soc: 40,
      },
      {
        start: 2 * hour,
        end: 3 * hour,
        mode: "FORCED_CHARGE",
        factor: 1,
        solarLimit: null,
        power: 5,
        heat: null,
        energy: 5,
        soc: 80,
      },
    ]);
    const limits = [2.5, 2.5, 0, undefined].map((solarLimit, slot) => ({
      ...entry(slot, "IDLE", 0, 50),
      ...(solarLimit === undefined ? {} : { solarLimit }),
    }));
    expect(segments(limits).map(({ start, solarLimit }) => [start / hour, solarLimit])).toEqual([
      [0, 2.5],
      [2, 0],
      [3, null],
    ]);
  });

  it("joins the slots of a room plan", () => {
    const slot = (start: string, end: string, target: number, heating = true) => ({
      start_datetime: start,
      end_datetime: end,
      min_temperature_c: 19,
      target_temperature_c: target,
      max_temperature_c: 23,
      heating_allowed: heating,
    });
    const bands = roomBands([
      slot("2026-09-16T10:00:00Z", "2026-09-16T11:00:00Z", 21),
      slot("2026-09-16T11:00:00Z", "2026-09-16T12:00:00Z", 21),
      slot("2026-09-16T12:00:00Z", "2026-09-16T13:00:00Z", 20.5, false),
    ]);
    expect(bands.map((band) => [band.target, band.heating, band.end - band.start])).toEqual([
      [21, true, 2 * 3600000],
      [20.5, false, 3600000],
    ]);
  });
});

it("shares identity without allowing inferred measurements to be written", () => {
  const input = {
    devices: {
      batteries: { alias: { device_id: "b" } },
      electric_vehicles: [{ device_id: "car" }],
    },
  };
  const b = catalog(input).find("battery", "b")!;
  expect(storageKeys(b).soc).toBe("b-soc-factor");
  expect(deviceKey(input, "battery", "b")).toBe("alias");
  expect(deviceKey(input, "vehicle", "car")).toBe("0");
  expect(readingKeys(input, "battery", "b")).toEqual([]);
  const label = (key: string) => key;
  expect(modeLabel("battery", "GRID_SUPPORT_IMPORT", label, () => true)).not.toBe(
    modeLabel("vehicle", "GRID_SUPPORT_IMPORT", label, () => true),
  );
});

it("does not draw a room target as an idle device", () => {
  expect(bandClass("TARGET")).toBe("band-auto");
  expect(bandClass("BLOCKED")).toBe("band-off");
});
