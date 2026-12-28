import { expect, it } from "vitest";
import { deviation, outlookChart } from "./outlook";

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
