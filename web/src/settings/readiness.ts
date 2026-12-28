/** Put the sentences of `GET /v1/config/readiness` into the words and language of the pages. */
import type { Readiness } from "@/api";
import type { SectionId } from "./sections";

/**
 * What the server says is missing, or why it does not say it: the answer is on its way, the
 * check failed, or the server is older and has none.
 */
export type ReadinessState = Readiness | "loading" | "failed" | "absent";

/** The settings section where an area is completed. */
export const areaSections: Readonly<Record<string, SectionId>> = {
  location: "location",
  horizon: "planning",
  pv: "solar",
  weather: "weather",
  prices: "prices",
  load: "consumption",
  devices: "devices",
  measurements: "adapters",
  homeassistant: "adapters",
};

/** The server's sentences by message key, `{name}` stands for a changing part. */
const sentences = {
  addonAccess:
    "EOS runs as a Home Assistant add-on and reaches Home Assistant through the Supervisor: remove {path}.base_url and {other}.token.",
  access: "EOS does not run as a Home Assistant add-on: set {path}.base_url and {other}.token.",
  noLocation: "Latitude and longitude are not set.",
  defaultLocation:
    "Latitude and longitude are still the default values ({latitude}, {longitude}). Set the location of your home.",
  noTimezone:
    "EOS has no time zone for this location. Check latitude and longitude or set general.timezone_override.",
  horizon:
    "prediction.hours ({hours}) is shorter than optimization.horizon_hours ({horizon}). Optimization runs fail until the predictions cover the optimization horizon.",
  disabled:
    "ems.mode is DISABLED: EOS does not run the energy management. Set it to OPTIMIZATION to get a plan, or to PREDICTION to only update the predictions.",
  noSolar:
    "No PV forecast provider is selected, but EOS can not plan without a PV forecast. If you have no PV system, select PVForecastImport and import a forecast of zeros.",
  planes: "{provider} needs at least one plane in pvforecast.planes.",
  planePower: "{provider} needs at least one plane with a peakpower in pvforecast.planes.",
  planeFields: "Plane {index} of pvforecast.planes has no {fields}.",
  adaptiveKey:
    "PVForecastAdaptiveAkkudoktor needs pvforecast.adaptive.total_measurement_key, or a measurement_key for each plane of pvforecast.planes.",
  adaptiveDistinct:
    "The measurement keys of the planes in pvforecast.planes and pvforecast.adaptive.total_measurement_key must be distinct.",
  pvnode:
    "PVForecastPVNode needs pvforecast.pvnode.site_id, or a plane with peakpower, surface_tilt and surface_azimuth in pvforecast.planes.",
  noWeather: "No weather provider is selected.",
  noPrice:
    "No electricity price provider is selected. EOS needs the price of electricity from the grid to optimize.",
  noFee: "ElecFeeFixed is selected, but no fee is set.",
  noTariff:
    "No feed-in tariff provider is selected, so EOS plans with a feed-in tariff of 0. Select one if you are paid for the energy you feed into the grid.",
  noLoad: "No load provider is selected. EOS needs a forecast of your consumption to optimize.",
  noDevices:
    "No battery, electric vehicle or home appliance is configured, so there is nothing EOS can schedule.",
  deviceSize:
    "{device} has no {field}: its profile does not give one. Set profile_adjustment.{other}, or select a profile that has it.",
  noInverter:
    "No inverter is configured. EOS needs one to plan the energy flows of PV, battery and grid.",
  unknownBattery:
    "{inverter} refers to battery {battery}, which is not configured in devices.batteries.",
  noBatteryInverter: "{battery} has no inverter: set battery_id of an inverter to it.",
  manyInverters: "{battery} has more than one inverter ({inverters}).",
  noAdapterFor:
    "No adapter is selected, so no source for the state of charge of {devices} is known. Select an adapter, or make sure your own system sends the state of charge with PUT /v1/measurement/value.",
  noAdapter:
    "No adapter is selected, so no source for the state of charge is known. Select an adapter, or make sure your own system sends the state of charge with PUT /v1/measurement/value.",
  noEntity:
    "No Home Assistant entity is set for the state of charge of {device} ({key}) in adapter.homeassistant.device_measurement_entity_ids.",
  noInstructions:
    "adapter.homeassistant.device_instruction_entity_ids is not set, so EOS writes no instructions to Home Assistant and your automations get nothing to act on.",
  notSet: "{path} is not set.",
  example: "{path} is still the example value.",
} as const;

export type SentenceKey = keyof typeof sentences;

const patterns = Object.entries(sentences).map(([key, text]) => ({
  key: key as SentenceKey,
  // The names are the group names, everything else is matched as written.
  pattern: new RegExp(`^${text.replace(/[.()/]/g, "\\$&").replace(/\{(\w+)\}/g, "(?<$1>.+?)")}$`),
}));

/** The message key and the changing parts of a sentence, null for one this page does not know. */
export function parseSentence(text: string) {
  for (const { key, pattern } of patterns) {
    const match = pattern.exec(text);
    if (match) return { key, parts: { ...match.groups } as Readonly<Record<string, string>> };
  }
  return null;
}

/**
 * A sentence in the language of the page. An unknown one is shown as sent.
 *
 * @param t - Translation by message key.
 * @param labelOf - The label of a setting by its name.
 */
export function describeSentence(
  text: string,
  t: (key: string, parts: Record<string, string | number>) => string,
  labelOf: (name: string) => string,
): string {
  const found = parseSentence(text);
  if (!found) return text;
  const { path, field, fields, index, ...parts } = found.parts;
  return t(`settings.readiness.${found.key}`, {
    ...parts,
    path: path ?? "",
    label: labelOf(field ?? path?.split(".").at(-1) ?? ""),
    labels: (fields ?? "").split(", ").map(labelOf).join(", "),
    number: Number(index ?? 0) + 1,
  });
}
