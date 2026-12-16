import { describe, expect, it } from "vitest";
import { requests } from "./requests";
import { conditions, currentWeather, surfaceHistory, sceneKeys, weatherCodes } from "./weather";
import { epoch } from "./wire";

describe("weather at the house", () => {
  it("keeps all Open-Meteo phases and distinctions", () => {
    const phases = {
      none: [0, 1, 2, 3, 45, 48],
      drizzle: [51, 53, 55, 56, 57],
      rain: [61, 63, 65, 66, 67, 80, 81, 82, 95, 97],
      snow: [71, 73, 75, 85, 86],
      grains: [77],
      hail: [96, 99],
    };
    expect(
      Object.values(phases)
        .flat()
        .sort((a, b) => a - b),
    ).toEqual(Object.keys(weatherCodes).map(Number));
    const states = new Set<string>();
    for (const [precipitation, codes] of Object.entries(phases)) {
      for (const code of codes) {
        const state = conditions({ condition: "wmo:" + code });
        expect(state).toMatchObject({
          precipitation,
          storm: code >= 95,
          showers: code >= 80 && code <= 86,
          icy: [56, 57, 66, 67].includes(code),
          frost: [48, 56, 57, 66, 67].includes(code),
        });
        expect(state.fog > 0).toBe([45, 48].includes(code));
        states.add(JSON.stringify(state));
      }
    }
    expect(states.size).toBe(29);
  });

  it("recognizes Bright Sky conditions and icons with daylight as a fallback", () => {
    for (const precipitation of ["snow", "rain", "hail", "sleet"]) {
      expect(conditions({ condition: precipitation }).precipitation).toBe(precipitation);
    }
    expect(conditions({ condition: "dry" }).precipitation).toBe("none");
    expect(conditions({ condition: "thunderstorm" }).storm).toBe(true);
    expect(conditions({ condition: "wind" }).wind).toBeGreaterThan(0);
    for (const phase of ["rain", "snow"]) {
      const windy = conditions({ condition: "Wind and " + phase });
      expect(windy.wind).toBeGreaterThan(0);
      expect(windy.precipitation).toBe(phase);
    }
    expect(conditions({ condition: "fog" }).fog).toBeGreaterThan(0);
    expect(conditions({ condition: "partly-cloudy-night" })).toMatchObject({
      night: true,
      clouds: 0.55,
    });
    expect(conditions({ condition: "clear-day", irradiance: 0 }).night).toBe(true);
    expect(conditions({ condition: "cloudy", cover: 71 }).clouds).toBe(0.71);
  });

  it("combines Clear Outside and imported text with measured quantities", () => {
    const light = conditions({
      type: "Very Light Rain",
      frost: "No Frost",
      wind: 32.5,
      direction: 80,
    });
    expect(light).toMatchObject({ precipitation: "rain", frost: false, wind: 0.5, direction: 80 });
    expect(light.intensity).toBeLessThan(conditions({ type: "Light rain" }).intensity);
    expect(conditions({ type: "Rain and Snow", frost: "High" })).toMatchObject({
      precipitation: "sleet",
      frost: true,
    });
    expect(conditions({ fog: 15, visibility: 1500 }).fog).toBe(0.75);
    expect(conditions({ type: "No rain" }).precipitation).toBe("none");
    expect(conditions({ type: "Unknown", amount: 1, temperature: -2 }).precipitation).toBe("snow");
    expect(conditions({ condition: "wmo:49", amount: 2 }).precipitation).toBe("rain");
    expect(conditions({ condition: "unknown" })).toEqual(conditions());
  });

  it("recognises qualified frost reports and rejects negated labels", () => {
    for (const frost of ["Severe Frost", "Light Frost", "Moderate frost", "60%"])
      expect(conditions({ frost }).frost, frost).toBe(true);
    for (const frost of ["No Frost", "Frost-free", "without frost", "0%", "None"])
      expect(conditions({ frost }).frost, frost).toBe(false);
  });

  it("distinguishes scattered and mostly cloudy reports without numeric cover", () => {
    const cover = (condition: string) => conditions({ condition }).clouds;
    expect(cover("Scattered clouds")).toBeGreaterThan(cover("mainly clear"));
    expect(cover("Mostly cloudy")).toBeGreaterThan(cover("Scattered clouds"));
    expect(cover("Mainly cloudy")).toBe(cover("Mostly cloudy"));
    expect(cover("Mainly sunny")).toBe(cover("mainly clear"));
    expect(cover("Mostly sunny")).toBe(cover("mainly clear"));
    expect(cover("Sunny")).toBe(0);
    expect(cover("Mostly cloudy")).toBeLessThan(cover("overcast"));
    expect(conditions({ condition: "Mostly cloudy", cover: 17 }).clouds).toBe(0.17);
  });

  it("keeps probabilities, negations and missing winds distinct from reported weather", () => {
    for (const type of [
      "30% chance of rain",
      "Possible snow",
      "No showers",
      "Risk of hail",
      "Rain unlikely",
      "Rain-free",
    ]) {
      expect(conditions({ type })).toEqual(conditions());
      expect(conditions({ condition: type, amount: 0 })).toEqual(conditions());
    }
    expect(conditions({ condition: "wmo:95" })).toMatchObject({ storm: true, wind: 0 });
    expect(conditions({ frost: "Frost-free" }).frost).toBe(false);
    expect(conditions({ type: "Thunderstorm without hail" })).toMatchObject({
      precipitation: "rain",
      storm: true,
    });
    expect(conditions({ condition: "wmo:99", wind: 13, direction: 100 })).toMatchObject({
      precipitation: "hail",
      wind: 0.2,
      direction: 100,
    });
  });

  it("uses the current hour across an offset change and drops expired or missing rows", () => {
    const series = {
      weather_condition: {
        data: { "2026-10-25T02:00:00+01:00": "hail", "2026-10-25T02:00:00+02:00": "rain" },
      },
      weather_ghi: { data: { "2026-10-25T00:00:00Z": 0, "2026-10-25T01:00:00Z": null } },
    };
    expect(currentWeather(series, epoch("2026-10-25T00:59:59Z")!)).toMatchObject({
      precipitation: "rain",
      night: true,
    });
    expect(currentWeather(series, epoch("2026-10-25T01:00:00Z")!)).toMatchObject({
      precipitation: "hail",
      night: undefined,
    });
    expect(currentWeather(series, epoch("2026-10-25T02:00:00Z")!)).toEqual(conditions());
  });

  it("lingers after a cold shower, melts in sunlight and forgets gaps and future rows", () => {
    const now = epoch("2026-02-01T12:15:00Z")!;
    const hour = "2026-02-01T12:00:00Z";
    const earlier = "2026-02-01T11:00:00Z";
    const later = "2026-02-01T13:00:00Z";
    const conditions = {
      weather_condition: { data: { [earlier]: "wmo:75", [hour]: "wmo:0", [later]: "wmo:65" } },
    };
    const cold = surfaceHistory({ ...conditions, weather_temp_air: { data: { [hour]: -4 } } }, now);
    expect(cold.snow).toBeGreaterThan(0.5);
    expect(cold.wet).toBe(0);
    const warm = surfaceHistory(
      {
        ...conditions,
        weather_temp_air: { data: { [hour]: 18 } },
        weather_ghi: { data: { [hour]: 860 } },
      },
      now,
    );
    expect(warm.snow).toBeLessThan(cold.snow);
    expect(warm.wet).toBeGreaterThan(0);
    const rain = surfaceHistory(
      { weather_condition: { data: { [earlier]: "rain", [hour]: "dry" } } },
      now,
    );
    expect(rain.wet).toBeGreaterThan(0);
    expect(
      surfaceHistory({ weather_condition: { data: { [earlier]: "rain", [later]: "snow" } } }, now),
    ).toEqual({ wet: 0, snow: 0 });
  });

  it("requests only advertised weather series for configured providers", () => {
    const config = { weather: { provider: "OpenMeteo" } };
    expect(requests({}, [], sceneKeys).predictions).toEqual([]);
    expect(requests(config, [], sceneKeys).predictions).toEqual(sceneKeys);
    expect(requests(config, [], ["weather_ghi", "unrecognized"]).predictions).toEqual([
      "weather_ghi",
    ]);
  });
});
