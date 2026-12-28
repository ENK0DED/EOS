/** Device schedules prefer solution entries, then plan instructions, then thermal targets. */
import { Array as Arr, Order } from "effect";
import { deviceLinks, type Configured } from "./devices";
import { kw, type Planned } from "./energy";
import { applianceModes, batteryModes, modeCode } from "./modes";
import type { Device, DeviceKind, Entry, Temperature } from "./types";
import { epoch, finite, list, record, text, type Wire } from "./wire";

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

function solarLimit(value: unknown): Pick<Entry, "solarLimit"> {
  const limit = finite(value);
  return limit === null ? {} : { solarLimit: limit / 1000 };
}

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
    return [
      {
        start,
        mode,
        factor: finite(item["operation_mode_factor"]),
        solarLimit: solarLimit(item["pv_charge_limit_w"]),
      },
    ];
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
      ...item.solarLimit,
    };
  });
}

function electricEntry(
  { slot, hours, row, next }: Planned,
  { id, kind }: Configured,
  capacity: number | null,
): Entry[] {
  const storage = kind === "battery" || kind === "vehicle";
  const found = rowMode(row, id, storage ? batteryModes : applianceModes);
  const soc = storage ? finite(row[`${id}_soc_factor`]) : null;
  const energyWh =
    kind === "battery"
      ? batteryEnergy(soc, finite(next?.[`${id}_soc_factor`]), capacity)
      : finite(row[`${id}_energy_wh`]);
  if (!found && (storage ? soc : energyWh) === null) return [];
  const mode = found?.mode ?? "UNKNOWN";
  return [
    {
      ...blankEntry,
      start: slot.start,
      end: slot.end,
      mode,
      code: modeCode(kind, mode),
      factor: found?.factor ?? null,
      soc: soc === null ? null : soc * 100,
      power: kw(energyWh, hours),
      ...solarLimit(row[`${id}_pv_charge_limit_w`]),
      energy: energyWh === null ? null : energyWh / 1000,
    },
  ];
}

function batteryEnergy(soc: number | null, following: number | null, capacity: number | null) {
  return soc !== null && following !== null && capacity !== null
    ? (following - soc) * capacity
    : null;
}

function heatEntry(
  { slot, hours, prediction }: Planned,
  id: string,
  intervals: readonly ThermalInterval[],
): Entry[] {
  const heatW = finite(prediction?.[`${id}_planned_heat_w`]);
  const electricW = finite(prediction?.[`${id}_planned_electric_w`]);
  const band = intervals.find((item) => item.start <= slot.start && slot.start < item.end);
  if (heatW === null && electricW === null && !band) return [];
  const mode =
    band && !band.temperature.allowed ? "BLOCKED" : (heatW ?? electricW ?? 0) > 0 ? "HEAT" : "OFF";
  return [
    {
      ...blankEntry,
      start: slot.start,
      end: slot.end,
      mode,
      code: modeCode("heat", mode),
      power: electricW === null ? null : electricW / 1000,
      heat: heatW === null ? null : heatW / 1000,
      energy: electricW === null ? null : (electricW * hours) / 1000,
      room: finite(prediction?.[`${id}_room_temperature_c`]),
      temperature: band?.temperature ?? null,
    },
  ];
}
export function deviceSchedules(
  planned: readonly Planned[],
  plan: Wire | null,
  interval: number,
  thermalPlan: unknown,
  heaters: readonly Configured[],
) {
  const thermal = thermalBySource(thermalPlan, heaters);
  return (device: Configured, capacity: number | null): Pick<Device, "origin" | "entries"> => {
    const { id, kind } = device;
    const intervals = thermal.get(id) ?? [];
    if (planned.length && kind !== "inverter") {
      const entries = planned.flatMap((slot) =>
        kind === "heat" ? heatEntry(slot, id, intervals) : electricEntry(slot, device, capacity),
      );
      if (entries.length) return { origin: "solution", entries };
    }
    const instructed = instructionEntries(plan, id, kind, interval);
    if (instructed.length) return { origin: "plan", entries: instructed };

    if (kind === "heat" && intervals.length) {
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
}
