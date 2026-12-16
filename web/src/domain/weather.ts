/** Visual conditions from the current provider hour. All energy readings stay independent. */
import type { Series } from "@/api";
import { epoch, finite, text } from "./wire";

// Open-Meteo's WMO subset, including heavy thunderstorms without hail (97).
// https://open-meteo.com/en/docs#weathervariables
export const weatherCodes: Readonly<Record<number, string>> = {
  0: "Clear sky",
  1: "Mainly clear",
  2: "Partly cloudy",
  3: "Overcast",
  45: "Fog",
  48: "Rime fog",
  51: "Light drizzle",
  53: "Drizzle",
  55: "Dense drizzle",
  56: "Light freezing drizzle",
  57: "Dense freezing drizzle",
  61: "Light rain",
  63: "Rain",
  65: "Heavy rain",
  66: "Light freezing rain",
  67: "Heavy freezing rain",
  71: "Light snow",
  73: "Snow",
  75: "Heavy snow",
  77: "Snow grains",
  80: "Light rain showers",
  81: "Rain showers",
  82: "Violent rain showers",
  85: "Light snow showers",
  86: "Heavy snow showers",
  95: "Thunderstorm",
  96: "Thunderstorm with light hail",
  97: "Heavy thunderstorm",
  99: "Thunderstorm with heavy hail",
};

export const sceneKeys = [
  "weather_condition",
  "weather_precip_type",
  "weather_precip_amt",
  "weather_wind_speed",
  "weather_wind_direction",
  "weather_fog",
  "weather_visibility",
  "weather_frost_chance",
] as const;

interface Forecast {
  condition?: string | null;
  type?: string | null;
  amount?: number | null;
  temperature?: number | null;
  cover?: number | null;
  fog?: number | null;
  visibility?: number | null;
  frost?: string | null;
  wind?: number | null;
  direction?: number | null;
  irradiance?: number | null;
}

type Precipitation = "none" | "drizzle" | "rain" | "snow" | "grains" | "sleet" | "hail";

const unit = (value: number) => Math.min(1, Math.max(0, value));

function strength(description: string, amount: number) {
  if (/violent|heavy|dense/.test(description)) return 1;
  if (/very light/.test(description)) return 0.18;
  if (/\b(light|slight)\b/.test(description)) return 0.32;
  return amount > 0 ? 0.3 + 0.7 * unit(amount / 6) : 0.62;
}

function cloudCover(label: string, storm: boolean, showers: boolean, damp: boolean) {
  if (storm || /overcast|^cloudy/.test(label)) return 1;
  if (showers) return 0.68;
  if (/(?:mostly|mainly) cloudy/.test(label)) return 0.8;
  if (/partly|broken|scattered clouds?/.test(label)) return 0.55;
  if (/(?:mainly|mostly) (?:clear|sunny)/.test(label)) return 0.22;
  if (/^clear|sunny/.test(label)) return 0;
  return damp ? 0.92 : 0.08;
}

/** A forecast probability or a negated label alone supplies no precipitation phase. */
function reported(value: string) {
  const label = value.trim().replaceAll("-", " ").toLowerCase();
  // Keep the positive part of compound labels such as "thunderstorm without hail".
  const [present] = label.split(/\b(?:no|none|without|excluding)\b/, 1);
  if (/\b(chance|possible|probability|risk|likely|unlikely|free)\b|%/.test(present)) return "";
  return present.trim();
}

/** Interpret native codes and the text labels supplied by Bright Sky, Clear Outside and imports. */
export function conditions(sample: Forecast = {}) {
  const raw = sample.condition?.trim().toLowerCase() ?? "";
  const code = /^(?:wmo:)?(\d{1,2})$/.exec(raw);
  const label = reported(code ? (weatherCodes[Number(code[1])] ?? "") : raw);
  const description = label + " " + reported(sample.type ?? "");
  const storm = /thunder|lightning/.test(description);
  const showers = /shower/.test(description);
  const icy = /freezing|ice rain/.test(description);
  const rime = description.includes("rime");
  const amount = Math.max(0, sample.amount ?? 0);
  let precipitation: Precipitation = "none";
  if (/hail|ice pellets/.test(description)) precipitation = "hail";
  else if (description.includes("grain")) precipitation = "grains";
  else if (/sleet|mixed|rain.*snow|snow.*rain/.test(description)) precipitation = "sleet";
  else if (description.includes("snow")) precipitation = "snow";
  else if (description.includes("drizzle")) precipitation = "drizzle";
  else if (/rain|shower/.test(description) || storm) precipitation = "rain";
  else if (amount > 0) precipitation = (sample.temperature ?? 10) <= 0 ? "snow" : "rain";

  const fog = Math.max(
    unit((sample.fog ?? 0) / 100),
    unit(1 - (sample.visibility ?? 6000) / 6000),
    /fog/.test(description) ? 0.83 : /mist|haze/.test(description) ? 0.43 : 0,
  );
  const frost =
    rime ||
    icy ||
    /frost/.test(description) ||
    /\bfrost\b/.test(reported(sample.frost ?? "")) ||
    /^(?:yes|high|likely|moderate|low|medium|possible|true|[1-9])/i.test(
      sample.frost?.trim() ?? "",
    );
  const clouds = cloudCover(label, storm, showers, precipitation !== "none" || fog > 0);
  return {
    precipitation,
    temperature: sample.temperature ?? undefined,
    intensity: precipitation === "none" ? 0 : strength(description, amount),
    storm,
    showers,
    icy,
    frost,
    fog,
    clouds: sample.cover == null ? clouds : unit(sample.cover / 100),
    wind: unit((sample.wind ?? (label.includes("wind") ? 50 : 0)) / 65),
    direction: sample.direction ?? 270,
    night:
      sample.irradiance != null
        ? sample.irradiance <= 0
        : label.endsWith("night")
          ? true
          : label.endsWith("day")
            ? false
            : undefined,
  };
}

export type Weather = ReturnType<typeof conditions> & { snow?: number; wet?: number };

/** Only apply the row covering this instant. Never carry precipitation across a forecast gap. */
export function currentWeather(series: Readonly<Record<string, Series>>, now: number): Weather {
  function reading(key: string) {
    let latest = now - 3_600_000;
    let value: unknown;
    for (const [timestamp, item] of Object.entries(series[key]?.data ?? {})) {
      const start = epoch(timestamp);
      if (start !== null && start > latest && start <= now) {
        latest = start;
        value = item;
      }
    }
    return value;
  }
  return conditions({
    condition: text(reading("weather_condition")),
    type: text(reading("weather_precip_type")),
    amount: finite(reading("weather_precip_amt")),
    temperature: finite(reading("weather_temp_air")),
    cover: finite(reading("weather_total_clouds")),
    fog: finite(reading("weather_fog")),
    visibility: finite(reading("weather_visibility")),
    frost: text(reading("weather_frost_chance")),
    wind: finite(reading("weather_wind_speed")),
    direction: finite(reading("weather_wind_direction")),
    irradiance: finite(reading("weather_ghi")),
  });
}

export const surfaceKeys = [
  "weather_condition",
  "weather_precip_type",
  "weather_precip_amt",
  "weather_temp_air",
  "weather_ghi",
];
export const surfaceHours = 12;

// Replay only recent, consecutive hourly samples. This estimates surface appearance,
// never a measured snow depth. Missing history should not create a lasting snowpack.
export function surfaceHistory(series: Readonly<Record<string, Series>>, now: number) {
  const hour = 3600000;
  const samples = new Map<number, Record<string, unknown>>();
  for (const key of surfaceKeys) {
    for (const [stamp, value] of Object.entries(series[key]?.data ?? {})) {
      const start = epoch(stamp);
      if (start === null || start > now || start <= now - surfaceHours * hour || value == null)
        continue;
      const slot = Math.floor((now - start) / hour);
      let sample = samples.get(slot);
      if (!sample) {
        sample = {};
        samples.set(slot, sample);
      }
      sample[key] = value;
    }
  }
  let snow = 0,
    wet = 0;
  for (let i = surfaceHours - 1; i >= 0; i--) {
    const row = samples.get(i);
    if (!row) {
      snow = 0;
      wet = 0;
      continue;
    }
    const temperature = finite(row.weather_temp_air);
    const sunlight = unit((finite(row.weather_ghi) ?? 0) / 800);
    const state = conditions({
      condition: text(row.weather_condition),
      type: text(row.weather_precip_type),
      amount: finite(row.weather_precip_amt),
      temperature,
    });
    const heat = unit((temperature ?? 4) / 15);
    const melt = Math.min(snow, 0.02 + 0.3 * heat + 0.17 * sunlight);
    snow -= melt;
    wet = unit(wet + 2 * melt - 0.12 - 0.27 * heat - 0.46 * sunlight);
    if (
      state.precipitation === "snow" ||
      state.precipitation === "grains" ||
      state.precipitation === "sleet"
    ) {
      snow = unit(snow + state.intensity * (state.precipitation === "snow" ? 0.64 : 0.2));
    } else if (state.precipitation !== "none") wet = unit(wet + 0.35 + state.intensity);
  }
  return { snow, wet };
}
