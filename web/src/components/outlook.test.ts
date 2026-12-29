import { expect, it } from "vitest";
import { dayRange, deviation, outlookChart } from "./outlook";

const hour = 3_600_000;
const price = {
  unit: "ct/kWh",
  price: [
    [0, 20],
    [hour, 40],
    [2 * hour, 30],
  ] as [number, number][],
  band: [{ time: 2 * hour, p10: 10, p25: 20, p50: 30, p75: 35, p90: 40 }],
  estimated_from: 2 * hour,
  daily: [],
};

it("draws the known price, the estimate and its range", () => {
  const chart = outlookChart(price, [-hour, hour])!;
  expect(chart.ticks.map(({ value }) => value)).toEqual([0, 10, 20, 30, 40]);
  expect(chart.known).toMatch(/^M0 50H33\.3+\d*V0H66\.6/);
  expect(chart.estimated).toMatch(/^M66\.6\d* 25H100$/);
  expect(chart.wide).toMatch(/^M66\.6\d* 0H100V75H66\.6\d*Z$/);
  expect(chart.days).toEqual([{ day: hour, at: expect.closeTo(33.3, 1) }]);
  expect(outlookChart({ ...price, band: null }, [])).toBeNull();
});

it("draws the real length of the points and the estimates after the last price", () => {
  const quarter = hour / 4;
  const chart = outlookChart(
    {
      ...price,
      price: [0, 1, 2, 3].map((index) => [index * quarter, 20] as [number, number]),
      estimate_beyond_horizon: [
        [hour, 30],
        [2 * hour, 40],
        [3 * hour, 40],
      ],
      estimated_from: 2 * quarter,
      band: [1, 2, 3].map((at) => ({
        time: at * hour,
        p10: 0,
        p25: 10,
        p50: 30,
        p75: 35,
        p90: 40,
      })),
    },
    [],
  )!;
  expect(chart.known).toBe("M0 50H6.25V50H12.5");
  expect(chart.estimated).toBe("M12.5 50H18.75V50H25V25H50V0H75V0H100");
  expect(chart.wide).toMatch(/^M25 0H50/);
  // One outline for the three hours, there along the upper ends and back along the lower ones.
  expect(chart.wide).toBe("M25 0H50V0H75V0H100V100H75V100H50V100H25Z");
  // A single estimate lasts an hour as well.
  const single = outlookChart(
    {
      ...price,
      price: [0, 1, 2, 3].map((index) => [index * quarter, 20]),
      estimate_beyond_horizon: [[hour, 30]],
      estimated_from: null,
      band: [{ ...price.band[0]!, time: hour }],
    },
    [],
  )!;
  expect(single.estimated).toMatch(/H100$/);
  expect(single.wide).toBe("M50 0H100V75H50Z");
});

it("gives the range of the estimates of one day", () => {
  const band = [0, 1, 2].map((at) => ({
    time: at,
    p10: 9 - at,
    p25: 19 - at,
    p50: 20,
    p75: 21 + at,
    p90: 31 + at,
  }));
  expect(dayRange(band, (at) => at < 2)).toEqual({
    wide: { low: 8, high: 32 },
    narrow: { low: 18, high: 22 },
  });
  expect(dayRange(band, () => false)).toBeNull();
  expect(dayRange(null, () => true)).toBeNull();
});

it("compares the days that have both values", () => {
  const energy = (forecast_kwh: number, measured_kwh: number) => ({
    forecast_kwh,
    measured_kwh,
    mean_abs_error_w: 0,
    bias_w: 0,
    samples: 24,
  });
  const days = [
    { day: 0, pv: energy(10, 8), load: null },
    { day: 1, pv: energy(10, 10) },
  ];
  expect(deviation(days, "pv")).toBeCloseTo(-10);
  expect(deviation(days, "load")).toBeNull();
});
