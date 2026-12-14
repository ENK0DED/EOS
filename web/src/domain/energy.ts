/** Energy balance over solution slots, before live readings are overlaid. */
import { Number as Num } from "effect";
import type { Configured } from "./devices";
import { combinedSoc } from "./measured";
import type { Provenance, Quantity, Slot } from "./types";
import { epoch, finite, text, type Row, type Wire } from "./wire";

const HOUR = 3_600_000;
/** Below this change of stored energy [Wh] a battery counts as idle. */
const IDLE_WH = 1e-6;

export const kw = (wh: number | null, hours: number): number | null =>
  wh === null || !(hours > 0) ? null : wh / hours / 1000;

const sum = (values: ReadonlyArray<number | null>): number => Num.sumAll(values.map((v) => v ?? 0));

export interface Planned {
  readonly slot: Slot;
  readonly hours: number;
  readonly row: Wire;
  readonly next: Wire | null;
  readonly prediction: Wire | null;
}

interface EnergyDevices {
  batteries: readonly Configured[];
  vehicles: readonly Configured[];
  appliances: readonly Configured[];
  heaters: readonly Configured[];
  batteryCapacities: readonly (number | null)[];
}

function netGridWh(cells: Wire) {
  const importWh = finite(cells["grid_consumption_energy_wh"]);
  const exportWh = finite(cells["grid_feedin_energy_wh"]);
  return importWh !== null || exportWh !== null
    ? (importWh ?? 0) - (exportWh ?? 0)
    : finite(cells["grid_energy_wh"]);
}

function storedChange(
  socs: readonly (number | null)[],
  nextSocs: readonly (number | null)[],
  capacities: readonly (number | null)[],
) {
  let total = 0;
  for (const [i, soc] of socs.entries()) {
    const next = nextSocs[i];
    const capacity = capacities[i];
    if (soc == null || next == null || capacity == null) return null;
    total += (next - soc) * capacity;
  }
  return total;
}

// Use the AC balance when all three inputs are known. With incomplete data
// only the change in stored energy can be inferred.
interface Balance {
  pvWh: number | null;
  gridWh: number | null;
  loadWh: number | null;
  vehicleWh: number;
  heatWh: number;
}

function batteryBalance(
  stored: number | null,
  { pvWh, gridWh, loadWh, vehicleWh, heatWh }: Balance,
) {
  if (pvWh === null || gridWh === null || loadWh === null) return stored;
  if (stored !== null && Math.abs(stored) < IDLE_WH) return 0;
  return pvWh + gridWh - loadWh - vehicleWh - heatWh;
}

function batteryState(
  cells: Wire,
  next: Wire | null,
  { batteries, batteryCapacities }: EnergyDevices,
  balance: Balance,
) {
  if (!batteries.length) return { soc: null, batteryWh: null };
  const charges = (row: Wire) => batteries.map((device) => finite(row[`${device.id}_soc_factor`]));
  const socs = charges(cells);
  const stored = next ? storedChange(socs, charges(next), batteryCapacities) : null;
  return { soc: combinedSoc(socs, batteryCapacities), batteryWh: batteryBalance(stored, balance) };
}

function powerValues(
  cells: Wire,
  next: Wire | null,
  prediction: Wire | null,
  full: number,
  fraction: number,
  devices: EnergyDevices,
) {
  const { vehicles, appliances, heaters } = devices;
  const hours = full * fraction;
  const pvWh =
    finite(prediction?.["pvforecast_ac_energy_wh"]) ?? finite(prediction?.["pv_energy_wh"]);
  const baseWh = finite(prediction?.["loadforecast_energy_wh"]);
  const gridWh = netGridWh(cells);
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
  const { soc, batteryWh } = batteryState(cells, next, devices, {
    pvWh: pvWh === null ? null : pvWh * fraction,
    gridWh,
    loadWh: baseWh === null ? null : loadWh,
    vehicleWh: sum(vehicleWh),
    heatWh,
  });
  return {
    solar: kw(pvWh, full),
    load: kw(loadWh, hours),
    grid: kw(gridWh, hours),
    battery: kw(batteryWh, hours),
    vehicle: vehicleWh.some((v) => v !== null) ? kw(sum(vehicleWh), hours) : null,
    heat: heatW.some((v) => v !== null) ? sum(heatW) / 1000 : null,
    soc: soc === null ? null : soc * 100,
  };
}

function firstFraction(report: Wire | null, solution: Wire | null, start: number, end: number) {
  // The share of the first slot after the run.
  const observation =
    epoch(report?.["observation_datetime"]) ??
    (text(solution?.["id"])?.includes("ohmrakel42") ? epoch(solution?.["generated_at"]) : null);
  const reported = finite(report?.["first_slot_fraction"]);
  if (reported !== null && reported > 0 && reported <= 1) return reported;
  if (observation !== null && observation > start && observation < end) {
    return (end - observation) / (end - start);
  }
  return 1;
}

export function plannedSlots(
  rows: readonly Row[],
  predictionRows: readonly Row[],
  interval: number,
  solution: Wire | null,
  report: Wire | null,
  devices: EnergyDevices,
): Planned[] {
  const predictionAt = new Map(predictionRows.map((row) => [row.at, row.cells]));
  return rows.map((row, index) => {
    const start = row.at;
    const end = rows[index + 1]?.at ?? start + interval;
    const fraction = index === 0 ? firstFraction(report, solution, start, end) : 1;
    const full = (end - start) / HOUR;
    const hours = full * fraction;
    const cells = row.cells;
    const prediction = predictionAt.get(start) ?? null;
    const next = rows[index + 1]?.cells ?? null;

    const values = powerValues(cells, next, prediction, full, fraction, devices);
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
}
