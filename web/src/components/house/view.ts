import { computed } from "vue";
import { useStorage } from "@vueuse/core";
import { useHome } from "@/state";
import {
  appearance,
  houseEquipment,
  modes,
  type Appearance,
  type BatteryState,
  type ParkedCar,
  type RenderMode,
} from "@/domain/appearance";
import { daylight, rotation, type Daylight, type Season } from "@/domain/daylight";
import { currentWeather, surfaceHistory, type Weather } from "@/domain/weather";

export interface HomeView {
  solar: boolean;
  vehicle: boolean;
  design?: Appearance;
  night?: boolean;
  lighting?: Daylight;
  season?: Season;
  weather?: Weather;
  cars?: ParkedCar[];
  vehiclePower?: Record<string, number | null>;
  battery?: boolean;
  batteryState?: BatteryState;
  batteryPower?: number | null;
  soc?: number | null;
  heatPower?: { pump: number | null; radiator: number | null };
  pump?: boolean;
  fan?: boolean;
  radiator?: boolean;
  inverter?: boolean;
  producing?: boolean;
}

export function useRendering() {
  const local = useStorage("wattwerk-render-mode", "animated");
  return computed<RenderMode>({
    get: () => modes.find((m) => m === local.value) ?? "animated",
    set: (mode) => {
      local.value = mode;
    },
  });
}

export function useIllustration(draft?: () => unknown, sample = false) {
  const { config, model, measurements, predictions, now, offline } = useHome();
  return computed<HomeView>(() => {
    const settings = draft ? draft() : config.value;
    const design = appearance(settings);
    const home = model.value;
    const weather = currentWeather(predictions.value, now.value);
    const night = sample ? home.current?.solar === 0 : weather.night;
    const lighting = sample
      ? undefined
      : daylight(settings, now.value, home.timezone, design.facing, night);
    const gear = houseEquipment(settings, home, offline.value, design, {
      now: now.value,
      measurements: measurements.value,
    });
    if (sample && !home.devices.length) return { solar: false, vehicle: false, night };
    return {
      ...gear,
      design,
      night: lighting?.night ?? night,
      lighting,
      weather: {
        ...weather,
        ...surfaceHistory(predictions.value, now.value),
        direction: weather.direction - rotation(design.facing),
      },
    };
  });
}
