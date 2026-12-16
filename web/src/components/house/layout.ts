import {
  appearance,
  externalInverter,
  parkedCar,
  type ParkedCar,
  type Shape,
} from "@/domain/appearance";
import { conditions, type Weather } from "@/domain/weather";
import type { HomeView } from "./view";

export const cabinPitch = 0.89;
export const homeZ = -1;
export const spireRadius = 1.28;
// House-local coordinates in drawing order, back row first and left to right.
export const castleTowers = [
  { x: -3.14, z: -3.1, peak: 11.6, spire: 3.14 },
  { x: 3.14, z: -3.1, peak: 11.6, spire: 3.14 },
  { x: -3.1, z: 3.32, peak: 8.7, spire: 2.44 },
  { x: 3.1, z: 3.32, peak: 10.25, spire: 2.44 },
] as const;

const mounts: Record<Shape, [number, number, number]> = {
  house: [0, 3.44, 5.46],
  row: [0, 3.05, 5.15],
  bungalow: [1.15, 0.2, 5.18],
  villa: [0, 3.1, 5.24],
  apartment: [0.86, 2.55, 5.17],
  cabin: [0.9, 0.32, 5.22],
  castle: [0, 3.25, 5.06],
};

// Local centres of two-row racks, followed by the number of columns.
// The full-length gable array follows its own inclined rafters.
const arrays: Record<Shape, [number, number, number, number][]> = {
  house: [],
  row: [
    [-2.8, 5.83, 0.56, 2],
    [0, 6.28, 0.56, 2],
    [2.8, 5.83, 0.56, 2],
  ],
  bungalow: [
    [-2.8, 3.38, 0.36, 2],
    [1.4, 3.03, -0.74, 4],
  ],
  villa: [[-0.32, 6.23, 0.03, 6]],
  apartment: [[0, 10.06, 0.9, 7]],
  cabin: [[2.31, 7.3 - cabinPitch * 2.31, 0.1, 8]],
  castle: [[0, 6.26, 0, 4]],
};

const doors: Record<Shape, number[]> = {
  row: [-3.5, -0.7, 2.1],
  bungalow: [-2.8],
  house: [-2.26],
  villa: [-2.8],
  apartment: [-1.05],
  cabin: [-2.8],
  castle: [0],
};

export function layout(view: HomeView, inspect = false) {
  const weather: Weather = view.weather ?? conditions();
  const design = view.design ?? appearance();
  const cars: ParkedCar[] = view.vehicle
    ? (view.cars ?? [{ ...parkedCar("sample", 0), state: "parked" }])
    : [];
  const double = cars.length > 1;
  const left = double ? 2.1 : 3.2;
  const right = double ? 8.5 : 7.3;
  const homeX = left - 4.2;
  const width = right - left;
  const shape = design.shape;
  const levels = shape === "apartment" ? 4 : shape === "bungalow" || shape === "cabin" ? 1 : 2;
  return {
    ...view,
    inspect,
    inverter: !!view.inverter && externalInverter(view.solar, design),
    batteryState: view.batteryState ?? "unknown",
    design,
    cars,
    shape,
    season: view.season ?? view.lighting?.season ?? "summer",
    levels,
    weather,
    night: !!view.night,
    balconyMount: mounts[shape],
    arrays: arrays[shape],
    roofSolar: view.solar && design.solar_layout !== "balcony",
    balconyPanels: view.solar && design.solar_layout !== "roof" ? design.balcony_panels : 0,
    homeX,
    halfX: 10.6,
    halfZ: 10,
    carZ: 5.6,
    walkWidth: shape === "row" ? 1.15 : shape === "cabin" ? 1.45 : shape === "castle" ? 2.45 : 1.8,
    entries: doors[shape].map((x) => x + homeX),
    serviceX: design.garage ? right : left + 2.45,
    serviceZ: design.garage ? -0.55 : -0.6,
    pumpX: design.garage ? right + 0.75 : left + 2.45,
    pumpZ: design.garage ? -3.6 : -4.15,
    driveX: (left + right) / 2,
    width,
    left,
    right,
    double,
    stalls: double ? [left + width * 0.25, left + width * 0.75] : [(left + right) / 2],
    lamps: view.lighting?.lamps ?? (view.night ? [1, 1, 1] : [0, 0, 0]),
  };
}
export type Layout = ReturnType<typeof layout>;
export type Motion = (seconds: number, weather?: Weather) => void;

export function garageRidge(plan: Layout) {
  return plan.shape === "castle" ? 4.98 : 4.29;
}
export function garagePitch(plan: Layout) {
  return (garageRidge(plan) - 3.08) / (plan.width / 2);
}

/** Fraction of exposed surfaces dusted white. This is a visual cue, not a snow-depth estimate. */
export function snowCover(weather: Weather) {
  return Math.max(weather.snow ?? 0, freshCover(weather));
}
function freshCover(weather: Weather) {
  switch (weather.precipitation) {
    case "snow":
      return 0.3 + 0.65 * weather.intensity;
    case "grains":
      return 0.47;
    case "sleet":
      return 0.25;
    default:
      return weather.frost ? 0.18 : 0;
  }
}
