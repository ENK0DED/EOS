import type { Series } from "@/api";
import { counterGapMs, counterPower, measurementAgeSeconds, sumReadings } from "./measured";
import { configuredDevices, solarConfigured, heatKey, storageKeys, planeKeys } from "./devices";
import type { Home } from "./types";
import { at, finite, list, record, text, texts, seriesPoints } from "./wire";

export const shapes = [
  "row",
  "bungalow",
  "house",
  "villa",
  "apartment",
  "cabin",
  "castle",
] as const;
export type Shape = (typeof shapes)[number];
export const directions = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"] as const;
export const bodies = ["hatchback", "sedan", "estate", "suv"] as const;
export const layouts = ["roof", "balcony", "both"] as const;
export const equipment = ["solar", "battery", "inverter", "heat", "vehicle"] as const;
export const modes = ["animated", "static", "svg"] as const;
export type RenderMode = (typeof modes)[number];
export type Equipment = (typeof equipment)[number];
export type Car = { vehicle_id: string; body: (typeof bodies)[number]; paint: string };
export type VehicleState = "parked" | "connected" | "charging" | "discharging";
export type ParkedCar = Car & { state: VehicleState };
export const batteryStates = ["charging", "discharging", "idle", "mixed", "unknown"] as const;
export type BatteryState = (typeof batteryStates)[number];
export type Appearance = {
  shape: Shape;
  facing: (typeof directions)[number];
  garage: boolean;
  solar_layout: (typeof layouts)[number];
  balcony_panels: number;
  hidden_equipment: Equipment[];
  cars: Car[];
};

export function findChoice<T extends string>(options: readonly T[], value: unknown): T | undefined {
  return options.find((item) => item === value);
}

export const paintColors = [
  "#347AC8",
  "#D7403C",
  "#F1F1E9",
  "#323940",
  "#94A5AF",
  "#12756C",
  "#E19A37",
  "#723F78",
];

export function validPaint(value: unknown): value is string {
  return typeof value === "string" && /^#[0-9a-f]{6}$/i.test(value);
}

export function parkedCar(id: string, index: number): Car {
  return { vehicle_id: id, body: "hatchback", paint: paintColors[index % paintColors.length] };
}

export function appearance(config?: unknown): Appearance {
  const saved = record(at(config, "eosdash", "home"));
  const hidden = texts(saved?.hidden_equipment);
  const cars: Car[] = [];
  for (const entry of list(saved?.cars)) {
    const car = record(entry),
      id = text(car?.vehicle_id),
      paint = text(car?.paint);
    if (!id || cars.some((c) => c.vehicle_id === id)) continue;
    cars.push({
      vehicle_id: id,
      body: findChoice(bodies, car?.body) ?? "hatchback",
      paint: validPaint(paint) ? paint : paintColors[0],
    });
    if (cars.length === 2) break;
  }
  return {
    shape: findChoice(shapes, saved?.shape) ?? "house",
    garage: saved?.garage !== false,
    facing: findChoice(directions, saved?.facing) ?? "S",
    solar_layout: findChoice(layouts, saved?.solar_layout) ?? "roof",
    balcony_panels: Math.min(4, Math.max(1, Math.round(finite(saved?.balcony_panels) ?? 2))),
    hidden_equipment: equipment.filter((k) => hidden.includes(k)),
    cars,
  };
}

/** An independent inverter remains visible if a former balcony array is removed. */
export function externalInverter(solar: boolean, design: Appearance) {
  return !solar || design.solar_layout !== "balcony";
}

export function installed(config: unknown, design = appearance(config)) {
  const devices = configuredDevices(record(config));
  const solar = solarConfigured(record(config));
  const heaters = devices.filter((d) => d.kind === "heat" && d.settings.enabled === true);
  const vehicles = devices.filter((d) => d.kind === "vehicle").map((d) => d.id);
  const available = {
    vehicles,
    devices,
    heaters,
    solar,
    battery: devices.some((d) => d.kind === "battery"),
    inverter: externalInverter(solar, design) && devices.some((d) => d.kind === "inverter"),
    heat: heaters.length > 0,
    vehicle: vehicles.length > 0,
  };
  const shown = (kind: Equipment) => available[kind] && !design.hidden_equipment.includes(kind);
  return { ...available, shown };
}

export function selectedCars(ids: string[], saved: Car[]) {
  const chosen = saved.filter((car) => ids.includes(car.vehicle_id));
  if (chosen.length) return chosen;
  return ids.slice(0, 2).map(parkedCar);
}

interface LiveMeters {
  now: number;
  measurements: Readonly<Record<string, Series>>;
}

/** The one battery symbol represents all packs. Never report a partial total as idle. */
function batteryStatus(readings: (number | null)[]): {
  batteryState: BatteryState;
  batteryPower: number | null;
} {
  const total = sumReadings(readings);
  if (!total || total.partial) return { batteryState: "unknown", batteryPower: null };
  const charging = readings.some((kw) => kw !== null && kw > 0);
  const discharging = readings.some((kw) => kw !== null && kw < 0);
  const batteryState =
    charging && discharging
      ? "mixed"
      : charging
        ? "charging"
        : discharging
          ? "discharging"
          : "idle";
  return { batteryState, batteryPower: total.value };
}

export function houseEquipment(
  config: unknown,
  home: Home,
  offline: boolean,
  design: Appearance,
  live: LiveMeters,
) {
  const present = installed(config, design);
  const { shown } = present;
  const maxAge = measurementAgeSeconds(config) * 1000;
  // Keep older samples for counter intervals, but ignore observations from the future.
  function observations(key: string) {
    return seriesPoints(live.measurements[key]).filter((p) => p.at <= live.now);
  }
  const fresh = (at: number) => live.now - at <= maxAge;
  // A positive slot average can outlast a charging session. Prefer the
  // latest fresh reading, including a measured zero.
  function latest(key: string | null) {
    const point = key === null ? undefined : observations(key).at(-1);
    return point && fresh(point.at) ? point.value : null;
  }
  function power(id: string) {
    if (offline) return null;
    const reading = home.devices.find((d) => d.id === id && d.configured)?.reading;
    if (reading?.powerFresh && reading.at !== null && live.now - reading.at <= maxAge)
      return reading.power;
    const device = present.devices.find((d) => d.id === id);
    if (!device) return null;
    if (device.kind === "heat") {
      const key = heatKey(device);
      const watts = latest(key);
      return watts == null ? null : watts / 1000;
    }
    const keys = storageKeys(device);
    const charge = observations(keys.charge).at(-1);
    const discharge = observations(keys.discharge).at(-1);
    // Single-channel meters are valid. Once a battery reports both directions,
    // a stale half of the pair makes the net reading unknown.
    if (
      device.kind === "battery" &&
      ((charge && !fresh(charge.at)) || (discharge && !fresh(discharge.at)))
    )
      return null;
    const incoming = charge && fresh(charge.at) ? charge.value : null;
    const outgoing = discharge && fresh(discharge.at) ? discharge.value : null;
    if (incoming === null && outgoing === null) return null;
    return ((incoming ?? 0) - (outgoing ?? 0)) / 1000;
  }
  function generating() {
    if (offline || !shown("inverter")) return false;
    if (planeKeys(record(config)).some((key) => (latest(key) ?? 0) > 0)) return true;
    const gap = counterGapMs(config);
    return texts(at(config, "measurement", "pv_production_emr_keys")).some((key) => {
      // Only the interval end must be fresh. The configured counter gap
      // bounds the previous sample, even at the normal five-minute cadence.
      const pair = observations(key).slice(-2);
      return (
        pair.length === 2 &&
        fresh(pair[1].at) &&
        (counterPower(pair, pair[0].at, pair[1].at, gap) ?? 0) > 0
      );
    });
  }
  const slot = offline ? null : home.current;
  const heat = shown("heat") ? present.heaters : [];
  function heating(kind: "heat_pump" | "electric_room") {
    const readings = heat
      .filter((h) => (h.settings.kind ?? "electric_room") === kind)
      .map((h) => power(h.id));
    const total = sumReadings(readings);
    return {
      installed: readings.length > 0,
      active: readings.some((kw) => (kw ?? 0) > 0),
      power: total && !total.partial ? total.value : null,
    };
  }
  const pump = heating("heat_pump");
  const radiator = heating("electric_room");
  const vehicles = shown("vehicle") ? selectedCars(present.vehicles, design.cars) : [];
  const vehiclePower = Object.fromEntries(
    vehicles.map(({ vehicle_id }) => [vehicle_id, power(vehicle_id)]),
  );
  const cars = vehicles.map((car): ParkedCar => {
    const kw = vehiclePower[car.vehicle_id] ?? 0;
    return { ...car, state: kw > 0 ? "charging" : kw < 0 ? "discharging" : "parked" };
  });
  const batteries = shown("battery") ? present.devices.filter((d) => d.kind === "battery") : [];
  return {
    solar: shown("solar"),
    vehicle: cars.length > 0,
    cars,
    vehiclePower,
    battery: batteries.length > 0,
    ...batteryStatus(batteries.map((d) => power(d.id))),
    soc: slot?.sources.soc === "measured" ? slot.soc : null,
    inverter: shown("inverter"),
    producing: generating(),
    pump: pump.installed,
    fan: pump.active,
    radiator: radiator.installed,
    heatPower: { pump: pump.power, radiator: radiator.power },
  };
}
