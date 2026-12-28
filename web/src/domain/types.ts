/**
 * The derived model of a home that the pages show.
 *
 * Every power is in kW, every energy in kWh, every price in money per kWh, every amount of money
 * in the currency of the home, every time in epoch milliseconds (UTC). Positive powers mean
 * import from the grid, charging of a storage and consumption; negative powers mean export,
 * discharging and production. Missing values are `null`, never zero.
 */

/** Where the value of a slot comes from. */
export type Provenance = "measured" | "partialMeasurement" | "planned" | "forecast";

/** The quantities of a slot that carry a provenance. */
export type Quantity = "solar" | "load" | "grid" | "battery" | "vehicle" | "heat" | "soc";

/** One interval of the time axis. */
export interface Slot {
  /** Start of the interval [epoch ms]. */
  readonly start: number;
  /** End of the interval, exclusive [epoch ms]. */
  readonly end: number;
  /** Solar production [kW], positive. */
  readonly solar: number | null;
  /** Consumption of the house without vehicles and heat sources [kW]. */
  readonly load: number | null;
  /** Grid power [kW]: import positive, export negative. */
  readonly grid: number | null;
  /** All batteries [kW] at their AC side: charging positive, discharging negative. */
  readonly battery: number | null;
  /** All vehicles [kW]: charging positive. */
  readonly vehicle: number | null;
  /** Electric power of all heat sources [kW]. */
  readonly heat: number | null;
  /** State of charge of all batteries at the start of the slot [%], weighted by capacity. */
  readonly soc: number | null;
  /** Price of grid import [money/kWh]. */
  readonly price: number | null;
  /** Feed-in tariff [money/kWh]. */
  readonly tariff: number | null;
  /** Planned cost of the slot [money]. */
  readonly cost: number | null;
  /** Planned revenue of the slot [money]. */
  readonly revenue: number | null;
  /** Provenance of every quantity that has a value. */
  readonly sources: Partial<Record<Quantity, Provenance>>;
}

/** The kind of a configured device. */
export type DeviceKind = "battery" | "vehicle" | "appliance" | "heat" | "inverter";

/** A temperature band of a heat source [°C]. */
export interface Temperature {
  readonly low: number;
  readonly target: number;
  readonly high: number;
  /** False where the plan bars the heat source from heating. */
  readonly allowed: boolean;
}

/** What one device does in one interval. */
export interface Entry {
  readonly start: number;
  readonly end: number;
  /** The operation mode as the server sends it, e.g. `FORCED_CHARGE`. */
  readonly mode: string;
  /** The stable code of the mode for translation, e.g. `battery.grid_charge`. */
  readonly code: string;
  /** Operation mode factor 0…1. */
  readonly factor: number | null;
  /** State of charge at the start [%]. */
  readonly soc: number | null;
  /** Electric power [kW]; for a battery the change of its stored energy. */
  readonly power: number | null;
  /** Highest power a battery takes from solar surplus [kW], if its adapter applies a limit. */
  readonly solarLimit?: number | null;
  /** Planned heat output [kW]. */
  readonly heat: number | null;
  /** Energy of the device in the interval [kWh]. */
  readonly energy: number | null;
  /** Planned room temperature at the end of the interval [°C]. */
  readonly room: number | null;
  /** Temperature band of the thermal plan. */
  readonly temperature: Temperature | null;
}

/** A note of the planning, with a stable code. */
export interface Notice {
  readonly code: string;
  readonly message: string;
  readonly devices: readonly string[];
}

/** Limits of a storage. */
export interface Limits {
  /** Usable capacity [kWh]. */
  readonly capacity: number | null;
  readonly minSoc: number | null;
  readonly maxSoc: number | null;
  /** [kW] */
  readonly charge: number | null;
  /** [kW] */
  readonly discharge: number | null;
}

/** The latest reading of a resource from `GET /v1/resource/status`. */
export interface Reading {
  /** Electric power [kW], consumption or charging positive. */
  readonly power: number | null;
  /** Active operation mode. */
  readonly mode: string | null;
  readonly code: string | null;
  readonly factor: number | null;
  /** Time of the measurement or transition [epoch ms]. */
  readonly at: number | null;
  /** Recent electric power, independent of actuator transitions. */
  readonly powerFresh: boolean;
  /** Whether the last transition can be compared with the current plan. */
  readonly modeFresh: boolean;
}

/** A configured or planned device. */
export interface Device {
  readonly id: string;
  readonly name: string;
  readonly kind: DeviceKind;
  /** Whether the device is in the configuration (false: only in the plan or solution). */
  readonly configured: boolean;
  /** Where the entries come from. */
  readonly origin: "solution" | "plan" | "thermal" | "none";
  readonly entries: readonly Entry[];
  /** Codes of the planning warnings that name this device. */
  readonly warnings: readonly string[];
  /** The full planning warnings that name this device. */
  readonly notices: readonly Notice[];
  /** Storage limits of batteries and vehicles. */
  readonly limits: Limits | null;
  /** Linked devices: the battery of an inverter, the zones of a heat source. */
  readonly links: readonly string[];
  readonly reading: Reading | null;
}

/** Everything the pages show, derived from the answers of the server. */
export interface Home {
  readonly slots: readonly Slot[];
  readonly devices: readonly Device[];
  /** The slot that holds "now", with measured values where there are any. */
  readonly current: Slot | null;
  readonly totals: {
    readonly cost: number | null;
    readonly revenue: number | null;
    readonly lossKwh: number | null;
  };
  readonly solarConfigured: boolean;
  /** Heating and presence warnings, plus warnings without a known device. */
  readonly warnings: readonly Notice[];
  /** Length of a slot [ms]. */
  readonly interval: number;
  /** Range covered by the solution or plan [epoch ms]. */
  readonly planned: { readonly start: number; readonly end: number } | null;
  /** Time zone of the home. */
  readonly timezone: string;
}
