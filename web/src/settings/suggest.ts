/**
 * What Home Assistant knows about the home, as suggestions for the settings.
 *
 * A suggestion says where it comes from and how sure it is, and it can be changed. Nothing is a
 * setting before somebody confirms it. A setting that has a value is never part of a suggestion.
 */
import type { HomeAssistantEntity as Entity, HomeAssistantHome } from "@/api";
import { allDay } from "./controls/windows";
import { deepEqual, getAt, setAt } from "./draft";
import { idFor, newEntry, takenIds } from "./entries";
import type { Path } from "./schema";
import { newSide, withoutPanels, type Edit } from "./sources";

export type Kind =
  | "connection"
  | "gridImport"
  | "gridExport"
  | "solarMeter"
  | "loadMeter"
  | "battery"
  | "feedIn"
  | "fixedPrice"
  | "tibber"
  | "weather"
  | "loadProfile";

/** `sure`: Home Assistant says it. `likely`: its data fits. `ask`: a guess, never ticked. */
export type Certainty = "sure" | "likely" | "ask";

export interface Suggestion {
  kind: Kind;
  sure: Certainty;
  /** Where it comes from: the energy dashboard, the sensors or a recommendation of Wattwerk. */
  from: "energy" | "sensors" | "advice";
  /** The sensors it uses. */
  entities: readonly string[];
  /** Other sensors that fit, the best first. Without them the sensors cannot be changed. */
  choices?: readonly Entity[];
  /** A number to check or to enter, in the unit of the configuration. */
  amount?: number | null;
  /** The unit of the amount. */
  unit?: "energy" | "price";
}

/** What somebody made of a suggestion. */
export interface Answer {
  entities: readonly string[];
  amount: number | null;
}

/** An input of the inverter that Home Assistant measures. */
export interface SolarInput {
  number: number;
  name: string;
  entity: Entity;
  /**
   * `battery`: it counts what goes in or out of the battery, not panels. The energy dashboard says
   * so, or the home has a battery and inverters commonly use the inputs from the fourth on for it.
   */
  use: "panels" | "battery";
}

const adapter = "adapter/homeassistant";
const feedInPath = "feedintariff/feedintarifffixed/feed_in_tariff_amt_kwh";
const fixedPricePath = "elecprice/elecpricefixed/elecprice_marketprice_amt_kwh";
const path = (text: string): Path => text.split("/");
const isSet = (value: unknown): boolean =>
  value !== null && value !== undefined && value !== "" && !(Array.isArray(value) && !value.length);

type Source = Readonly<Record<string, unknown>> & { type?: string };
const texts = (values: readonly unknown[]): string[] =>
  values.filter((value): value is string => typeof value === "string" && value !== "");

/**
 * The meters and prices of the energy dashboard. A grid connection has one meter for each
 * direction, in older versions of Home Assistant lists of them.
 */
export function readEnergy({ energy }: Pick<HomeAssistantHome, "energy">) {
  const sources = (energy?.energy_sources ?? []) as readonly Source[];
  const of = (type: string) => sources.filter((source) => source.type === type);
  const list = (source: Source, key: string) => source[key] as readonly Source[] | undefined;
  const bought = of("grid").flatMap((source) => list(source, "flow_from") ?? [source]);
  const sold = of("grid").flatMap(
    (source) =>
      list(source, "flow_to")?.map((flow) => ({ ...flow, paid: flow.number_energy_price })) ?? [
        { ...source, paid: source.number_energy_price_export },
      ],
  );
  const price = (values: readonly unknown[]) =>
    values.find((value): value is number => typeof value === "number" && value > 0) ?? null;
  return {
    gridImport: texts(bought.map((flow) => flow.stat_energy_from)),
    gridExport: texts(sold.map((flow: Source) => flow.stat_energy_to)),
    solar: texts(of("solar").map((source) => source.stat_energy_from)),
    battery: texts(
      of("battery").flatMap((source) => [source.stat_energy_from, source.stat_energy_to]),
    ),
    price: price(bought.map((flow) => flow.number_energy_price)),
    priceEntities: texts(bought.map((flow) => flow.entity_energy_price)),
    feedIn: price(sold.map((flow) => flow.paid)),
    devices: texts((energy?.device_consumption ?? []).map((device) => device.stat_consumption)),
  };
}

const isSensor = ({ entity_id }: Entity) => entity_id.startsWith("sensor.");
/** A meter that only counts up. A power in W or a value of today is none. */
const isMeter = (entity: Entity) =>
  isSensor(entity) &&
  ["Wh", "kWh", "MWh"].includes(entity.unit ?? "") &&
  entity.device_class === "energy" &&
  (entity.state_class === "total_increasing" || entity.state_class === "total");
const words = ({ name, entity_id, device }: Entity) =>
  `${name} ${entity_id} ${device ?? ""}`.toLowerCase().replaceAll("_", " ");
const isCar = (entity: Entity) => /\b(car|auto|vehicle|fahrzeug|ev)\b|wallbox/.test(words(entity));
const isLevel = (entity: Entity) =>
  isSensor(entity) &&
  entity.unit === "%" &&
  entity.device_class === "battery" &&
  entity.integration !== "mobile_app";
/** The size of a battery. Small ones, for example of a power bank, are none of the home. */
function sizeOf(entity: Entity): number | null {
  if (!isSensor(entity) || !/kapaz|capac/.test(words(entity))) return null;
  const size = Number(entity.state) * (entity.unit === "kWh" ? 1000 : entity.unit === "Wh" ? 1 : 0);
  return size >= 500 ? size : null;
}
/** The consumption of the whole home. One of a month or a day starts again and is no meter. */
const isHouse = (entity: Entity) =>
  /\b(haus|house|home|household|haushalt)|\blast\b|\bload\b/.test(words(entity)) &&
  /verbrauch|consum|\blast\b|\bload\b/.test(words(entity)) &&
  !/month|monat|dai?ly|\bday|\btag|heute|today|hour|stunde|week|woche|year|jahr|licht|light/.test(
    words(entity),
  ) &&
  entity.integration !== "tibber";

const first = <T>(items: readonly T[], score: (item: T) => number): T[] =>
  items
    .map((item, index) => ({ item, index, points: score(item) }))
    .toSorted((a, b) => b.points - a.points || a.index - b.index)
    .map(({ item }) => item);

/** The inputs of the inverter for panels, as a hint for the number of roof sides. */
export function solarInputs(home: HomeAssistantHome): SolarInput[] {
  const battery = new Set(readEnergy(home).battery);
  const usual = (number: number) => (battery.size > 0 && number >= 4 ? "battery" : "panels");
  const inputs = new Map<number, SolarInput>();
  for (const entity of home.entities) {
    const number = Number(/\b(?:mppt|string|pv)[ -]?(\d)\b/.exec(words(entity))?.[1]);
    const energy = isMeter(entity);
    if (!number || !(energy || (isSensor(entity) && entity.device_class === "power"))) continue;
    const known = inputs.get(number);
    // Energy over the years says more than the power of this moment.
    if (known && (isMeter(known.entity) || !energy) && !battery.has(entity.entity_id)) continue;
    const use = battery.has(entity.entity_id) ? "battery" : (known?.use ?? usual(number));
    inputs.set(number, { number, name: `MPPT ${number}`, entity, use });
  }
  return [...inputs.values()].toSorted((a, b) => a.number - b.number);
}

/** Everything Home Assistant or experience suggests for settings that have no value yet. */
export function suggest(home: HomeAssistantHome | null, draft: unknown): Suggestion[] {
  const found: Suggestion[] = [];
  const open = (text: string) => !isSet(getAt(draft, path(text)));
  if (home) {
    const energy = readEnergy(home);
    const known = new Map(home.entities.map((entity) => [entity.entity_id, entity]));
    const meters = home.entities.filter(isMeter);
    // The energy dashboard can use statistics of other programs that no entity has.
    const present = (ids: readonly string[]) => [...new Set(ids)].filter((id) => known.has(id));
    const providers = getAt(draft, ["adapter", "provider"]);
    if (!Array.isArray(providers) || !providers.includes("HomeAssistant"))
      found.push({ kind: "connection", sure: "sure", from: "sensors", entities: [] });
    const meter = (kind: Kind, setting: string, ids: readonly string[]) => {
      const entities = present(ids);
      if (entities.length > 0 && open(`${adapter}/${setting}`))
        found.push({ kind, sure: "sure", from: "energy", entities, choices: meters });
    };
    meter("gridImport", "grid_import_emr_entity_ids", energy.gridImport);
    meter("gridExport", "grid_export_emr_entity_ids", energy.gridExport);
    meter("solarMeter", "pv_production_emr_entity_ids", energy.solar);

    const taken = new Set(
      [energy.gridImport, energy.gridExport, energy.solar, energy.battery, energy.devices].flat(),
    );
    const house = meters.filter((entity) => !taken.has(entity.entity_id) && isHouse(entity));
    if (house[0] && open(`${adapter}/load_emr_entity_ids`))
      found.push({
        kind: "loadMeter",
        sure: "ask",
        from: "sensors",
        entities: [house[0].entity_id],
        choices: [...house, ...meters.filter((entity) => !house.includes(entity))],
      });

    if (open("devices/batteries")) {
      const own = new Set(present(energy.battery).map((id) => known.get(id)!.device));
      const sizes = new Map(
        home.entities.flatMap((entity) => {
          const size = entity.device ? sizeOf(entity) : null;
          return size ? [[entity.device, size] as const] : [];
        }),
      );
      // Most charge levels in a home belong to small sensors. This one needs a reason.
      const reasons = (entity: Entity) =>
        (isCar(entity) ? -10 : 0) +
        (sizes.has(entity.device) ? 4 : 0) +
        (entity.device && own.has(entity.device) ? 4 : 0) +
        (/speicher|storage|home battery|powerwall|byd/.test(words(entity)) ? 2 : 0) +
        (/ladezustand|ladestand|\bsoc\b|state of charge/.test(words(entity)) ? 1 : 0) +
        // It only passes on what the battery itself reports.
        (entity.integration?.startsWith("evcc") ? -1 : 0);
      const levels = first(home.entities.filter(isLevel), reasons);
      const level = levels.find((entity) => reasons(entity) > 1);
      if (energy.battery.length > 0 || level) {
        const size = sizes.get(level?.device ?? null) ?? [...own].map((id) => sizes.get(id))[0];
        found.push({
          kind: "battery",
          sure: energy.battery.length > 0 ? "likely" : "ask",
          from: energy.battery.length > 0 ? "energy" : "sensors",
          entities: level ? [level.entity_id] : [],
          choices: levels,
          amount: size ?? null,
          unit: "energy",
        });
      }
    }
    if (open("feedintariff/provider") && open(`${feedInPath}/windows`) && energy.feedIn !== null)
      found.push({
        kind: "feedIn",
        sure: "likely",
        from: "energy",
        entities: [],
        amount: energy.feedIn,
        unit: "price",
      });
    if (open("elecprice/provider")) {
      const tibber = home.entities.find(({ integration }) => integration === "tibber");
      // Prices somebody has entered stay, also while another source or none is chosen.
      if (energy.price !== null && open(`${fixedPricePath}/windows`))
        found.push({
          kind: "fixedPrice",
          sure: "likely",
          from: "energy",
          entities: [],
          amount: energy.price,
          unit: "price",
        });
      else if (energy.price === null && tibber)
        found.push({
          kind: "tibber",
          sure: "ask",
          from: "sensors",
          entities: present(energy.priceEntities).slice(0, 1),
        });
    }
  }
  if (open("weather/provider"))
    found.push({ kind: "weather", sure: "likely", from: "advice", entities: [] });
  if (open("load/provider"))
    found.push({ kind: "loadProfile", sure: "likely", from: "advice", entities: [] });
  return found;
}

/** The answer that takes a suggestion as it is. */
export const asSuggested = ({ entities, amount = null }: Suggestion): Answer => ({
  entities,
  amount,
});

/** One price for the whole day, every day. */
const always = (value: number) => ({ windows: [{ ...allDay, value }] });

/**
 * The edits for a confirmed suggestion.
 *
 * @param draft - The settings with the edits of the other suggestions, because some add to a list.
 */
export function editsFor(kind: Kind, { entities, amount }: Answer, draft: unknown): Edit[] {
  const meters = (setting: string): Edit[] => [
    [path(`${adapter}/${setting}`), entities.length ? entities : null],
  ];
  switch (kind) {
    case "connection": {
      const chosen = getAt(draft, ["adapter", "provider"]);
      return [
        [
          ["adapter", "provider"],
          [...(Array.isArray(chosen) ? chosen : []), "HomeAssistant"],
        ],
      ];
    }
    case "gridImport":
      return meters("grid_import_emr_entity_ids");
    case "gridExport":
      return meters("grid_export_emr_entity_ids");
    case "solarMeter":
      return meters("pv_production_emr_entity_ids");
    case "loadMeter":
      return meters("load_emr_entity_ids");
    case "battery": {
      // Home Assistant names its entities after the ids. The pages show them as “Battery 1”.
      const ids = {
        battery: idFor("battery1", "battery", takenIds(draft)),
        inverter: idFor("inverter1", "inverter", takenIds(draft)),
      };
      const battery = setAt(
        newEntry(["devices", "batteries"], ids.battery),
        ["profile_adjustment", "nominal_capacity_wh"],
        amount,
      );
      const inverter = setAt(
        newEntry(["devices", "inverters"], ids.inverter),
        ["battery_id"],
        ids.battery,
      );
      const inverters = getAt(draft, ["devices", "inverters"]) as Record<string, unknown> | null;
      const sensors = path(`${adapter}/device_measurement_entity_ids`);
      return [
        [["devices", "batteries"], { [ids.battery]: battery }],
        // An inverter that is there already may have another battery. Its page asks for it.
        ...(isSet(inverters) && Object.keys(inverters ?? {}).length > 0
          ? []
          : [[["devices", "inverters"], { [ids.inverter]: inverter }] as Edit]),
        ...(entities[0]
          ? [
              [
                sensors,
                {
                  ...(getAt(draft, sensors) as object | null),
                  [`${ids.battery}-soc-factor`]: entities[0],
                },
              ] as Edit,
            ]
          : []),
      ];
    }
    // Without an amount there is nothing to enter. Zero would be a price.
    case "feedIn":
      return amount === null
        ? []
        : [
            [["feedintariff", "provider"], "FeedInTariffFixed"],
            [path(feedInPath), always(amount)],
          ];
    case "fixedPrice":
      return amount === null
        ? []
        : [
            [["elecprice", "provider"], "ElecPriceFixed"],
            [path(fixedPricePath), always(amount)],
          ];
    case "tibber":
      return [[["elecprice", "provider"], "ElecPriceTibber"]];
    case "weather":
      return [[["weather", "provider"], "OpenMeteo"]];
    case "loadProfile":
      return [
        [
          ["load", "provider"],
          isSet(getAt(draft, path(`${adapter}/load_emr_entity_ids`)))
            ? "LoadAkkudoktorAdjusted"
            : "LoadAkkudoktor",
        ],
      ];
  }
}

/** The settings with the confirmed suggestions, in an order that lets later ones see earlier. */
export function take(
  confirmed: readonly (readonly [kind: Kind, answer: Answer])[],
  draft: unknown,
): Edit[] {
  let next = draft;
  const edits: Edit[] = [];
  for (const [kind, answer] of confirmed)
    for (const edit of editsFor(kind, answer, next)) {
      if (deepEqual(getAt(next, edit[0]), edit[1])) continue;
      next = setAt(next, edit[0], edit[1]);
      edits.push(edit);
    }
  return edits;
}

/** The sides of the roof, still without direction and tilt. None means a forecast of zeros. */
export const roofOf = (sides: number, draft: unknown, base: unknown): Edit[] =>
  sides === 0
    ? withoutPanels(draft, base)
    : [
        [["pvforecast", "provider"], "PVForecastAkkudoktor"],
        [["pvforecast", "planes"], Array.from({ length: sides }, newSide)],
      ];
