import { lastPoint, type RunTargets } from "./model";
import { fromLocalInput, slotStart, toIso, toLocalInput } from "./zoned";

interface Period {
  start: string;
  end: string;
}

interface Charge {
  enabled: boolean;
  value: string;
  suggestion?: { key: string; at: number };
}

function fresh(at: number, now: number, seconds: number) {
  return seconds > 0 && at <= now && now - at <= seconds * 1000;
}

/** Suggest a percentage only from a usable measured factor when the switch opens. */
export function suggestCharge(
  key: string | null,
  series: unknown,
  now: number,
  maxAgeSeconds: number,
): Charge {
  const point = key ? lastPoint(series, now) : null;
  if (!key || !point || point.value < 0 || point.value > 1 || !fresh(point.at, now, maxAgeSeconds))
    return { enabled: true, value: "" };
  return {
    enabled: true,
    value: String(Number((point.value * 100).toPrecision(12))),
    suggestion: { key, at: point.at },
  };
}

export interface RunForm {
  soc: Record<string, Charge>;
  plugged: Record<string, { enabled: boolean } & Period>;
  blocks: Record<string, { enabled: boolean } & Period>;
  absence: { enabled: boolean; start: string; end: string; label: string; zones: string[] };
  changed: string[];
}

export type RunField =
  | `soc.${string}`
  | `plugged.${string}`
  | `blocks.${string}`
  | "absence"
  | "absence.label";

export interface RunProblem {
  field: RunField;
  code: "soc" | "expired" | "order" | "time" | "label" | "slots";
}

/** A first form: every override off until explicitly enabled. */
export function initialRunForm(
  targets: RunTargets,
  now: number,
  timeZone: string,
  toInput: (ms: number, timeZone: string) => string,
  changed: readonly string[] = [],
): RunForm {
  const hour = 3600000;
  const local = (ms: number) => toInput(ms, timeZone);
  return {
    soc: Object.fromEntries(targets.batteries.map(({ id }) => [id, { enabled: false, value: "" }])),
    plugged: Object.fromEntries(
      targets.vehicles.map((id) => [
        id,
        { enabled: false, start: local(now), end: local(now + 12 * hour) },
      ]),
    ),
    blocks: Object.fromEntries(
      targets.heatSources.map((id) => [
        id,
        { enabled: false, start: local(now + hour), end: local(now + 3 * hour) },
      ]),
    ),
    absence: {
      enabled: false,
      start: local(now),
      end: local(now + 8 * hour),
      label: "",
      zones: [],
    },
    changed: [...changed],
  };
}

/** Keep overrides only while their original device and interpretation still exist. */
export function reconcileRunForm(
  previous: RunForm,
  before: RunTargets,
  targets: RunTargets,
  now: number,
  zone: string,
  previousZone: string,
) {
  const form = initialRunForm(targets, now, zone, toLocalInput);
  const removed = new Set<string>();
  const compatible = (id: string) => {
    const current = targets.changeable.find((device) => device.id === id);
    return (
      current &&
      before.changeable.some((device) => device.id === id && device.kind === current.kind)
    );
  };
  form.changed = previous.changed.filter((id) => {
    if (compatible(id)) return true;
    removed.add(id);
    return false;
  });
  for (const [id, entry] of Object.entries(previous.soc)) {
    const battery = targets.batteries.find((item) => item.id === id);
    if (battery && compatible(id) && (!entry.suggestion || entry.suggestion.key === battery.socKey))
      form.soc[id] = entry;
    else if (entry.enabled) removed.add(id);
  }
  const absenceChanged = restorePeriods(previous, form, targets, zone === previousZone, removed);
  return { form, removed: [...removed], absenceChanged };
}

function restorePeriods(
  previous: RunForm,
  form: RunForm,
  targets: RunTargets,
  sameZone: boolean,
  removed: Set<string>,
) {
  for (const kind of ["plugged", "blocks"] as const) {
    for (const [id, entry] of Object.entries(previous[kind])) {
      if (sameZone && Object.hasOwn(form[kind], id)) form[kind][id] = entry;
      else if (entry.enabled) removed.add(id);
    }
  }
  // An empty selection means all zones. Never widen a specific absence after removal.
  const selected = previous.absence.zones;
  const zones = selected.filter((id) => targets.zones.includes(id));
  const usable = sameZone && targets.zones.length > 0 && (!selected.length || zones.length > 0);
  if (usable) form.absence = { ...previous.absence, zones };
  return previous.absence.enabled && (!usable || zones.length !== selected.length);
}

interface RunRequest {
  body: Record<string, unknown>;
  problems: RunProblem[];
  targets: RunTargets;
  timeZone: string;
  now: number;
}

function period(timeZone: string, problems: RunProblem[], field: RunField, value: Period) {
  const start = fromLocalInput(value.start, timeZone);
  const open = field === "absence" && value.end.trim() === "";
  const end = open ? null : fromLocalInput(value.end, timeZone);
  if (start === null || (!open && end === null)) {
    problems.push({ field, code: "time" });
    return null;
  }
  if (end !== null && end <= start) {
    problems.push({ field, code: "order" });
    return null;
  }
  return { start, end };
}

function addCharge({ body, problems, targets, now }: RunRequest, form: RunForm) {
  const soc: Record<string, number> = {};
  for (const item of targets.batteries) {
    const entry = form.soc[item.id];
    if (!entry?.enabled) continue;
    const source = entry.suggestion;
    if (
      source &&
      (source.key !== item.socKey || !fresh(source.at, now, targets.measurementMaxAgeSeconds))
    ) {
      problems.push({ field: `soc.${item.id}`, code: "expired" });
      continue;
    }
    const value = Number(entry.value.trim().replace(",", "."));
    if (entry.value.trim() === "" || !Number.isFinite(value) || value < 0 || value > 100) {
      problems.push({ field: `soc.${item.id}`, code: "soc" });
      continue;
    }
    soc[item.id] = value;
  }
  if (Object.keys(soc).length > 0) body.soc = soc;
}

function addAvailability({ body, problems, targets, timeZone, now }: RunRequest, form: RunForm) {
  const plugged: Record<string, boolean[]> = {};
  const first = slotStart(now, targets.intervalSeconds, timeZone);
  const interval = targets.intervalSeconds * 1000;
  for (const id of targets.vehicles) {
    const entry = form.plugged[id];
    if (!entry?.enabled) continue;
    const range = period(timeZone, problems, `plugged.${id}`, entry);
    if (!range || range.end === null) continue;
    if (targets.controlSlots === 0) {
      problems.push({ field: `plugged.${id}`, code: "slots" });
      continue;
    }
    const { end } = range;
    plugged[id] = Array.from({ length: targets.controlSlots }, (_, slot) => {
      const start = first + slot * interval;
      return start < end && start + interval > range.start;
    });
  }
  if (Object.keys(plugged).length > 0) body.vehicle_available = plugged;
}

function addHeatBlocks({ body, problems, targets, timeZone }: RunRequest, form: RunForm) {
  const blocks: Record<string, Period[]> = {};
  for (const id of targets.heatSources) {
    const entry = form.blocks[id];
    if (!entry?.enabled) continue;
    const range = period(timeZone, problems, `blocks.${id}`, entry);
    if (!range || range.end === null) continue;
    blocks[id] = [{ start: toIso(range.start), end: toIso(range.end) }];
  }
  if (Object.keys(blocks).length > 0) body.heat_source_blocks = blocks;
}

function addAbsence({ body, problems, targets, timeZone }: RunRequest, form: RunForm) {
  if (form.absence.enabled) {
    const range = period(timeZone, problems, "absence", form.absence);
    const label = form.absence.label.trim();
    if (label.length > 80) problems.push({ field: "absence.label", code: "label" });
    else if (range) {
      body.absences = [
        {
          start: toIso(range.start),
          end: range.end === null ? null : toIso(range.end),
          zone_ids: form.absence.zones.filter((zone) => targets.zones.includes(zone)).slice(0, 16),
          label: label === "" ? null : label,
        },
      ];
    }
  }
}

/**
 * The body of `POST /v1/energy-management/run` for a form, or the problems that stop it.
 *
 * Only switched-on overrides are sent; an empty body plans with the stored values. The
 * plug-in series has one value per control slot from the slot of `now` on, as the server
 * counts them from local midnight.
 */
export function buildRunBody(
  form: RunForm,
  targets: RunTargets,
  now: number,
  timeZone: string,
): { body: Record<string, unknown>; problems: RunProblem[] } {
  const body: Record<string, unknown> = {};
  const problems: RunProblem[] = [];
  const request = { body, problems, targets, timeZone, now };
  addCharge(request, form);
  addAvailability(request, form);
  addHeatBlocks(request, form);
  addAbsence(request, form);
  const known = new Set(targets.changeable.map((device) => device.id));
  const changed = form.changed.filter((id) => known.has(id));
  if (changed.length > 0) body.changed_devices = changed;
  return { body, problems };
}
