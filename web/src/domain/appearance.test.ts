import { describe, expect, it } from "vitest";
import {
  appearance,
  findChoice,
  houseEquipment,
  parkedCar,
  selectedCars,
  shapes,
} from "./appearance";
import { daylight, solarPosition } from "./daylight";
import { layout, snowCover } from "@/components/house/layout";
import { vehicles, chargePort, profile } from "@/components/house/profiles";
import { deriveHome } from "./derive";
import { fixture, RECORDED } from "./fixtures";
import { epoch } from "./wire";

const meters = { now: RECORDED, measurements: {} };
const config = fixture("configured/config.json");
function example(at = "2026-09-16T08:20:00Z", batteryWatts?: number) {
  return deriveHome({
    config,
    now: RECORDED,
    measurements: {},
    predictions: {},
    plan: fixture("configured/plan.json"),
    solution: fixture("configured/solution.json"),
    thermal: [],
    statuses: {
      ...(batteryWatts !== undefined
        ? {
            bat1: {
              type: "PowerMeasurement",
              measurement_timestamp: at,
              values: [{ commodity_quantity: "ELECTRIC.POWER.L1", value: batteryWatts }],
            },
          }
        : {}),
      ev1: {
        type: "PowerMeasurement",
        measurement_timestamp: at,
        values: [{ commodity_quantity: "ELECTRIC.POWER.L1", value: 2740 }],
      },
    },
  });
}

describe("household appearance", () => {
  it("only accepts values from the available choices", () => {
    expect(findChoice(shapes, "castle")).toBe("castle");
    expect(findChoice(shapes, "unknown")).toBeUndefined();
    expect(findChoice(shapes, null)).toBeUndefined();
  });

  it("starts with the south-facing gabled house and bounds values from imported files", () => {
    expect(appearance()).toMatchObject({
      shape: "house",
      garage: true,
      solar_layout: "roof",
      balcony_panels: 2,
      facing: "S",
    });
    const car = parkedCar("A", 0);
    expect(
      appearance({
        eosdash: {
          home: {
            shape: "unknown",
            balcony_panels: 9,
            hidden_equipment: ["vehicle", "other"],
            cars: [car, car, { vehicle_id: "B", paint: "red" }, { vehicle_id: "C" }],
          },
        },
      }),
    ).toMatchObject({
      shape: "house",
      balcony_panels: 4,
      hidden_equipment: ["vehicle"],
      cars: [car, { vehicle_id: "B", paint: car.paint }],
    });
    expect(selectedCars(["X", "Y", "Z"], [car])).toEqual([parkedCar("X", 0), parkedCar("Y", 1)]);
    expect(selectedCars(["Y", "A"], [car])).toEqual([car]);
  });
  it("shows only installed devices and separates fresh measurements from plans", () => {
    const home = example();
    const design = appearance();
    expect(houseEquipment(config, home, false, design, meters)).toMatchObject({
      solar: true,
      battery: true,
      inverter: true,
      producing: false,
      soc: null,
      cars: [{ vehicle_id: "ev1", state: "charging" }],
    });
    expect(houseEquipment(config, home, true, design, meters).cars[0].state).toBe("parked");
    expect(
      houseEquipment(config, example("2026-09-15T08:00:00Z"), false, design, meters).cars[0].state,
    ).toBe("parked");
    expect(houseEquipment({}, home, false, design, meters)).toMatchObject({
      solar: false,
      battery: false,
      inverter: false,
      vehicle: false,
      cars: [],
    });
    expect(
      houseEquipment(
        config,
        home,
        false,
        { ...design, hidden_equipment: ["battery", "vehicle"] },
        meters,
      ),
    ).toMatchObject({ battery: false, vehicle: false, cars: [] });
    const heating = {
      devices: {
        heat_sources: {
          pump: { kind: "heat_pump", enabled: true },
          room: { kind: "electric_room", enabled: false },
        },
      },
    };
    expect(houseEquipment(heating, home, false, design, meters)).toMatchObject({
      pump: true,
      radiator: false,
      fan: false,
    });
    heating.devices.heat_sources.room.enabled = true;
    expect(houseEquipment(heating, home, false, design, meters).radiator).toBe(true);
  });
  it("uses fresh per-device power and counter changes even without resource status", () => {
    const home = example("2026-09-10T01:00:00Z");
    const settings = {
      devices: {
        heat_sources: {
          pump: { kind: "heat_pump", enabled: true, electric_power_measurement_key: "heat" },
        },
        inverters: { inv: {} },
        electric_vehicles: { ev1: { measurement_key_charge_power_w: "car" } },
      },
      measurement: { pv_production_emr_keys: ["generation"] },
      optimization: { measurement_max_age_seconds: 300 },
    };
    const recent = { data: { "2026-09-16T08:18:00Z": 3300 } };
    const readings = {
      now: RECORDED,
      measurements: {
        heat: recent,
        car: recent,
        generation: { data: { "2026-09-16T08:17:00Z": 3, "2026-09-16T08:18:00Z": 4 } },
      },
    };
    expect(houseEquipment(settings, home, false, appearance(), readings)).toMatchObject({
      fan: true,
      producing: true,
      cars: [{ state: "charging" }],
    });
    expect(
      houseEquipment(
        settings,
        home,
        false,
        { ...appearance(), hidden_equipment: ["heat"] },
        readings,
      ).fan,
    ).toBe(false);
    expect(
      houseEquipment(settings, home, false, appearance(), {
        ...readings,
        now: RECORDED + 1_200_000,
      }),
    ).toMatchObject({ fan: false, producing: false, cars: [{ state: "parked" }] });
    const pvforecast = { planes: [{ measurement_key: "watts" }] };
    const pv = houseEquipment({ ...settings, pvforecast }, home, false, appearance(), {
      now: RECORDED,
      measurements: { watts: recent },
    });
    expect(pv.producing).toBe(true);
  });

  it("keeps heat pump and radiator power separate and omits partial totals", () => {
    const heat_sources = {
      pump: { kind: "heat_pump", enabled: true, electric_power_measurement_key: "compressor" },
      radiator: { kind: "electric_room", enabled: true, electric_power_measurement_key: "element" },
    };
    const recent = (watts: number) => ({ data: { "2026-09-16T08:18:00Z": watts } });
    const readings = { ...meters, measurements: { compressor: recent(1750), element: recent(0) } };
    const settings = { devices: { heat_sources } };
    const home = example();
    expect(houseEquipment(settings, home, false, appearance(), readings)).toMatchObject({
      fan: true,
      heatPower: { pump: 1.75, radiator: 0 },
    });
    expect(houseEquipment(settings, home, true, appearance(), readings).heatPower).toEqual({
      pump: null,
      radiator: null,
    });
    const mixed = {
      devices: { heat_sources: { ...heat_sources, second: { kind: "heat_pump", enabled: true } } },
    };
    expect(houseEquipment(mixed, home, false, appearance(), readings)).toMatchObject({
      fan: true,
      heatPower: { pump: null, radiator: 0 },
    });
  });
  it("keeps the balcony microinverter off the utility wall", () => {
    const design = { ...appearance(), solar_layout: "balcony" as const };
    const equipment = houseEquipment(config, example(), false, design, meters);
    expect(equipment).toMatchObject({
      solar: true,
      battery: true,
      inverter: false,
      producing: false,
    });
    expect(layout({ ...equipment, design, inverter: true })).toMatchObject({
      inverter: false,
      balconyPanels: 2,
    });
    expect(
      layout({ ...equipment, design: { ...design, solar_layout: "both" }, inverter: true })
        .inverter,
    ).toBe(true);
  });

  it("keeps an independent inverter if the former balcony array is removed", () => {
    const design = { ...appearance(), solar_layout: "balcony" as const };
    const storage = { devices: { batteries: { bat: {} }, inverters: { inv: {} } } };
    const gear = houseEquipment(storage, example(), false, design, meters);
    expect(gear).toMatchObject({ solar: false, inverter: true, battery: true });
    expect(layout({ ...gear, design })).toMatchObject({ balconyPanels: 0, inverter: true });
  });

  it("uses the last PV counter interval when its end is fresh and the gap is allowed", () => {
    const home = example();
    const settings = {
      devices: { inverters: { inv: {} } },
      measurement: { pv_production_emr_keys: ["pv"] },
    };
    const pair = { "2026-09-16T08:13:00Z": 2, "2026-09-16T08:18:00Z": 3 };
    const producing = (data: Record<string, number>, gap?: number, now = RECORDED) =>
      houseEquipment(
        { ...settings, measurement: { ...settings.measurement, emr_max_gap_seconds: gap } },
        home,
        false,
        appearance(),
        { now, measurements: { pv: { data } } },
      ).producing;
    expect(producing(pair)).toBe(true);
    expect(producing(pair, 300)).toBe(true);
    expect(producing(pair, 299)).toBe(false);
    expect(producing(pair, undefined, RECORDED + 900_000)).toBe(false);
    expect(producing({ ...pair, "2026-09-16T08:18:00Z": 0 })).toBe(false);
    expect(producing({ ...pair, "2026-09-16T08:19:00Z": 3, "2026-09-16T08:21:00Z": 4 })).toBe(
      false,
    );
  });

  it("does not claim idle when the other battery channel stopped reporting", () => {
    const home = example();
    const settings = { devices: { batteries: { bat: {} } } };
    const measurements = {
      "bat-charge-power-w": { data: { "2026-09-16T08:18:00Z": 0 } },
      "bat-discharge-power-w": { data: { "2026-09-16T08:02:00Z": 2500 } },
    };
    expect(
      houseEquipment(settings, home, false, appearance(), { ...meters, measurements }),
    ).toMatchObject({ batteryPower: null, batteryState: "unknown" });
  });

  it("prefers current signed battery power to an earlier meter sample, even at zero", () => {
    const settings = { devices: { batteries: { bat1: {} } } };
    const live = {
      ...meters,
      measurements: { "bat1-charge-power-w": { data: { "2026-09-16T08:18:00Z": 1800 } } },
    };
    function state(watts: number) {
      return houseEquipment(settings, example(undefined, watts), false, appearance(), live)
        .batteryState;
    }
    expect(state(-1230)).toBe("discharging");
    expect(state(0)).toBe("idle");
    expect(state(860)).toBe("charging");
  });

  it("keeps measured battery direction distinct from idle, missing and opposing power", () => {
    const home = example();
    const settings = { devices: { batteries: { a: {}, b: {} } } };
    const recent = (watts: number) => ({ data: { "2026-09-16T08:18:00Z": watts } });
    function reading(input: Record<string, ReturnType<typeof recent>>, offline = false) {
      return houseEquipment(settings, home, offline, appearance(), {
        ...meters,
        measurements: input,
      });
    }
    const idle = { "a-charge-power-w": recent(0), "b-discharge-power-w": recent(0) };
    const discharge = { "b-discharge-power-w": recent(800) };
    const mixed = { ...discharge, "a-charge-power-w": recent(800) };
    expect(reading(idle)).toMatchObject({ batteryState: "idle", batteryPower: 0 });
    expect(reading({ ...idle, ...discharge })).toMatchObject({
      batteryState: "discharging",
      batteryPower: -0.8,
    });
    expect(reading(mixed)).toMatchObject({ batteryState: "mixed", batteryPower: 0 });
    for (const gear of [reading(discharge), reading(mixed, true), reading({})]) {
      expect(gear).toMatchObject({ batteryState: "unknown", batteryPower: null });
    }
  });

  it("keeps the plug and LED consistent for each vehicle state", () => {
    for (const state of ["parked", "connected", "charging", "discharging"] as const) {
      const plan = layout({
        solar: false,
        vehicle: true,
        cars: [
          { ...parkedCar("a", 0), state: "parked" },
          { ...parkedCar("b", 1), state },
        ],
      });
      expect(chargePort(plan, 0)).toMatchObject({ state: "parked", plugged: false, active: false });
      expect(chargePort(plan, 1)).toMatchObject({
        state,
        plugged: state !== "parked",
        active: state === "charging" || state === "discharging",
      });
    }
  });

  it("uses each vehicle's signed power and never connects an idle or stale car on a guess", () => {
    const settings = {
      devices: { electric_vehicles: { ev1: {}, ev2: {} }, batteries: { bat: {} } },
    };
    const readings = {
      ...meters,
      measurements: {
        "ev2-discharge-power-w": { data: { "2026-09-16T08:18:00Z": 1800 } },
        "bat-charge-power-w": { data: { "2026-09-16T08:18:00Z": 2800 } },
      },
    };
    const current = houseEquipment(settings, example(), false, appearance(), readings);
    expect(current).toMatchObject({
      batteryState: "charging",
      batteryPower: 2.8,
      vehiclePower: { ev1: 2.74, ev2: -1.8 },
      cars: [
        { vehicle_id: "ev1", state: "charging" },
        { vehicle_id: "ev2", state: "discharging" },
      ],
    });
    for (const offline of [false, true]) {
      const idle = houseEquipment(settings, example(), offline, appearance(), {
        ...readings,
        now: offline ? RECORDED : RECORDED + 1_200_000,
      });
      expect(idle.vehiclePower).toEqual({ ev1: null, ev2: null });
      expect(idle.batteryState).toBe("unknown");
      expect(idle.batteryPower).toBeNull();
      expect(idle.cars.every((car) => car.state === "parked")).toBe(true);
    }
    const zero = houseEquipment(settings, example(), false, appearance(), {
      ...meters,
      measurements: {
        "ev2-charge-power-w": { data: { "2026-09-16T08:17:00Z": 5000, "2026-09-16T08:18:00Z": 0 } },
      },
    });
    expect(zero.vehiclePower.ev2).toBe(0);
    expect(zero.cars[1].state).toBe("parked");
  });

  it("preserves the saved vehicle choices while using four distinct body profiles", () => {
    const expected = [
      ["hatchback", "id3", 2.77],
      ["sedan", "ioniq6", 2.95],
      ["estate", "i5", 2.995],
      ["suv", "modelY", 2.89],
    ] as const;
    for (const [body, fascia, wheelbase] of expected) {
      const car = { vehicle_id: "car", body, paint: "#283F52" };
      expect(appearance({ eosdash: { home: { cars: [car] } } }).cars).toEqual([car]);
      const p = profile(body);
      expect(p.fascia).toBe(fascia);
      expect(p.axles[1] - p.axles[0]).toBeCloseTo(wheelbase);
      expect(p.half * 2).toBe(vehicles[body].length);
      expect(p.axles[0] - p.arch).toBeGreaterThan(-p.half);
      expect(p.axles[1] + p.arch).toBeLessThan(p.half);
    }
  });

  it("fits two stalls and all three solar layouts to each silhouette", () => {
    for (const shape of shapes) {
      const design = { ...appearance(), shape };
      const view = { solar: true, vehicle: true, design };
      const single = layout(view);
      expect(single).toMatchObject({ roofSolar: true, balconyPanels: 0 });
      const both = layout({
        ...view,
        cars: ["A", "B"].map((id, i) => ({ ...parkedCar(id, i), state: "parked" })),
        design: { ...design, solar_layout: "both", balcony_panels: 4 },
      });
      expect(both).toMatchObject({ roofSolar: true, balconyPanels: 4 });
      expect(both.width).toBeGreaterThan(single.width);
      for (const vehicle of Object.values(vehicles)) {
        expect(both.stalls[1] - both.stalls[0] - vehicle.width).toBeGreaterThan(1.2);
        expect(both.halfZ - both.carZ - vehicle.length / 2).toBeGreaterThan(1.8);
        expect(both.carZ - vehicle.length / 2).toBeGreaterThan(2.7);
      }
      for (const garage of [false, true]) {
        const lot = layout({ ...view, design: { ...design, garage } });
        expect(lot.serviceX - lot.left).toBeGreaterThan(2);
        expect(lot.serviceZ - lot.pumpZ).toBeGreaterThan(3);
        expect(lot.halfX - lot.pumpX).toBeGreaterThan(1.2);
        for (const entry of lot.entries) expect(entry + lot.walkWidth / 2).toBeLessThan(lot.left);
      }
      expect(layout({ ...view, design: { ...design, solar_layout: "balcony" } })).toMatchObject({
        roofSolar: false,
        balconyPanels: 2,
      });
      expect(layout({ ...view, solar: false, vehicle: false })).toMatchObject({
        roofSolar: false,
        balconyPanels: 0,
        cars: [],
      });
    }
  });
});

describe("daylight at the house", () => {
  const site = { general: { latitude: 52, longitude: 0 } };
  const noon = epoch("2026-06-21T12:00:00Z")!;
  it("changes seasons at local midnight and reverses the calendar south of the equator", () => {
    for (const [month, north, south] of [
      ["03", "spring", "autumn"],
      ["06", "summer", "winter"],
      ["09", "autumn", "spring"],
      ["12", "winter", "summer"],
    ]) {
      const instant = epoch("2026-" + month + "-01T00:00:00Z")!;
      const northern = daylight(site, instant, "UTC", "S", false);
      expect(northern.season).toBe(north);
      expect(daylight({ general: { latitude: -37 } }, instant, "UTC", "S", false).season).toBe(
        south,
      );
      expect(daylight({}, instant, "America/New_York", "S", false).season).not.toBe(north);
      const plan = layout({ lighting: northern, vehicle: false, solar: false });
      expect(plan.season).toBe(north);
      expect(snowCover(plan.weather)).toBe(0);
    }
    const beforeMarch = epoch("2026-02-28T23:00:00Z")!;
    expect(daylight({}, beforeMarch, "Europe/Berlin", "S", false).season).toBe("spring");
  });
  it("places the summer sun above the winter sun and rotates with the entrance", () => {
    const sun = solarPosition(noon, 52, 0);
    expect(Math.abs(sun.azimuth - 180)).toBeLessThan(1);
    expect(sun.altitude).toBeCloseTo(61.45, 0);
    expect(solarPosition(epoch("2026-12-21T12:00:00Z")!, 52, 0).altitude).toBeCloseTo(14.55, 0);
    const south = daylight(site, noon, "Europe/London", "S", true);
    expect(south.night).toBe(false);
    expect(south.lamps).toEqual([0, 0, 0]);
    expect(south.sun[2]).toBeGreaterThan(0);
    expect(daylight(site, noon, "UTC", "N", true).sun[2]).toBeCloseTo(-south.sun[2]);
    expect(daylight(site, noon, "UTC", "E", true).sun[0]).toBeCloseTo(-south.sun[2]);
  });
  it("uses the forecast without coordinates and dims lamps in local time", () => {
    const time = epoch("2026-12-24T21:00:00Z")!;
    expect(daylight({}, noon, "UTC", "NW", undefined).night).toBe(false);
    expect(daylight({}, time, "UTC", "NW", undefined).night).toBe(true);
    expect(daylight({}, time, "UTC", "NW", false).night).toBe(false);
    expect(daylight({}, time, "UTC", "NW", true).lamps).toEqual([1, 1, 1]);
    expect(daylight({}, time, "Asia/Dubai", "NW", true).lamps).toEqual([0.32, 0, 0]);
    const twilight = daylight(site, epoch("2026-03-20T18:00:00Z")!, "UTC", "S", false);
    expect(twilight.day).toBeGreaterThan(0);
    expect(twilight.day).toBeLessThan(1);
    expect(twilight.lamps[0]).toBeGreaterThan(twilight.lamps[1]);
    expect(twilight.lamps[1]).toBeGreaterThan(twilight.lamps[2]);
  });
});
