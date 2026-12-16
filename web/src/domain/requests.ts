/**
 * What the root has to fetch for {@link deriveHome}.
 */
import { Array as Arr } from "effect";
import { configuredDevices, heatKey, planeKeys, storageKeys } from "./devices";
import { at, record, texts } from "./wire";
import { sceneKeys } from "./weather";

/** Prediction keys the forecast uses, in the order of preference per quantity. */
export const predictionKeys = {
  solar: ["pvforecast_ac_power"],
  load: ["loadforecast_power_w", "loadakkudoktor_mean_power_w"],
  price: ["elecprice_marketprice_wh"],
  tariff: ["feed_in_tariff_wh"],
  weather: ["weather_temp_air", "weather_total_clouds", "weather_ghi"],
  fees: [
    "elecfee_consumption_amt_wh",
    "elecfee_consumption_percent_amt",
    "elecfee_feedin_amt_wh",
    "elecfee_feedin_percent_amt",
  ],
} as const;

/** Fetch one extra hour for interpolation at the chart boundary. */
export function chartHistorySeconds(hours: number | null | undefined) {
  return (Math.max(1, hours ?? 24) + 1) * 3600;
}

/** Keys and resources to fetch: statuses by resource id, series by key. */
export interface Requests {
  readonly statuses: readonly string[];
  /** Charge keys can need a longer window than the chart. */
  readonly chargeKeys: ReadonlySet<string>;
  readonly measurements: readonly string[];
  readonly predictions: readonly string[];
}

const EMR = [
  "pv_production_emr_keys",
  "load_emr_keys",
  "grid_import_emr_keys",
  "grid_export_emr_keys",
] as const;

/**
 * The statuses and series the model uses.
 *
 * @param config - `GET /v1/config`.
 * @param measurementKeys - `GET /v1/measurement/keys`; only keys in it are requested.
 * @param availablePredictions - `GET /v1/prediction/keys`; only keys in it are requested.
 */
export function requests(
  config: unknown,
  measurementKeys: readonly string[],
  availablePredictions: readonly string[],
): Requests {
  const settings = record(config);
  const devices = configuredDevices(settings);
  const chargeKeys = new Set<string>();
  const wanted = [
    ...EMR.flatMap((name) => texts(at(settings, "measurement", name))),
    ...planeKeys(settings).filter((key) => key !== null),
    ...devices.flatMap((device) => {
      if (device.kind === "battery" || device.kind === "vehicle") {
        const keys = storageKeys(device);
        chargeKeys.add(keys.soc);
        return [keys.soc, keys.charge, keys.discharge];
      }
      const key = device.kind === "heat" ? heatKey(device) : null;
      return key ? [key] : [];
    }),
  ];
  const measured = new Set(measurementKeys);
  const predicted = new Set(availablePredictions);
  const firstAvailable = (keys: readonly string[]) =>
    keys.filter((key) => predicted.has(key)).slice(0, 1);
  return {
    chargeKeys,
    statuses: devices.filter((device) => device.kind !== "inverter").map((device) => device.id),
    measurements: Arr.dedupe(wanted.filter((key) => measured.has(key))),
    predictions: [
      ...firstAvailable(predictionKeys.solar),
      ...firstAvailable(predictionKeys.load),
      ...firstAvailable(predictionKeys.price),
      ...firstAvailable(predictionKeys.tariff),
      // Check weather and fee availability separately from the price used by the optimizer.
      ...(at(settings, "weather", "provider")
        ? [...predictionKeys.weather, ...sceneKeys].filter((key) => predicted.has(key))
        : []),
      ...(at(settings, "elecfee", "provider")
        ? predictionKeys.fees.filter((key) => predicted.has(key))
        : []),
    ],
  };
}
