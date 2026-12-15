/** Merge measurements, forecasts and plan intervals without changing device schedules. */
import { heatKey, planeKeys, storageKeys, type Configured } from "./devices";
import {
  combinedSoc,
  liveCharge,
  validCharge,
  counterPower,
  readStatus,
  sampleAt,
  sampleMean,
  sumReadings,
} from "./measured";
import { modeCode } from "./modes";
import { chartHistorySeconds, predictionKeys } from "./requests";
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
  configured: readonly Configured[];
  capacityWh: (device: Configured) => number | null;
}

type Measurements = Record<Quantity, ReturnType<typeof sumReadings>>;

function overlay(slot: Slot, measurements: Measurements): Slot {
  const values: Partial<Record<Quantity, number>> = {};
  const sources = { ...slot.sources };
  for (const key of Object.keys(measurements) as Quantity[]) {
    const total = measurements[key];
    if (!total) continue;
    values[key] = total.value;
    sources[key] = total.partial ? "partialMeasurement" : "measured";
  }
  return { ...slot, ...values, sources };
}

function measuredSeries(input: Observations, context: TimelineContext, maxAgeSeconds: number) {
  // A published plan can still describe a device removed from the live installation.
  const { config, interval, configured, capacityWh } = context;
  const batteries = configured.filter((device) => device.kind === "battery");
  const batteryCapacities = batteries.map(capacityWh);
  const vehicles = configured.filter((device) => device.kind === "vehicle");
  const heaters = configured.filter((device) => device.kind === "heat");
  const { now } = input;
  const maxGap = (finite(at(config, "measurement", "emr_max_gap_seconds")) ?? 10800) * 1000;

  const measured = (key: string): readonly Point[] => seriesPoints(input.measurements[key]);
  const emr = (name: string) => texts(at(config, "measurement", name)).map(measured);
  const meters = {
    solar: emr("pv_production_emr_keys"),
    load: emr("load_emr_keys"),
    imports: emr("grid_import_emr_keys"),
    exports: emr("grid_export_emr_keys"),
    planes: [...new Set(planeKeys(config))].map((key) => (key === null ? [] : measured(key))),
  };
  const storageSeries = (device: Configured) => {
    const keys = storageKeys(device);
    return {
      id: device.id,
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
  /** Live windows use one source per device, preferring fresh status to its interval mean. */
  const measure = (
    start: number,
    end: number,
    live?: ReadonlyMap<string, Reading>,
  ): Measurements => {
    const power = (id: string) => {
      const reading = live?.get(id);
      return reading?.powerFresh ? reading.power : null;
    };
    const storagePower = (series: typeof batterySeries) =>
      sumReadings(
        series.map(({ id, charge, discharge }) => {
          const current = power(id);
          if (current !== null) return current;
          const charging = sampleMean(charge, start, end);
          const discharging = sampleMean(discharge, start, end);
          return charging === null && discharging === null
            ? null
            : ((charging ?? 0) - (discharging ?? 0)) / 1000;
        }),
      );
    const meanKw = (points: readonly Point[]) => {
      const mean = sampleMean(points, start, end);
      return mean === null ? null : mean / 1000;
    };
    const counter = (points: readonly Point[]) => counterPower(points, start, end, maxGap);
    const imports = meters.imports.map(counter);
    const exports = meters.exports.map(counter);
    const grid = sumReadings([
      ...imports,
      ...exports.map((value) => (value === null ? null : -value)),
    ]);
    const solar = sumReadings(meters.solar.map(counter));
    const planes = sumReadings(meters.planes.map(meanKw));
    const soc = combinedSoc(
      batterySeries.map(({ soc }) => {
        if (live) return liveCharge(soc, now, maxAgeSeconds)?.value ?? null;
        const value = sampleAt(soc, start, end, Math.max(interval, maxAgeSeconds * 1000));
        return validCharge(value) ? value : null;
      }),
      batteryCapacities,
    );
    return {
      solar: solar?.partial && planes && !planes.partial ? planes : (solar ?? planes),
      load: sumReadings(meters.load.map(counter)),
      grid,
      battery: storagePower(batterySeries),
      vehicle: storagePower(vehicleSeries),
      heat: sumReadings(heatSeries.map((points, i) => power(heaters[i]!.id) ?? meanKw(points))),
      soc: soc === null ? null : { value: soc * 100, partial: false },
    };
  };

  // A long age allowance may extend the charge query, never the chart axis.
  const chartSeconds = chartHistorySeconds(finite(at(config, "prediction", "historic_hours")));
  const chartSoc = (points: readonly Point[]) =>
    maxAgeSeconds > chartSeconds
      ? points.filter((point) => point.at >= now - chartSeconds * 1000)
      : points;
  const measurements = [
    ...Object.values(meters).flat(),
    ...batterySeries.flatMap((item) => [chartSoc(item.soc), item.charge, item.discharge]),
    ...vehicleSeries.flatMap((item) => [item.charge, item.discharge]),
    ...heatSeries,
  ];
  return { measure, measurements };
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
  const withMeasured = (slot: Slot): Slot => overlay(slot, measure(slot.start, slot.end));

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
  const { config, interval, zone, configured } = context;
  const maxAgeSeconds = finite(at(config, "optimization", "measurement_max_age_seconds")) ?? 300;
  const maxAge = Math.max(maxAgeSeconds * 1000, 60_000);
  const measured = measuredSeries(input, context, maxAgeSeconds);
  const { measure } = measured;
  const timeline = mergeSlots(input, context, planned, measured);
  // Readings of the resources now.
  const readings = new Map<string, Reading>();
  for (const device of configured) {
    const status = input.statuses[device.id];
    if (status === undefined) continue;
    const reading = readStatus(status);
    const age = reading.at === null ? Infinity : now - reading.at;
    readings.set(device.id, {
      ...reading,
      code: reading.mode === null ? null : modeCode(device.kind, reading.mode),
      powerFresh: reading.power !== null && age >= -60_000 && age <= maxAge,
      modeFresh: reading.mode !== null && age >= 0 && age <= maxAge,
    });
  }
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
  const recent = measure(now - interval, now, readings);
  const current =
    activeSlot || Object.values(recent).some(Boolean) ? overlay(holding, recent) : null;

  return { ...timeline, readings, current };
}
