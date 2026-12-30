/** What Home Assistant knows about the home, for every picker of a visit to the settings. */
import { inject, provide, readonly, shallowRef, type InjectionKey, type Ref } from "vue";
import {
  isApiError,
  isNotFound,
  type ApiError,
  type HomeAssistantEntity,
  type HomeAssistantHome,
} from "@/api";
import { rememberEntities } from "./entities";

/**
 * `none`: no access to Home Assistant is set up. `older`: the server cannot list the entities.
 * In every state but `ready` a picker takes the entity ID as text.
 */
export type HomeState = "loading" | "ready" | "none" | "older" | "failed";

export interface HomeSource {
  state: Readonly<Ref<HomeState>>;
  home: Readonly<Ref<HomeAssistantHome | null>>;
  /** Load again. What is known stays until the answer is there. */
  load: () => Promise<void>;
  /** Forget it and ask another Home Assistant. */
  renew: () => Promise<void>;
}

const stateOf = (error: unknown): HomeState => {
  if (!isApiError(error)) return "failed";
  if (isNotFound(error)) return "older";
  return statusOf(error) === 503 ? "none" : "failed";
};
const statusOf = (error: ApiError) => ("status" in error ? error.status : undefined);

/** One shared answer. Two calls at the same time ask once. */
export function createHomeSource(read: () => Promise<HomeAssistantHome>): HomeSource {
  const state = shallowRef<HomeState>("loading");
  const home = shallowRef<HomeAssistantHome | null>(null);
  let running: Promise<void> | null = null;
  async function ask(): Promise<void> {
    if (!home.value) state.value = "loading";
    const current = () => running === answer;
    const answer = read().then(
      (next) => {
        if (!current()) return;
        home.value = next;
        rememberEntities(next.entities);
        state.value = "ready";
        running = null;
      },
      (error: unknown) => {
        if (!current()) return;
        home.value = null;
        state.value = stateOf(error);
        running = null;
      },
    );
    running = answer;
    return answer;
  }
  const load = () => running ?? ask();
  /** Read another Home Assistant. An answer of the one before no longer counts. */
  const renew = () => {
    home.value = null;
    return ask();
  };
  return { state: readonly(state), home, load, renew };
}

const key: InjectionKey<HomeSource> = Symbol("home assistant");
const absent: HomeSource = {
  state: shallowRef<HomeState>("none"),
  home: shallowRef(null),
  load: () => Promise.resolve(),
  renew: () => Promise.resolve(),
};
export const provideHomeAssistant = (source: HomeSource) => provide(key, source);
export const useHomeAssistant = (): HomeSource => inject(key, absent);

// ---------------------------------------------------------------------------------------------
// Which entity fits

/** What an entity is needed for. */
export type Purpose =
  /** A total in kWh that only grows. */
  | "energy"
  /** The current power. */
  | "power"
  /** Power, or a total in kWh. */
  | "flow"
  /** The charge level of a battery. */
  | "charge"
  | "temperature"
  /** Whether somebody is there. */
  | "presence"
  /** A signal that is 1 or 0. */
  | "flag"
  /** A plain number, such as how often something ran. */
  | "counter"
  /** The solar forecast of another integration. */
  | "forecast"
  /** Decides a setting that is a number. */
  | "number"
  /** Decides a setting that is on or off. */
  | "switch"
  | "any";

/** The unit Wattwerk stores a measured value in. */
export type StoredUnit = "W" | "kWh" | "factor" | "degC";
/** The units the connection converts, as `_UNIT_FACTORS` in `adapter/homeassistant.py`. */
const convertible: Readonly<Record<StoredUnit, readonly string[]>> = {
  W: ["W", "kW", "MW"],
  kWh: ["Wh", "kWh", "MWh"],
  factor: ["%", "factor"],
  degC: ["°C", "°F", "K"],
};
export const converts = (unit: string | null, stored: StoredUnit): boolean =>
  unit !== null && convertible[stored].includes(unit);

const domainOf = (entity: HomeAssistantEntity) => entity.entity_id.split(".", 1)[0]!;
/** The number the entity shows, null for a word and for no value. */
export const numberOf = ({ state }: Pick<HomeAssistantEntity, "state">): number | null =>
  state.trim() !== "" && Number.isFinite(Number(state)) ? Number(state) : null;
export const isSilent = ({ state }: Pick<HomeAssistantEntity, "state">): boolean =>
  ["unavailable", "unknown", "none", ""].includes(state.trim().toLowerCase());

const words = {
  charge:
    /\bsoc\b|state of charge|charge level|battery level|lade(zu)?stand|akkustand|batteriestand|füllstand/i,
  presence: /presen|occupan|anwesen|zuhause|at home|jemand/i,
  flag: /curtail|throttl|abreg|limit|begrenz|derat/i,
  counter: /cycle|zykl|runs?\b|läufe|count|zähler|started|start/i,
  forecast: /forecast|prognos|vorhersage|solcast/i,
  /** A meter that starts again at zero is no running total. */
  periodic: /today|daily|heute|täglich|tages|yesterday|gestern|month|monat|week|woche|hour|stunde/i,
};
const forecasters = ["forecast_solar", "solcast_solar", "open_meteo_solar_forecast"];
const naming = (entity: HomeAssistantEntity) =>
  `${entity.name} ${entity.entity_id.replaceAll(/[._]/g, " ")}`;

/** Devices with a value that a phone or a smoke detector does not have. */
const stores = (entity: HomeAssistantEntity): boolean =>
  ["energy_storage", "distance"].includes(entity.device_class ?? "") ||
  converts(entity.unit, "W") ||
  converts(entity.unit, "kWh");

type Rule = (entity: HomeAssistantEntity, storages: ReadonlySet<string>) => number;
const measures = (entity: HomeAssistantEntity) =>
  ["sensor", "input_number"].includes(domainOf(entity));
const energy: Rule = (entity) => {
  if (!measures(entity) || !converts(entity.unit, "kWh")) return 0;
  if (entity.state_class === "measurement" || entity.device_class === "energy_storage") return 0;
  const growing = { total_increasing: 2, total: 1 }[entity.state_class ?? ""] ?? 0;
  const periodic = words.periodic.test(naming(entity)) ? 2.5 : 0;
  return Math.max(0.5, 1 + growing + (entity.device_class === "energy" ? 1 : 0) - periodic);
};
const power: Rule = (entity) =>
  measures(entity) && converts(entity.unit, "W")
    ? 2 + (entity.device_class === "power" ? 1 : 0) + (entity.state_class ? 1 : 0)
    : 0;
const binary = (entity: HomeAssistantEntity): number =>
  measures(entity) && !entity.unit && [0, 1].includes(numberOf(entity) ?? -1) ? 2 : 0;

/** How well an entity fits each purpose. 0: not at all, 3 and more: surely. */
const rules: Readonly<Record<Purpose, Rule>> = {
  energy,
  power,
  flow: (entity, storages) => power(entity, storages) || energy(entity, storages),
  charge: (entity, storages) => {
    if (!measures(entity) || !converts(entity.unit, "factor")) return 0;
    const named = words.charge.test(naming(entity)) ? 1.5 : 0;
    const battery = entity.device_class === "battery" ? 1 : 0;
    if (named + battery === 0) return 0;
    return named + battery + (entity.device && storages.has(entity.device) ? 1.5 : 0);
  },
  temperature: (entity) =>
    measures(entity) && converts(entity.unit, "degC")
      ? 2 + (entity.device_class === "temperature" ? 1 : 0) + (entity.state_class ? 0.5 : 0)
      : 0,
  presence: (entity) => {
    const named = words.presence.test(naming(entity)) ? 1 : 0;
    if (binary(entity)) return 2 + named;
    if (["person", "device_tracker"].includes(domainOf(entity))) return 1;
    const senses = ["occupancy", "presence", "motion"].includes(entity.device_class ?? "");
    return domainOf(entity) === "binary_sensor" && (senses || named) ? 1.5 : 0;
  },
  flag: (entity) => {
    const named = words.flag.test(naming(entity)) ? 1 : 0;
    if (binary(entity)) return 2 + named;
    return domainOf(entity) === "binary_sensor" && named ? 1 : 0;
  },
  counter: (entity) => {
    if (!measures(entity) || numberOf(entity) === null) return 0;
    const plain = !entity.unit || !/^(k?W|[kM]?Wh|%|°[CF]|K|V|A)$/.test(entity.unit);
    const counts = words.counter.test(naming(entity)) || entity.state_class?.startsWith("total");
    return plain && counts ? 2 : 0;
  },
  forecast: (entity) => {
    if (domainOf(entity) !== "sensor") return 0;
    const from = forecasters.includes(entity.integration ?? "") ? 2 : 0;
    const named = words.forecast.test(naming(entity)) ? 1.5 : 0;
    return from + named && from + named + (converts(entity.unit, "W") ? 0.5 : 0);
  },
  number: (entity) =>
    numberOf(entity) === null
      ? 0
      : ({ input_number: 3, number: 2.5, sensor: 1 }[domainOf(entity)] ?? 0),
  switch: (entity) => ({ input_boolean: 3, switch: 2.5, binary_sensor: 1 })[domainOf(entity)] ?? 0,
  any: () => 1,
};

export interface Wish {
  /** Words in the name that make an entity more likely, such as "outdoor". */
  likely?: RegExp;
  /** Entities that Home Assistant itself uses for this, see {@link dashboardOf}. */
  known?: readonly string[];
}
export interface Fit {
  entity: HomeAssistantEntity;
  /** A good suggestion. The others only have a possible unit. */
  sure: boolean;
}

/** The entities that can supply the value, the best first. The user still decides. */
export function fitting(
  purpose: Purpose,
  entities: readonly HomeAssistantEntity[],
  { likely, known = [] }: Wish = {},
): Fit[] {
  const storages = new Set(
    entities.flatMap((entity) => (entity.device && stores(entity) ? [entity.device] : [])),
  );
  return entities
    .map((entity) => {
      const fit = rules[purpose](entity, storages);
      if (fit === 0) return { entity, score: 0 };
      const extra = (likely?.test(naming(entity)) ? 2 : 0) + (isSilent(entity) ? -1 : 0);
      return { entity, score: fit + extra + (known.includes(entity.entity_id) ? 5 : 0) };
    })
    .filter(({ score }) => score !== 0)
    .toSorted((a, b) => b.score - a.score || a.entity.name.localeCompare(b.entity.name))
    .map(({ entity, score }) => ({ entity, sure: score >= 3 }));
}

/** The meters of the energy dashboard of Home Assistant by what they count. */
export function dashboardOf(home: HomeAssistantHome | null) {
  const found = { import: [], export: [], solar: [] } as Record<
    "import" | "export" | "solar",
    string[]
  >;
  const add = (list: string[], source: object, field: string) => {
    const id = (source as Record<string, unknown>)[field];
    if (typeof id === "string") list.push(id);
  };
  const flows = (source: object, field: string): object[] => {
    const list = (source as Record<string, unknown>)[field];
    return Array.isArray(list) ? list.filter((item) => item && typeof item === "object") : [];
  };
  for (const source of home?.energy?.energy_sources ?? []) {
    if (source.type === "solar") add(found.solar, source, "stat_energy_from");
    if (source.type !== "grid") continue;
    // Newer versions of Home Assistant store one import and export per grid entry.
    for (const flow of [source, ...flows(source, "flow_from")])
      add(found.import, flow, "stat_energy_from");
    for (const flow of [source, ...flows(source, "flow_to")])
      add(found.export, flow, "stat_energy_to");
  }
  return found;
}

/** After this time without a change, a value is worth a look [ms]. */
const quietAfter: Partial<Record<Purpose, number>> = {
  energy: 7 * 86_400_000,
  power: 86_400_000,
  charge: 2 * 86_400_000,
  temperature: 86_400_000,
};
/** Whether the value has not changed for unusually long. */
export function isOld(entity: HomeAssistantEntity, purpose: Purpose, now: number): boolean {
  const limit = quietAfter[purpose];
  if (!limit || !entity.changed) return false;
  return now - Date.parse(entity.changed) > limit;
}

/** Whether all words are in what names the entity. */
export function finds(entity: HomeAssistantEntity, query: string): boolean {
  const { name, area, device, entity_id, integration } = entity;
  const text = [name, area, device, entity_id, integration].join(" ").toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .every((word) => text.includes(word));
}

/** The state of a helper in Home Assistant that turns the words of an entity into 1 and 0. */
export function templateOf({ entity_id }: Pick<HomeAssistantEntity, "entity_id">): string {
  const yes = /^(person|device_tracker)\./.test(entity_id) ? "home" : "on";
  return `{{ (states('${entity_id}') == '${yes}') | int if has_value('${entity_id}') else none }}`;
}
