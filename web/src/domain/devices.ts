/**
 * Configured devices and their settings.
 *
 * Reads `devices.batteries`, `devices.electric_vehicles`, `devices.home_appliances`,
 * `devices.inverters` and `devices.heat_sources` of the configuration (maps by id or lists).
 * Measurement keys follow the computed fields of the settings and fall back to the names the
 * server derives (`<id>-soc-factor`, `<id>-charge-power-w`, …).
 */
import { at, deviceEntries, finite, text, texts, type Wire } from "./wire";
import type { DeviceKind, Limits } from "./types";

/** A device of the configuration. */
export interface Configured {
  readonly id: string;
  readonly kind: DeviceKind;
  readonly settings: Wire;
}

const sections: ReadonlyArray<readonly [string, DeviceKind]> = [
  ["batteries", "battery"],
  ["electric_vehicles", "vehicle"],
  ["inverters", "inverter"],
  ["home_appliances", "appliance"],
  ["heat_sources", "heat"],
];

/** All configured devices, in the order batteries, vehicles, inverters, appliances, heat. */
export function configuredDevices(config: Wire | null): readonly Configured[] {
  const devices = at(config, "devices");
  return sections.flatMap(([section, kind]) =>
    deviceEntries(at(devices, section)).map(([id, settings]) => ({ id, kind, settings })),
  );
}

/** Measurement keys of a storage. */
export interface StorageKeys {
  readonly soc: string;
  readonly charge: string;
  readonly discharge: string;
}

/** Measurement keys of a battery or vehicle. */
export function storageKeys(device: Configured): StorageKeys {
  const { id, settings } = device;
  return {
    soc: text(settings["measurement_key_soc_factor"]) ?? `${id}-soc-factor`,
    charge: text(settings["measurement_key_charge_power_w"]) ?? `${id}-charge-power-w`,
    discharge: text(settings["measurement_key_discharge_power_w"]) ?? `${id}-discharge-power-w`,
  };
}

/** Measurement key of the electric power of a heat source [W], if any. */
export function heatKey(device: Configured): string | null {
  return text(device.settings["electric_power_measurement_key"]);
}

/** Capacity of a storage from the configuration [Wh]. */
export function configuredCapacityWh(settings: Wire): number | null {
  return (
    finite(settings["effective_nominal_capacity_wh"]) ??
    finite(at(settings, "profile_adjustment", "nominal_capacity_wh")) ??
    finite(settings["capacity_wh"])
  );
}

/**
 * Limits of a storage: the limits the solution report used, else the configuration.
 *
 * @param settings - Settings of the device, if configured.
 * @param reported - `storage_limits[<id>]` of the OHMRAKEL42 report, if any.
 */
export function storageLimits(settings: Wire | null, reported: Wire | null): Limits {
  const kw = (value: number | null) => (value === null ? null : value / 1000);
  const capacity =
    finite(reported?.["capacity_wh"]) ?? (settings ? configuredCapacityWh(settings) : null);
  return {
    capacity: kw(capacity),
    minSoc:
      finite(reported?.["min_soc_percentage"]) ??
      finite(settings?.["effective_min_soc_percentage"]) ??
      finite(settings?.["min_soc_percentage"]),
    maxSoc:
      finite(settings?.["effective_max_soc_percentage"]) ??
      finite(settings?.["max_soc_percentage"]),
    charge: kw(
      finite(reported?.["max_charge_power_w"]) ??
        finite(settings?.["effective_max_charge_power_w"]) ??
        finite(at(settings, "profile_adjustment", "max_charge_power_w")) ??
        finite(settings?.["max_charge_power_w"]),
    ),
    discharge: kw(
      finite(reported?.["max_discharge_power_w"]) ??
        finite(settings?.["effective_max_discharge_power_w"]) ??
        finite(at(settings, "profile_adjustment", "max_discharge_power_w")) ??
        finite(settings?.["max_discharge_power_w"]),
    ),
  };
}

/** Linked devices: the battery of an inverter, the zones of a heat source. */
export function deviceLinks(device: Configured): readonly string[] {
  if (device.kind === "inverter") {
    const battery = text(device.settings["battery_id"]);
    return battery ? [battery] : [];
  }
  if (device.kind === "heat") return texts(device.settings["zone_ids"]);
  return [];
}

/** Whether solar power is configured: a forecast provider or planes. */
export function solarConfigured(config: Wire | null): boolean {
  const pv = at(config, "pvforecast");
  const planes = at(pv, "planes");
  return text(at(pv, "provider")) !== null || (Array.isArray(planes) && planes.length > 0);
}

/** Power measurement keys of the solar planes [W]. */
export function planeKeys(config: Wire | null): readonly string[] {
  const planes = at(config, "pvforecast", "planes");
  return Array.isArray(planes)
    ? planes.flatMap((plane) => {
        const key = text(at(plane, "measurement_key"));
        return key ? [key] : [];
      })
    : [];
}
