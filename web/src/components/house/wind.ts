import { Vector3 } from "three/webgpu";
import type { Weather } from "@/domain/weather";

/** Meteorological direction is where the wind comes from. North points toward -Z. */
export function downwind(weather: Weather) {
  const angle = (weather.direction * Math.PI) / 180;
  return new Vector3(-Math.sin(angle), 0, Math.cos(angle)).multiplyScalar(weather.wind);
}

/** A shared, slowly varying gust front with shorter bursts. About 0.5–1.94 times nominal wind. */
export function gust(seconds: number) {
  const phase = 1.14 * seconds;
  return (
    1.1 +
    0.39 * Math.sin(phase) -
    0.13 * Math.cos(2 * phase) +
    0.18 * Math.sin(2.07 * seconds) +
    0.14 * Math.sin(3.21 * seconds)
  );
}

/** Integral of gust from zero. Avoids a jump in particle positions on skipped frames. */
export function gustDistance(seconds: number) {
  const phase = 1.14 * seconds;
  return (
    1.1 * seconds +
    (0.39 / 1.14) * (1 - Math.cos(phase)) -
    (0.13 / 2.28) * Math.sin(2 * phase) +
    (0.18 / 2.07) * (1 - Math.cos(2.07 * seconds)) +
    (0.14 / 3.21) * (1 - Math.cos(3.21 * seconds))
  );
}
