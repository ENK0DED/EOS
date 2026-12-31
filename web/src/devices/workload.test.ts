import { expect, it } from "vitest";
import { devicesMessages } from "./messages";
import { workloadNote } from "./workload";

// The sentences of rust/crates/eos-optimization/src/workload.rs.
const sentences = {
  slots:
    "Planning 700 control slots and 96 tail slots may be slow. Shorten optimization.horizon_hours or optimization.tail_horizon_hours.",
  forecast: "Each live forecast needs 1500 slots. Reduce prediction.hours to limit memory use.",
  cycles:
    "Home appliances require 19200 cycle-slot combinations. Reduce num_cycles or shorten optimization.horizon_hours to speed up scheduling.",
  omitted: "Heat source hp.1 will be omitted. Set its maximum power.",
  horizon: "prediction.hours=24 must be at least optimization.horizon_hours=48 for live forecasts.",
  count:
    "devices.home_appliances.dish.washer has 0 effective cycles. Set num_cycles or cycle_time_windows to give 1 to 4096 cycles.",
  work: "devices.home_appliances.dishwasher requires 4000 effective cycles × 700 control slots = 2800000 cycle-slot combinations. The maximum per appliance is 1000000. Reduce num_cycles, cycle_time_windows or optimization.horizon_hours.",
};

it("knows each sentence about the size of a run and fills its text", () => {
  for (const [key, sentence] of Object.entries(sentences)) {
    const note = workloadNote(sentence);
    expect(note?.key).toBe(key);
    expect(note?.detail).toBe(key === "omitted" ? "Set its maximum power." : undefined);
    // Every place in the text has its value, in both languages.
    const given = ["name", ...Object.keys(note!.numbers)];
    for (const { run } of Object.values(devicesMessages))
      for (const [, place] of run.work[key as keyof typeof run.work].matchAll(/\{(\w+)\}/g))
        expect(given).toContain(place);
  }
  expect(workloadNote(sentences.omitted)).toEqual({
    key: "omitted",
    device: "hp.1",
    detail: "Set its maximum power.",
    numbers: {},
  });
  expect(workloadNote(sentences.count)).toMatchObject({
    device: "dish.washer",
    numbers: { count: 0 },
  });
  expect(workloadNote("Something new.")).toBeNull();
  // Advice that this page does not know stays with its sentence.
  const more = "Each live forecast needs 1500 slots. Only offline forecasts are available.";
  expect(workloadNote(more)).toMatchObject({ key: "forecast", detail: more });
});
