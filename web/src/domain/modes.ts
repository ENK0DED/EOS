/**
 * Stable codes for the operation modes of devices.
 *
 * The server names modes after S2 (`BatteryOperationMode`, `ApplianceOperationMode`). The
 * meaning of a mode depends on the device: OHMRAKEL42 uses `GRID_SUPPORT_IMPORT` for a charging
 * vehicle and `NON_EXPORT` for a battery that charges from solar power only. The codes say what
 * the device does, for translation (`../.scratch/feat/wattwerk-frontend/domain.md`).
 */
import type { DeviceKind } from "./types";

/** Battery modes of the server (`BatteryOperationMode`), in the order of the enumeration. */
export const batteryModes = [
  "IDLE",
  "SELF_CONSUMPTION",
  "NON_EXPORT",
  "PEAK_SHAVING",
  "GRID_SUPPORT_EXPORT",
  "GRID_SUPPORT_IMPORT",
  "FREQUENCY_REGULATION",
  "RAMP_RATE_CONTROL",
  "RESERVE_BACKUP",
  "OUTAGE_SUPPLY",
  "FORCED_CHARGE",
  "FORCED_DISCHARGE",
  "FAULT",
] as const;

/** Appliance modes of the server (`ApplianceOperationMode`). */
export const applianceModes = ["RUN", "OFF"] as const;

/** Modes of heat sources, derived from the planned heat and the thermal plan. */
export const heatModes = ["HEAT", "OFF", "BLOCKED", "TARGET"] as const;

const named: Readonly<Record<DeviceKind, Readonly<Record<string, string>>>> = {
  battery: {
    IDLE: "battery.hold",
    NON_EXPORT: "battery.solar_charge",
    SELF_CONSUMPTION: "battery.self_consumption",
    FORCED_CHARGE: "battery.grid_charge",
    GRID_SUPPORT_EXPORT: "battery.grid_export",
    GRID_SUPPORT_IMPORT: "battery.grid_support_import",
    FORCED_DISCHARGE: "battery.discharge",
    PEAK_SHAVING: "battery.peak_shaving",
    FREQUENCY_REGULATION: "battery.frequency_regulation",
    RAMP_RATE_CONTROL: "battery.ramp_rate_control",
    RESERVE_BACKUP: "battery.reserve_backup",
    OUTAGE_SUPPLY: "battery.outage_supply",
    FAULT: "battery.fault",
  },
  vehicle: {
    IDLE: "vehicle.idle",
    GRID_SUPPORT_IMPORT: "vehicle.charge",
    FORCED_CHARGE: "vehicle.charge",
    NON_EXPORT: "vehicle.solar_charge",
    SELF_CONSUMPTION: "vehicle.self_consumption",
    GRID_SUPPORT_EXPORT: "vehicle.discharge",
    FORCED_DISCHARGE: "vehicle.discharge",
    FAULT: "vehicle.fault",
  },
  appliance: { RUN: "appliance.run", OFF: "appliance.off" },
  heat: { HEAT: "heat.on", OFF: "heat.off", BLOCKED: "heat.blocked", TARGET: "heat.target" },
  inverter: {},
};

/** Every code {@link modeCode} returns, for the translation tables. */
export const modeCodes: readonly string[] = [
  ...new Set([
    ...Object.values(named).flatMap((codes) => Object.values(codes)),
    "battery.other",
    "vehicle.other",
    "appliance.other",
    "heat.other",
    "inverter.other",
  ]),
].sort();

/**
 * The stable code of a mode of a device.
 *
 * @param kind - The kind of the device.
 * @param mode - The mode as the server sends it; case and separators are ignored.
 * @returns The code, or `<kind>.other` for a mode without one.
 */
export function modeCode(kind: DeviceKind, mode: string): string {
  const key = mode
    .trim()
    .toUpperCase()
    .replace(/[\s.-]+/g, "_");
  return named[kind][key] ?? `${kind}.other`;
}
