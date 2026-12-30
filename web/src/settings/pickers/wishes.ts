/** Words that make an entity more likely for a setting, by what the setting is called. */
import type { Wish } from "../home";
import type { Path } from "../schema";

const words: readonly (readonly [field: RegExp, likely: RegExp])[] = [
  [/outdoor_temperature/, /outdoor|outside|außen|aussen|draußen/i],
  [/target_measurement/, /target|setpoint|soll|thermostat/i],
  [/delivery_temperature|water_temperature/, /flow|supply|vorlauf|heizwasser|heating water/i],
  [/source_temperature/, /source|brine|ground|sole|quelle|erd/i],
  [/buffer_temperature/, /buffer|puffer/i],
  [/emitter_temperature/, /floor|radiator|boden|heizkörper/i],
  [/air_temperature/, /\bair|luft/i],
  [/electric_power/, /heat ?pump|wärmepumpe/i],
  [/thermal_power/, /thermal|heat|wärme/i],
  [/-charge-power-w$/, /(?<!dis)charg|(?<!ent)lad/i],
  [/-discharge-power-w$/, /discharg|entlad/i],
  [/^(total_)?measurement_key$/, /\bpv\b|solar|mppt|photovolta/i],
  [/^power_key$/, /batter|akku|speicher/i],
  [/^load_emr/, /house|home|consum|load|haus|verbrauch/i],
  [/^pv_production_emr/, /\bpv\b|solar|mppt|production|erzeug/i],
  [/^grid_import_emr/, /import|bezug|consumed from grid/i],
  [/^grid_export_emr/, /export|einspeis|feed|return/i],
];

const named = (id: string): RegExp | null => {
  const text = id
    .replace(/[-_.\s]+/g, " ")
    .replace(/[^\p{L}\p{N} ]/gu, "")
    .trim();
  return text ? new RegExp(text.replaceAll(" ", ".?"), "iu") : null;
};

/** The words for a setting, or for a value of a device by its key. */
export function wishOf(path: Path): Wish {
  const field = path.at(-1) ?? "";
  // A sensor of a room often has the name of the room.
  const inRoom = path[0] === "thermal" || path[0] === "presence";
  const room = inRoom && /^((room_temperature|presence)_)?measurement_key$/.test(field);
  const likely = room ? named(path[2] ?? "") : words.find(([key]) => key.test(field))?.[1];
  return likely ? { likely } : {};
}
