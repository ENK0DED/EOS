/** Merge measurements, forecasts and plan intervals without changing device schedules. */
import { Number as Num } from "effect";
import { heatKey, planeKeys, storageKeys, type Configured } from "./devices";
import {
  combinedSoc,
  liveCharge,
  validCharge,
  counterPower,
  readStatus,
  sampleAt,
  sampleMean,
  sumPresent,
} from "./measured";
import { modeCode } from "./modes";
import { predictionKeys } from "./requests";
import { alignStart, windows } from "./time";
import type { Provenance, Quantity, Reading, Slot } from "./types";
import { at, finite, seriesPoints, texts, type Point, type Wire } from "./wire";

const HOUR = 3_600_000;

export interface Observations {
  /** Now [epoch ms]. */
  readonly now: number;
  /** `GET /v1/resource/status` by resource id. */
  readonly statuses: Readonly<Record<string, unknown>>;
  /** `GET /v1/measurement/series` by key. */
  readonly measurements: Readonly<Record<string, unknown>>;
  /** `GET /v1/prediction/series` by key. */
  readonly predictions: Readonly<Record<string, unknown>>;
}

interface TimelineContext {
  config: Wire | null;
  zone: string;
  interval: number;
  all: readonly Configured[];
  batteries: readonly Configured[];
  batteryCapacities: readonly (number | null)[];
  vehicles: readonly Configured[];
  heaters: readonly Configured[];
}

function measuredSeries(input: Observations, context: TimelineContext, maxAgeSeconds: number) {
  const { config, interval, batteries, batteryCapacities, vehicles, heaters } = context;
  const { now } = input;
  const maxGap = (finite(at(config, "measurement", "emr_max_gap_seconds")) ?? 10800) * 1000;

  const measured = (key: string): readonly Point[] => seriesPoints(input.measurements[key]);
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
    const socs = batterySeries.map(({ soc }) => {
      const value = sampleAt(soc, start, end, Math.max(interval, maxAgeSeconds * 1000));
      return validCharge(value) ? value : null;
    });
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

  const latestSoc = combinedSoc(
    batterySeries.map(({ soc }) => liveCharge(soc, now, maxAgeSeconds)),
    batteryCapacities,
  );

  const measurements = [
    ...Object.values(meters).flat(),
    ...batterySeries.flatMap((item) => [item.soc, item.charge, item.discharge]),
    ...vehicleSeries.flatMap((item) => [item.charge, item.discharge]),
    ...heatSeries,
  ];
  return { measure, measurements, latestSoc };
}

function mergeSlots(
  input: Observations,
  context: TimelineContext,
  planned: readonly { slot: Slot }[],
  measured: ReturnType<typeof measuredSeries>,
) {
  const { now } = input;
  const { interval, zone } = context;
  const { measure, measurements } = measured;
  const forecast = (keys: readonly string[]): readonly Point[] => {
    for (const key of keys) {
      const points = seriesPoints(input.predictions[key]);
      if (points.length) return points;
    }
    return [];
  };
  const series = {
    solar: forecast(predictionKeys.solar),
    load: forecast(predictionKeys.load),
    price: forecast(predictionKeys.price),
    tariff: forecast(predictionKeys.tariff),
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
  const times = [...measurements, ...Object.values(series)].flatMap((points) =>
    points.length ? [points[0]!.at, points.at(-1)!.at] : [],
  );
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

  return { slots, plannedStart, plannedEnd };
}

/** Historical slots use completed measurements. Current power prefers fresh device status. */
export function homeTimeline(
  input: Observations,
  context: TimelineContext,
  planned: readonly { slot: Slot }[],
) {
  const { now } = input;
  const { config, interval, zone, all, batteries, vehicles, heaters } = context;
  const maxAgeSeconds = finite(at(config, "optimization", "measurement_max_age_seconds")) ?? 300;
  const maxAge = Math.max(maxAgeSeconds * 1000, 60_000);
  const measured = measuredSeries(input, context, maxAgeSeconds);
  const { measure, latestSoc } = measured;
  const timeline = mergeSlots(input, context, planned, measured);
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
    return powers.every((power) => power !== null) ? Num.sumAll(powers) : null;
  };

  // The current slot: resource status, then meter readings of the last interval, then the plan.
  const activeSlot = timeline.slots.find((slot) => slot.start <= now && now < slot.end) ?? null;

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
  const current =
    activeSlot || Object.keys(values).length ? { ...holding, ...values, sources } : null;

  return { ...timeline, readings, current };
}
