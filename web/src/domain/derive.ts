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
import { Array as Arr } from "effect";
import { plannedSlots } from "./energy";
import { deviceSchedules } from "./schedules";
import {
  configuredDevices,
  deviceLinks,
  solarConfigured,
  storageLimits,
  configuredCapacityWh,
  type Configured,
} from "./devices";

import { distinctNames } from "./names";
import { homeTimeline, type Observations } from "./timeline";
import type { Device, DeviceKind, Home, Notice } from "./types";
import {
  at,
  epoch,
  finite,
  frameRows,
  list,
  record,
  text,
  texts,
  type Row,
  type Wire,
} from "./wire";

/** The answers the model is derived from. All wire values are read structurally. */
export interface DeriveInput extends Observations {
  /** `GET /v1/config`. */
  readonly config: unknown;
  /** `GET /v1/energy-management/plan`. */
  readonly plan: unknown;
  /** `GET /v1/energy-management/optimization/solution`. */
  readonly solution: unknown;
  /** `GET /v1/energy-management/thermal-plan`: a list of `ThermalPlan`. */
  readonly thermal: unknown;
  /** `GET /v1/energy-management/optimization/solution/OHMRAKEL42`: warnings, limits, slots. */
  readonly report?: unknown;
  /** A readable name for a device without one of its own. Without it, the id stands for it. */
  readonly nameOf?: (device: Pick<Configured, "id" | "kind" | "settings">) => string;
}

const HOUR = 3_600_000;

type AddDevice = (id: string, kind: DeviceKind) => void;
function inferColumns(rows: readonly Row[], predictionRows: readonly Row[], add: AddDevice) {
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
  inferColumns(rows, predictionRows, add);
  for (const item of list(plan?.["instructions"])) {
    const id = text(at(item, "resource_id"));
    const type = text(at(item, "type")) ?? "";
    if (id) add(id, type.startsWith("FRBC") ? "battery" : "appliance");
  }
  return kinds;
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

function planDevices(
  config: Wire | null,
  rows: readonly Row[],
  predictionRows: readonly Row[],
  report: Wire | null,
  plan: Wire | null,
) {
  // Devices: the configuration first, then devices only the plan or solution names.
  const configured = configuredDevices(config);
  const kinds = plannedKinds(rows, predictionRows, report, plan);
  const all: Configured[] = [...configured];
  const isConfigured = new Set(configured.map((device) => device.id));
  const known = new Set(isConfigured);
  for (const [id, kind] of kinds) {
    if (known.has(id)) continue;
    known.add(id);
    all.push({ id, kind, settings: {} });
  }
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

  return {
    configured,
    all,
    isConfigured,
    known,
    batteries,
    vehicles,
    appliances,
    heaters,
    limitsOf,
    capacityWh,
    batteryCapacities,
  };
}

function slotInterval(rows: readonly Row[], report: Wire | null, config: Wire | null) {
  const spacing = rows.length > 1 ? rows[1]!.at - rows[0]!.at : null;
  return (
    (finite(report?.["interval_seconds"]) ?? 0) * 1000 ||
    (spacing !== null && spacing > 0 ? spacing : 0) ||
    (finite(at(config, "optimization", "interval_sec")) ?? 0) * 1000 ||
    HOUR
  );
}

/** Derive the model of the home. Pure: the same input gives the same model. */
export function deriveHome(input: DeriveInput): Home {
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

  const interval = slotInterval(rows, report, config);
  const catalog = planDevices(config, rows, predictionRows, report, plan);
  const { all, isConfigured, known, heaters, limitsOf, capacityWh } = catalog;
  const planned = plannedSlots(rows, predictionRows, interval, solution, report, catalog);
  const { slots, current, readings, plannedStart, plannedEnd } = homeTimeline(
    input,
    { config, interval, zone, configured: catalog.configured, capacityWh },
    planned,
  );
  const entriesOf = deviceSchedules(planned, plan, interval, input.thermal, heaters);
  const allNotices = notices(report);
  /** The names of the settings page. */
  const names = record(at(config, "eosdash", "plan", "device_alias"));
  const byId = new Map(all.map((device) => [device.id, device]));
  const nameOf = distinctNames([...byId.keys()], (id) => {
    const device = byId.get(id)!;
    return text(names?.[id]) ?? text(device.settings["name"]) ?? input.nameOf?.(device) ?? id;
  });
  const devices: Device[] = all.map((device) => {
    const own = allNotices.filter((notice) => notice.devices.includes(device.id));
    const storage = device.kind === "battery" || device.kind === "vehicle";
    return {
      id: device.id,
      name: nameOf.get(device.id)!,
      kind: device.kind,
      configured: isConfigured.has(device.id),
      ...entriesOf(device, device.kind === "battery" ? capacityWh(device) : null),
      warnings: Arr.dedupe(own.map((notice) => notice.code)),
      notices: own,
      limits: storage ? limitsOf(device) : null,
      links: deviceLinks(device),
      reading: readings.get(device.id) ?? null,
    };
  });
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
