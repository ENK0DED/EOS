/**
 * Derive the model of the home from the answers of the server.
 *
 * Sources and their units (verified against `src/akkudoktoreos/optimization/solution.py` and the
 * recordings of the reference server):
 *
 * - The solution table (`OptimizationSolution.solution`) holds per slot energies in Wh:
 *   `load_energy_wh` (base load, appliances, vehicles, heat and AC grid charging of batteries),
 *   `grid_consumption_energy_wh` and `grid_feedin_energy_wh` (both positive), `losses_energy_wh`,
 *   money in `costs_amt` and `revenue_amt`, per storage `<id>_soc_factor` (0…1 at the START of
 *   the slot), per vehicle and appliance `<id>_energy_wh`, and per device one-hot columns
 *   `<id>_<mode>_op_mode` with `<id>_<mode>_op_factor`.
 * - The prediction table holds `pvforecast_ac_energy_wh` and `loadforecast_energy_wh` [Wh per
 *   whole slot], `elec_price_amt_kwh` and `feed_in_tariff_amt_kwh` [money/kWh], and per heat
 *   source `<id>_planned_heat_w`, `<id>_planned_electric_w` [W] and `<id>_room_temperature_c`.
 * - The first slot of an OHMRAKEL42 solution starts before the run: its solution energies cover
 *   only the rest of the slot (`first_slot_fraction` of the report), the forecasts the whole slot.
 *   Powers divide each energy by the time it covers.
 * - Prediction series (`/v1/prediction/series`): `pvforecast_ac_power` and
 *   `loadforecast_power_w` [W], `elecprice_marketprice_wh` and `feed_in_tariff_wh` [money/Wh].
 */
import { Array as Arr, Number as Num, Order } from "effect";
import {
  configuredDevices,
  deviceLinks,
  heatKey,
  planeKeys,
  solarConfigured,
  storageKeys,
  storageLimits,
  configuredCapacityWh,
  type Configured,
} from "./devices";
import { counterPower, readStatus, sampleAt, sampleMean, sumPresent } from "./measured";
import { applianceModes, batteryModes, modeCode } from "./modes";
import { alignStart, windows } from "./time";
import type {
  Device,
  DeviceKind,
  Entry,
  Home,
  Notice,
  Provenance,
  Quantity,
  Reading,
  Slot,
  Temperature,
} from "./types";
import {
  at,
  epoch,
  finite,
  frameRows,
  list,
  record,
  seriesPoints,
  text,
  texts,
  type Point,
  type Row,
  type Wire,
} from "./wire";

/** The answers the model is derived from. All wire values are read structurally. */
export interface DeriveInput {
  /** `GET /v1/config`. */
  readonly config: unknown;
  /** `GET /v1/energy-management/plan`. */
  readonly plan: unknown;
  /** `GET /v1/energy-management/optimization/solution`. */
  readonly solution: unknown;
  /** `GET /v1/energy-management/thermal-plan`: a list of `ThermalPlan`. */
  readonly thermal: unknown;
  /** Now [epoch ms]. */
  readonly now: number;
  /** `GET /v1/resource/status` by resource id. */
  readonly statuses: Readonly<Record<string, unknown>>;
  /** `GET /v1/measurement/series` by key. */
  readonly measurements: Readonly<Record<string, unknown>>;
  /** `GET /v1/prediction/series` by key. */
  readonly predictions: Readonly<Record<string, unknown>>;
  /** `GET /v1/energy-management/optimization/solution/OHMRAKEL42`: warnings, limits, slots. */
  readonly report?: unknown;
}

const HOUR = 3_600_000;
/** Below this change of stored energy [Wh] a battery counts as idle. */
const IDLE_WH = 1e-6;

/** Prediction keys the forecast uses, in the order of preference per quantity. */
export const predictionKeys = {
  solar: ["pvforecast_ac_power"],
  load: ["loadforecast_power_w", "loadakkudoktor_mean_power_w"],
  price: ["elecprice_marketprice_wh"],
  tariff: ["feed_in_tariff_wh"],
  weather: ["weather_temp_air", "weather_total_clouds", "weather_ghi"],
  fees: [
    "elecfee_consumption_amt_wh",
    "elecfee_consumption_percent_amt",
    "elecfee_feedin_amt_wh",
    "elecfee_feedin_percent_amt",
  ],
} as const;

const kw = (wh: number | null, hours: number): number | null =>
  wh === null || !(hours > 0) ? null : wh / hours / 1000;

const sum = (values: ReadonlyArray<number | null>): number => Num.sumAll(values.map((v) => v ?? 0));

/** Weighted mean of states of charge [factor], weights the capacities when all are known. */
function combinedSoc(
  socs: ReadonlyArray<number | null>,
  capacities: ReadonlyArray<number | null>,
): number | null {
  if (!socs.length || socs.some((soc) => soc === null)) return null;
  const values = socs as readonly number[];
  if (capacities.every((capacity): capacity is number => capacity !== null && capacity > 0)) {
    const total = Num.sumAll(capacities as readonly number[]);
    return Num.sumAll(values.map((soc, index) => soc * capacities[index]!)) / total;
  }
  return Num.sumAll(values) / values.length;
}

/** The mode of a device in a solution row from its one-hot columns. */
function rowMode(
  cells: Wire,
  id: string,
  modes: readonly string[],
): { mode: string; factor: number | null } | null {
  for (const mode of modes) {
    if (finite(cells[`${id}_${mode.toLowerCase()}_op_mode`]) === 1) {
      return { mode, factor: finite(cells[`${id}_${mode.toLowerCase()}_op_factor`]) };
    }
  }
  // A mode the enumeration does not know yet.
  for (const [key, value] of Object.entries(cells)) {
    if (value === 1 && key.startsWith(`${id}_`) && key.endsWith("_op_mode")) {
      const mode = key.slice(id.length + 1, -"_op_mode".length);
      return { mode: mode.toUpperCase(), factor: finite(cells[`${id}_${mode}_op_factor`]) };
    }
  }
  return null;
}

/** Devices named in the solution or report, with the kind their columns imply. */
function plannedKinds(
  rows: readonly Row[],
  predictionRows: readonly Row[],
  report: Wire | null,
  plan: Wire | null,
): ReadonlyMap<string, DeviceKind> {
  const kinds = new Map<string, DeviceKind>();
  const add = (id: string, kind: DeviceKind) => {
    if (!kinds.has(id)) kinds.set(id, kind);
  };
  for (const id of texts(report?.["battery_ids"])) add(id, "battery");
  for (const id of texts(report?.["vehicle_ids"])) add(id, "vehicle");
  for (const id of texts(report?.["appliance_ids"])) add(id, "appliance");
  for (const id of texts(report?.["thermal_ids"])) add(id, "heat");
  const first = rows[0]?.cells;
  if (first) {
    for (const key of Object.keys(first)) {
      if (key.endsWith("_soc_factor")) {
        const id = key.slice(0, -"_soc_factor".length);
        add(id, `${id}_energy_wh` in first ? "vehicle" : "battery");
      } else if (key.endsWith("_run_op_mode")) {
        add(key.slice(0, -"_run_op_mode".length), "appliance");
      }
    }
  }
  const prediction = predictionRows[0]?.cells;
  if (prediction) {
    for (const key of Object.keys(prediction)) {
      if (key.endsWith("_planned_heat_w")) add(key.slice(0, -"_planned_heat_w".length), "heat");
    }
  }
  for (const item of list(plan?.["instructions"])) {
    const id = text(at(item, "resource_id"));
    const type = text(at(item, "type")) ?? "";
    if (id) add(id, type.startsWith("FRBC") ? "battery" : "appliance");
  }
  return kinds;
}

/** One interval of the thermal plan of a heat source. */
interface ThermalInterval {
  readonly start: number;
  readonly end: number;
  readonly temperature: Temperature;
}

/** Thermal plans by heat source id: the id before `@` of `plan_id`, else by zone. */
function thermalBySource(
  thermal: unknown,
  heatDevices: readonly Configured[],
): ReadonlyMap<string, readonly ThermalInterval[]> {
  const result = new Map<string, readonly ThermalInterval[]>();
  for (const item of list(thermal)) {
    const plan = record(item);
    if (!plan) continue;
    const zone = text(plan["zone_id"]);
    const named = text(plan["plan_id"])?.split("@")[0] ?? null;
    const source =
      heatDevices.find((device) => device.id === named)?.id ??
      heatDevices.find((device) => zone !== null && deviceLinks(device).includes(zone))?.id ??
      named ??
      zone;
    if (!source) continue;
    const intervals = list(plan["intervals"]).flatMap((value): ThermalInterval[] => {
      const interval = record(value);
      const start = epoch(interval?.["start_datetime"]);
      const end = epoch(interval?.["end_datetime"]);
      const low = finite(interval?.["min_temperature_c"]);
      const target = finite(interval?.["target_temperature_c"]);
      const high = finite(interval?.["max_temperature_c"]);
      if (start === null || end === null || low === null || target === null || high === null) {
        return [];
      }
      const allowed = interval?.["heating_allowed"] !== false;
      return [{ start, end, temperature: { low, target, high, allowed } }];
    });
    result.set(source, [...(result.get(source) ?? []), ...intervals]);
  }
  return result;
}

const blankEntry = {
  factor: null,
  soc: null,
  power: null,
  heat: null,
  energy: null,
  room: null,
  temperature: null,
} as const;

/** Entries of plan instructions: each lasts until the next instruction of its resource. */
function instructionEntries(
  plan: Wire | null,
  id: string,
  kind: DeviceKind,
  interval: number,
): readonly Entry[] {
  const items = list(plan?.["instructions"]).flatMap((value) => {
    const item = record(value);
    const start = epoch(item?.["execution_time"]);
    if (!item || start === null || text(item["resource_id"]) !== id) return [];
    const type = text(item["type"]) ?? "";
    const mode =
      text(item["operation_mode_id"]) ??
      (type.startsWith("PPBC")
        ? type
            .replace(/Instruction$/, "")
            .replace(/^PPBC/, "PPBC_")
            .toUpperCase()
        : type.startsWith("PEBC")
          ? "PEBC_ENVELOPE"
          : type.toUpperCase() || "UNKNOWN");
    return [{ start, mode, factor: finite(item["operation_mode_factor"]) }];
  });
  const sorted = Arr.sort(
    items,
    Order.mapInput(Order.Number, (item: { start: number }) => item.start),
  );
  const until = epoch(plan?.["valid_until"]);
  return sorted.map((item, index) => {
    const next = sorted.slice(index + 1).find((later) => later.start > item.start);
    const end =
      next?.start ?? (until !== null && until > item.start ? until : item.start + interval);
    return {
      ...blankEntry,
      start: item.start,
      end,
      mode: item.mode,
      code: modeCode(kind, item.mode),
      factor: item.factor,
    };
  });
}

const heatingWarnings = new Set([
  "thermal_not_planned",
  "thermal_heat_plan_failed",
  "presence_missing",
  "presence_stale",
  "presence_insufficient_history",
]);

/** Group planning warnings by the devices they name. */
function notices(report: Wire | null): readonly Notice[] {
  return list(report?.["warnings"]).flatMap((value) => {
    const item = record(value);
    const code = text(item?.["code"]);
    return code
      ? [{ code, message: text(item?.["message"]) ?? "", devices: texts(item?.["devices"]) }]
      : [];
  });
}

/** Derive the model of the home. Pure: the same input gives the same model. */
export function deriveHome(input: DeriveInput): Home {
  const { now } = input;
  const config = record(input.config);
  const plan = record(input.plan);
  const solution = record(input.solution);
  const report = record(input.report);
  const zone =
    text(at(config, "general", "timezone")) ??
    text(at(config, "general", "timezone_override")) ??
    "UTC";

  const rows = frameRows(solution?.["solution"]);
  const predictionRows = frameRows(solution?.["prediction"]);
  const predictionAt = new Map(predictionRows.map((row) => [row.at, row.cells]));
  const spacing = rows.length > 1 ? rows[1]!.at - rows[0]!.at : null;
  const interval =
    (finite(report?.["interval_seconds"]) ?? 0) * 1000 ||
    (spacing !== null && spacing > 0 ? spacing : 0) ||
    (finite(at(config, "optimization", "interval_sec")) ?? 0) * 1000 ||
    HOUR;
  const maxAge = Math.max(
    (finite(at(config, "optimization", "measurement_max_age_seconds")) ?? 300) * 1000,
    60_000,
  );
  const maxGap = (finite(at(config, "measurement", "emr_max_gap_seconds")) ?? 10800) * 1000;

  // Devices: the configuration first, then devices only the plan or solution names.
  const configured = configuredDevices(config);
  const kinds = plannedKinds(rows, predictionRows, report, plan);
  const all: Configured[] = [...configured];
  for (const [id, kind] of kinds) {
    if (!all.some((device) => device.id === id)) all.push({ id, kind, settings: {} });
  }
  const isConfigured = new Set(configured.map((device) => device.id));
  const ofKind = (kind: DeviceKind) => all.filter((device) => device.kind === kind);
  const batteries = ofKind("battery");
  const vehicles = ofKind("vehicle");
  const appliances = ofKind("appliance");
  const heaters = ofKind("heat");
  const limitsOf = (device: Configured) =>
    storageLimits(
      isConfigured.has(device.id) ? device.settings : null,
      record(at(report, "storage_limits", device.id)),
    );
  const capacityWh = (device: Configured): number | null => {
    const reported = finite(at(report, "storage_limits", device.id, "capacity_wh"));
    return reported ?? configuredCapacityWh(device.settings);
  };
  const batteryCapacities = batteries.map(capacityWh);

  // The share of the first slot after the run.
  const observation =
    epoch(report?.["observation_datetime"]) ??
    (text(solution?.["id"])?.includes("ohmrakel42") ? epoch(solution?.["generated_at"]) : null);
  const fractionOf = (index: number, start: number, end: number): number => {
    if (index !== 0) return 1;
    const reported = finite(report?.["first_slot_fraction"]);
    if (reported !== null && reported > 0 && reported <= 1) return reported;
    if (observation !== null && observation > start && observation < end) {
      return (end - observation) / (end - start);
    }
    return 1;
  };

  // Planned slots and per-device entries of the solution.
  interface Planned {
    readonly slot: Slot;
    readonly hours: number;
    readonly row: Wire;
    readonly next: Wire | null;
    readonly prediction: Wire | null;
  }
  const planned: Planned[] = rows.map((row, index) => {
    const start = row.at;
    const end = rows[index + 1]?.at ?? start + interval;
    const fraction = fractionOf(index, start, end);
    const full = (end - start) / HOUR;
    const hours = full * fraction;
    const cells = row.cells;
    const prediction = predictionAt.get(start) ?? null;
    const next = rows[index + 1]?.cells ?? null;
    const pvWh =
      finite(prediction?.["pvforecast_ac_energy_wh"]) ?? finite(prediction?.["pv_energy_wh"]);
    const baseWh = finite(prediction?.["loadforecast_energy_wh"]);
    const importWh = finite(cells["grid_consumption_energy_wh"]);
    const exportWh = finite(cells["grid_feedin_energy_wh"]);
    const gridWh =
      importWh !== null || exportWh !== null
        ? (importWh ?? 0) - (exportWh ?? 0)
        : finite(cells["grid_energy_wh"]);
    const vehicleWh = vehicles.map((device) => finite(cells[`${device.id}_energy_wh`]));
    const applianceWh = appliances.map((device) => finite(cells[`${device.id}_energy_wh`]));
    const heatW = heaters.map((device) => finite(prediction?.[`${device.id}_planned_electric_w`]));
    const heatWh = sum(heatW) * hours;
    const totalWh = finite(cells["load_energy_wh"]);
    const loadWh =
      baseWh !== null
        ? baseWh * fraction + sum(applianceWh)
        : totalWh !== null
          ? totalWh - sum(vehicleWh) - heatWh
          : null;
    const socs = batteries.map((device) => finite(cells[`${device.id}_soc_factor`]));
    const nextSocs = batteries.map((device) => finite(next?.[`${device.id}_soc_factor`]));
    const stored =
      next &&
      socs.every((v) => v !== null) &&
      nextSocs.every((v) => v !== null) &&
      batteryCapacities.every((v) => v !== null)
        ? sum(socs.map((soc, i) => (nextSocs[i]! - soc!) * batteryCapacities[i]!))
        : null;
    let batteryWh: number | null = null;
    if (batteries.length) {
      if (pvWh !== null && baseWh !== null && gridWh !== null) {
        // AC side: what the batteries take or give in the balance of the house.
        batteryWh =
          stored !== null && Math.abs(stored) < IDLE_WH
            ? 0
            : pvWh * fraction + gridWh - (loadWh ?? 0) - sum(vehicleWh) - heatWh;
      } else {
        batteryWh = stored;
      }
    }
    const soc = combinedSoc(socs, batteryCapacities);
    const values = {
      solar: kw(pvWh, full),
      load: kw(loadWh, hours),
      grid: kw(gridWh, hours),
      battery: kw(batteryWh, hours),
      vehicle:
        vehicles.length && vehicleWh.some((v) => v !== null) ? kw(sum(vehicleWh), hours) : null,
      heat: heatW.some((v) => v !== null) ? sum(heatW) / 1000 : null,
      soc: soc === null ? null : soc * 100,
    };
    const sources: Partial<Record<Quantity, Provenance>> = {};
    for (const [key, value] of Object.entries(values) as [Quantity, number | null][]) {
      if (value !== null) sources[key] = key === "solar" ? "forecast" : "planned";
    }
    return {
      hours,
      row: cells,
      next,
      prediction,
      slot: {
        start,
        end,
        ...values,
        price: finite(prediction?.["elec_price_amt_kwh"]),
        tariff: finite(prediction?.["feed_in_tariff_amt_kwh"]),
        cost: finite(cells["costs_amt"]),
        revenue: finite(cells["revenue_amt"]),
        sources,
      },
    };
  });

  // Measured and forecast series.
  const measured = (key: string): readonly Point[] => seriesPoints(input.measurements[key]);
  const forecast = (keys: readonly string[]): readonly Point[] => {
    for (const key of keys) {
      const points = seriesPoints(input.predictions[key]);
      if (points.length) return points;
    }
    return [];
  };
  const emr = (name: string) => texts(at(config, "measurement", name)).map(measured);
  const meters = {
    solar: emr("pv_production_emr_keys"),
    load: emr("load_emr_keys"),
    imports: emr("grid_import_emr_keys"),
    exports: emr("grid_export_emr_keys"),
    planes: planeKeys(config).map(measured),
  };
  const storageSeries = (device: Configured) => {
    const keys = storageKeys(device);
    return {
      soc: measured(keys.soc),
      charge: measured(keys.charge),
      discharge: measured(keys.discharge),
    };
  };
  const batterySeries = batteries.map(storageSeries);
  const vehicleSeries = vehicles.map(storageSeries);
  const heatSeries = heaters.map((device) => {
    const key = heatKey(device);
    return key ? measured(key) : [];
  });
  const series = {
    solar: forecast(predictionKeys.solar),
    load: forecast(predictionKeys.load),
    price: forecast(predictionKeys.price),
    tariff: forecast(predictionKeys.tariff),
  };

  const storagePower = (
    list: ReadonlyArray<ReturnType<typeof storageSeries>>,
    start: number,
    end: number,
  ): number | null =>
    sumPresent(
      list.map(({ charge, discharge }) => {
        const charging = sampleMean(charge, start, end);
        const discharging = sampleMean(discharge, start, end);
        return charging === null && discharging === null
          ? null
          : ((charging ?? 0) - (discharging ?? 0)) / 1000;
      }),
    );

  /** Measured mean values of a window. */
  const measure = (start: number, end: number): Partial<Record<Quantity, number>> => {
    const counters = (list: ReadonlyArray<readonly Point[]>) =>
      sumPresent(list.map((points) => counterPower(points, start, end, maxGap)));
    const planes = sumPresent(meters.planes.map((points) => sampleMean(points, start, end)));
    const imported = counters(meters.imports);
    const exported = counters(meters.exports);
    const socs = batterySeries.map(({ soc }) =>
      sampleAt(soc, start, end, Math.max(interval, maxAge)),
    );
    const soc = combinedSoc(socs, batteryCapacities);
    const values: Partial<Record<Quantity, number | null>> = {
      solar: counters(meters.solar) ?? (planes === null ? null : planes / 1000),
      load: counters(meters.load),
      grid:
        imported !== null
          ? imported - (exported ?? 0)
          : exported !== null && !meters.imports.length
            ? -exported
            : null,
      battery: storagePower(batterySeries, start, end),
      vehicle: storagePower(vehicleSeries, start, end),
      heat: sumPresent(heatSeries.map((points) => sampleMean(points, start, end))),
      soc: soc === null ? null : soc * 100,
    };
    const result: Partial<Record<Quantity, number>> = {};
    for (const [key, value] of Object.entries(values) as [Quantity, number | null][]) {
      if (value !== null) result[key] = key === "heat" ? value / 1000 : value;
    }
    return result;
  };

  const hold = Math.max(interval, HOUR);
  const forecastValue = (points: readonly Point[], start: number, end: number) =>
    sampleMean(points, start, end) ?? sampleAt(points, start, end, hold);

  /** A slot outside the solution: forecasts, overwritten by measurements in the past. */
  const unplannedSlot = (start: number, end: number): Slot | null => {
    const solar = forecastValue(series.solar, start, end);
    const load = forecastValue(series.load, start, end);
    const price = forecastValue(series.price, start, end);
    const tariff = forecastValue(series.tariff, start, end);
    const sources: Partial<Record<Quantity, Provenance>> = {};
    const values: Record<Quantity, number | null> = {
      solar: solar === null ? null : solar / 1000,
      load: load === null ? null : load / 1000,
      grid: null,
      battery: null,
      vehicle: null,
      heat: null,
      soc: null,
    };
    if (values.solar !== null) sources.solar = "forecast";
    if (values.load !== null) sources.load = "forecast";
    const slot: Slot = {
      start,
      end,
      ...values,
      price: price === null ? null : price * 1000,
      tariff: tariff === null ? null : tariff * 1000,
      cost: null,
      revenue: null,
      sources,
    };
    const result = end <= now ? withMeasured(slot) : slot;
    const empty =
      Object.keys(result.sources).length === 0 && result.price === null && result.tariff === null;
    return empty ? null : result;
  };

  /** The slot with its measured values in place of planned or forecast ones. */
  const withMeasured = (slot: Slot): Slot => {
    const values = measure(slot.start, slot.end);
    const keys = Object.keys(values) as Quantity[];
    if (!keys.length) return slot;
    const sources = { ...slot.sources };
    for (const key of keys) sources[key] = "measured";
    return { ...slot, ...values, sources };
  };

  // The time axis: measured history, the solution, forecasts after it.
  const plannedStart = planned[0]?.slot.start ?? null;
  const plannedEnd = planned.at(-1)?.slot.end ?? null;
  const times = [
    ...Object.values(meters).flat(),
    ...batterySeries.flatMap((item) => [item.soc, item.charge, item.discharge]),
    ...vehicleSeries.flatMap((item) => [item.charge, item.discharge]),
    ...heatSeries,
    ...Object.values(series),
  ].flatMap((points) => (points.length ? [points[0]!.at, points.at(-1)!.at] : []));
  const dataStart = times.length ? Math.min(...times) : now;
  // A provider may give hourly values for a 15-minute plan. Its last sample
  // covers the rest of that hour, just like every preceding sample.
  const forecastEnds = Object.values(series).flatMap((points) => {
    const last = points.at(-1),
      previous = points.at(-2);
    if (!last || !previous) return [];
    return [last.at + Math.min(hold, last.at - previous.at)];
  });
  const dataEnd = times.length ? Math.max(Math.max(...times) + interval, ...forecastEnds) : now;
  // Whole slots from the slot holding the first data; cut only at the edges of the solution.
  const clip = (from: number, to: number, cutStart: boolean) =>
    windows(from, to, interval, zone).flatMap(([start, end]) => {
      const s = cutStart ? Math.max(start, from) : start;
      const e = Math.min(end, to);
      return e > s ? [[s, e] as const] : [];
    });
  const before =
    plannedStart === null
      ? clip(dataStart, dataEnd, false)
      : clip(Math.min(dataStart, plannedStart), plannedStart, false);
  const after = plannedEnd === null ? [] : clip(plannedEnd, Math.max(dataEnd, plannedEnd), true);
  const slots: Slot[] = [
    ...before.flatMap(([start, end]) => unplannedSlot(start, end) ?? []),
    ...planned.map(({ slot }) => (slot.end <= now ? withMeasured(slot) : slot)),
    ...after.flatMap(([start, end]) => unplannedSlot(start, end) ?? []),
  ];

  // Readings of the resources now.
  const readings = new Map<string, Reading>();
  for (const device of all) {
    const status = input.statuses[device.id];
    if (status === undefined) continue;
    const reading = readStatus(status);
    const fresh = reading.at !== null && now - reading.at <= maxAge && reading.at - now <= 60_000;
    readings.set(device.id, {
      ...reading,
      code: reading.mode === null ? null : modeCode(device.kind, reading.mode),
      fresh: fresh && reading.power !== null,
    });
  }
  const statusPower = (devices: readonly Configured[]): number | null => {
    if (!devices.length) return null;
    const powers = devices.map((device) => {
      const reading = readings.get(device.id);
      return reading?.fresh ? reading.power : null;
    });
    return powers.every((power) => power !== null) ? sum(powers) : null;
  };

  // The current slot: resource status, then meter readings of the last interval, then the plan.
  const activeSlot = slots.find((slot) => slot.start <= now && now < slot.end) ?? null;
  let current: Slot | null = null;
  {
    const start = alignStart(now, interval, zone);
    const holding = activeSlot ?? {
      start,
      end: start + interval,
      solar: null,
      load: null,
      grid: null,
      battery: null,
      vehicle: null,
      heat: null,
      soc: null,
      price: null,
      tariff: null,
      cost: null,
      revenue: null,
      sources: {},
    };
    const recent = measure(now - interval, now);
    const values: Partial<Record<Quantity, number>> = { ...recent };
    const latestSoc = combinedSoc(
      batterySeries.map(({ soc }) => sampleAt(soc, now, now, Math.max(interval, maxAge))),
      batteryCapacities,
    );
    if (latestSoc !== null) values.soc = latestSoc * 100;
    else delete values.soc;
    const fromStatus: Partial<Record<Quantity, number | null>> = {
      battery: statusPower(batteries),
      vehicle: statusPower(vehicles),
      heat: statusPower(heaters),
    };
    for (const [key, value] of Object.entries(fromStatus) as [Quantity, number | null][]) {
      if (value !== null) values[key] = value;
    }
    const sources: Slot["sources"] = { ...holding.sources };
    for (const key of Object.keys(values) as Quantity[]) sources[key] = "measured";
    if (activeSlot || Object.keys(values).length) current = { ...holding, ...values, sources };
  }

  // Entries per device.
  const thermal = thermalBySource(input.thermal, heaters);
  const allNotices = notices(report);
  const entriesOf = (
    device: Configured,
  ): { origin: Device["origin"]; entries: readonly Entry[] } => {
    const { id, kind } = device;
    if (planned.length && kind !== "inverter") {
      const intervals = thermal.get(id) ?? [];
      const entries = planned.flatMap(({ slot, hours, row, next, prediction }): Entry[] => {
        const base = { ...blankEntry, start: slot.start, end: slot.end };
        if (kind === "battery" || kind === "vehicle") {
          const found = rowMode(row, id, batteryModes);
          const soc = finite(row[`${id}_soc_factor`]);
          if (!found && soc === null) return [];
          const capacity = capacityWh(device);
          const following = finite(next?.[`${id}_soc_factor`]);
          const energyWh =
            kind === "vehicle"
              ? finite(row[`${id}_energy_wh`])
              : soc !== null && following !== null && capacity !== null
                ? (following - soc) * capacity
                : null;
          const mode = found?.mode ?? "UNKNOWN";
          return [
            {
              ...base,
              mode,
              code: modeCode(kind, mode),
              factor: found?.factor ?? null,
              soc: soc === null ? null : soc * 100,
              power: kw(energyWh, hours),
              energy: energyWh === null ? null : energyWh / 1000,
            },
          ];
        }
        if (kind === "appliance") {
          const found = rowMode(row, id, applianceModes);
          const energyWh = finite(row[`${id}_energy_wh`]);
          if (!found && energyWh === null) return [];
          const mode = found?.mode ?? "UNKNOWN";
          return [
            {
              ...base,
              mode,
              code: modeCode(kind, mode),
              factor: found?.factor ?? null,
              power: kw(energyWh, hours),
              energy: energyWh === null ? null : energyWh / 1000,
            },
          ];
        }
        const heatW = finite(prediction?.[`${id}_planned_heat_w`]);
        const electricW = finite(prediction?.[`${id}_planned_electric_w`]);
        const band = intervals.find((item) => item.start <= slot.start && slot.start < item.end);
        if (heatW === null && electricW === null && !band) return [];
        const mode =
          band && !band.temperature.allowed
            ? "BLOCKED"
            : (heatW ?? electricW ?? 0) > 0
              ? "HEAT"
              : "OFF";
        return [
          {
            ...base,
            mode,
            code: modeCode(kind, mode),
            power: electricW === null ? null : electricW / 1000,
            heat: heatW === null ? null : heatW / 1000,
            energy: electricW === null ? null : (electricW * hours) / 1000,
            room: finite(prediction?.[`${id}_room_temperature_c`]),
            temperature: band?.temperature ?? null,
          },
        ];
      });
      if (entries.length) return { origin: "solution", entries };
    }
    const instructed = instructionEntries(plan, id, kind, interval);
    if (instructed.length) return { origin: "plan", entries: instructed };
    const intervals = thermal.get(id);
    if (kind === "heat" && intervals?.length) {
      return {
        origin: "thermal",
        entries: intervals.map((item) => {
          const mode = item.temperature.allowed ? "TARGET" : "BLOCKED";
          return {
            ...blankEntry,
            start: item.start,
            end: item.end,
            mode,
            code: modeCode(kind, mode),
            temperature: item.temperature,
          };
        }),
      };
    }
    return { origin: "none", entries: [] };
  };

  const devices: Device[] = all.map((device) => {
    const own = allNotices.filter((notice) => notice.devices.includes(device.id));
    const storage = device.kind === "battery" || device.kind === "vehicle";
    return {
      id: device.id,
      name: text(device.settings["name"]) ?? device.id,
      kind: device.kind,
      configured: isConfigured.has(device.id),
      ...entriesOf(device),
      warnings: Arr.dedupe(own.map((notice) => notice.code)),
      notices: own,
      limits: storage ? limitsOf(device) : null,
      links: deviceLinks(device),
      reading: readings.get(device.id) ?? null,
    };
  });
  const known = new Set(all.map((device) => device.id));
  const warnings = allNotices.filter(
    (notice) => heatingWarnings.has(notice.code) || !notice.devices.some((id) => known.has(id)),
  );

  const instructionTimes = list(plan?.["instructions"]).flatMap((item) => {
    const time = epoch(at(item, "execution_time"));
    return time === null ? [] : [time];
  });
  const range =
    plannedStart !== null && plannedEnd !== null
      ? { start: plannedStart, end: plannedEnd }
      : instructionTimes.length
        ? {
            start: epoch(plan?.["valid_from"]) ?? Math.min(...instructionTimes),
            end: epoch(plan?.["valid_until"]) ?? Math.max(...instructionTimes) + interval,
          }
        : null;
  const losses = finite(solution?.["total_losses_energy_wh"]);

  return {
    slots,
    devices,
    current,
    totals: {
      cost: finite(solution?.["total_costs_amt"]),
      revenue: finite(solution?.["total_revenues_amt"]),
      lossKwh: losses === null ? null : losses / 1000,
    },
    solarConfigured: solarConfigured(config),
    warnings,
    interval,
    planned: range,
    timezone: zone,
  };
}
