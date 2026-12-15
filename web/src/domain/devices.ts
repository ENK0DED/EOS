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

/** Lists of `devices` in the configuration, per kind. */
export const deviceSections = {
  battery: "batteries",
  vehicle: "electric_vehicles",
  appliance: "home_appliances",
  heat: "heat_sources",
  inverter: "inverters",
} as const satisfies Record<DeviceKind, string>;

/** Preserve the original config key even when device_id overrides it. */
export function catalog(config: unknown) {
  const devices = at(config, "devices");
  const order: readonly DeviceKind[] = ["battery", "vehicle", "inverter", "appliance", "heat"];
  const all = order.flatMap((kind) =>
    deviceEntries(at(devices, deviceSections[kind])).map(([id, settings, key]) => ({
      id,
      kind,
      settings,
      key,
    })),
  );
  return {
    all,
    find: (kind: DeviceKind, id: string) => all.find((d) => d.kind === kind && d.id === id),
  };
}

/** All configured devices in overview order. */
export function configuredDevices(config: Wire | null): readonly Configured[] {
  return catalog(config).all;
}

/** Only configured names can be used to enter manual readings. */
export function explicitStorageKeys(settings: Wire) {
  return {
    soc: text(settings["measurement_key_soc_factor"]),
    charge: text(settings["measurement_key_charge_power_w"]),
    discharge: text(settings["measurement_key_discharge_power_w"]),
  };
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
  const keys = explicitStorageKeys(settings);
  return {
    soc: keys.soc ?? `${id}-soc-factor`,
    charge: keys.charge ?? `${id}-charge-power-w`,
    discharge: keys.discharge ?? `${id}-discharge-power-w`,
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

/** Solar production can come from meters alone, without a forecast provider or planes. */
export function solarConfigured(config: Wire | null): boolean {
  const pv = at(config, "pvforecast");
  const planes = at(pv, "planes");
  return (
    text(at(pv, "provider")) !== null ||
    (Array.isArray(planes) && planes.length > 0) ||
    texts(at(config, "measurement", "pv_production_emr_keys")).length > 0
  );
}

/** Keep an absent meter as a gap when assessing the whole array. */
export function planeKeys(config: Wire | null): readonly (string | null)[] {
  const planes = at(config, "pvforecast", "planes");
  return Array.isArray(planes) ? planes.map((plane) => text(at(plane, "measurement_key"))) : [];
}
