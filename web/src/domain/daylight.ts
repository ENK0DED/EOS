import { directions, type Appearance } from "./appearance";
import { zoneOffset } from "./time";
import { at, finite } from "./wire";

export const seasons = ["spring", "summer", "autumn", "winter"] as const;
export type Season = (typeof seasons)[number];

const rad = Math.PI / 180;
const dayMs = 86_400_000;
const clamp = (v: number) => Math.max(0, Math.min(1, v));
export const rotation = (facing: Appearance["facing"]) => directions.indexOf(facing) * 45 - 180;

// NOAA fractional-year approximation. The UTC instant already includes the zone offset.
// https://gml.noaa.gov/grad/solcalc/solareqns.PDF
export function solarPosition(instant: number, latitude: number, longitude: number) {
  const year = new Date(instant).getUTCFullYear();
  const start = Date.UTC(year, 0, 1);
  const phase = (2 * Math.PI * (instant - start - dayMs / 2)) / (Date.UTC(year + 1, 0, 1) - start);
  const c = Math.cos,
    s = Math.sin;
  const equation =
    229.18 *
    (0.000075 +
      0.001868 * c(phase) -
      0.032077 * s(phase) -
      0.014615 * c(2 * phase) -
      0.040849 * s(2 * phase));
  const declination =
    0.006918 -
    0.399912 * c(phase) +
    0.070257 * s(phase) -
    0.006758 * c(2 * phase) +
    0.000907 * s(2 * phase) -
    0.002697 * c(3 * phase) +
    0.00148 * s(3 * phase);
  const hourAngle = ((instant % dayMs) / 240000 + longitude + equation / 4 - 180) * rad;
  const lat = latitude * rad;
  const east = -c(declination) * s(hourAngle);
  const north = c(lat) * s(declination) - s(lat) * c(declination) * c(hourAngle);
  const up = s(lat) * s(declination) + c(lat) * c(declination) * c(hourAngle);
  return {
    altitude: Math.atan2(up, Math.hypot(north, east)) / rad,
    azimuth: (Math.atan2(east, north) / rad + 360) % 360,
  };
}

export function daylight(
  config: unknown,
  instant: number,
  zone: string,
  facing: Appearance["facing"],
  fallbackNight: boolean | undefined,
) {
  const latitude = finite(at(config, "general", "latitude")),
    longitude = finite(at(config, "general", "longitude"));
  const time = Math.floor(instant / 300000) * 300000;
  const local = time + zoneOffset(time, zone);
  const hour = (local % dayMs) / 3600000;
  // Calendar seasons start in March, June, September and December. With
  // no latitude, use the same northern calendar as the sample home.
  const month = new Date(local).getUTCMonth();
  const southern = latitude !== null && latitude < 0 && latitude >= -90;
  const season = seasons[Math.floor(((month + (southern ? 4 : 10)) % 12) / 3)];
  const { altitude, azimuth } =
    latitude !== null &&
    longitude !== null &&
    Math.abs(latitude) <= 90 &&
    Math.abs(longitude) <= 180
      ? solarPosition(time, latitude, longitude)
      : { altitude: (fallbackNight ?? (hour < 6 || hour >= 18)) ? -15 : 48, azimuth: 135 };
  const angle = (azimuth - rotation(facing)) * rad;
  const horizon = Math.cos(altitude * rad);
  const dusk = clamp((6 - altitude) / 12);
  const evening = hour >= 12 ? clamp((24 - hour) / 2) : hour >= 5 ? clamp((hour - 5) / 2) : 0;
  return {
    season,
    sun: [Math.sin(angle) * horizon, Math.sin(altitude * rad), -Math.cos(angle) * horizon] as const,
    altitude,
    night: altitude < -0.83,
    day: 1 - dusk,
    lamps: [
      clamp(dusk * 1.6) * (0.32 + 0.68 * evening),
      clamp(dusk * 1.6 - 0.25) * clamp(evening * 1.6),
      clamp(dusk * 1.7 - 0.58) * clamp(evening * 2 - 0.5),
    ],
  };
}
export type Daylight = ReturnType<typeof daylight>;
