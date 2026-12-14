import { Effect } from "effect";
import { NetworkError } from "./errors";
import { it, expect } from "vitest";
import { pages, ranges, transfer } from "./exchange";
it("validates the last value before returning pages", () => {
  const first = ["2026-01-01T01:00:00+01:00", 0];
  for (const bad of [
    ["2026-01-01T00:00:00Z", 2],
    ["2026-02-29T00:00:00Z", 1],
    ["2026-02-01T00:00:00", 2],
    ["2026-02-01T00:00:00Z", null],
  ])
    expect(() => pages([first, bad])).toThrow("Row 2");
  expect(pages([first, ["2026-01-02T00:00:00Z", -2]])).toHaveLength(2);
});
it("bounds both time and row count across clock changes", () => {
  const spans = ranges("2026-10-25T00:00:00+02:00", "2026-10-26T00:00:00+01:00");
  expect(spans).toHaveLength(2);
  expect(spans[0]![1]).toBe(spans[1]![0]);
  expect(
    pages(Array.from({ length: 2001 }, (_, i) => [new Date(i * 1000).toISOString(), i])).map(
      (p) => p.length,
    ),
  ).toEqual([2000, 1]);
});

it("stops a three-page transfer when the second reply is lost", async () => {
  const calls: string[] = [];
  const result = await transfer(
    [
      [["a", 1]],
      [
        ["b", 2],
        ["c", 3],
      ],
      [["d", 4]],
    ],
    (rows) => {
      calls.push(rows[0]![0]);
      return calls.length === 2
        ? Effect.fail(new NetworkError({ method: "PUT", url: "test", status: 0, message: "lost" }))
        : Effect.void;
    },
    (program) => Effect.runPromise(program.pipe(Effect.catch(() => Effect.succeed(undefined)))),
    () => {},
  );
  expect(calls).toEqual(["a", "b"]);
  expect(result).toEqual({ confirmed: 1, uncertain: ["b", "c"], unsent: 1 });
});

it("checks export bounds after normalizing offsets, including the last allowed second", () => {
  const start = "2024-01-01T00:00:00Z";
  expect(ranges(start, "2025-01-01T01:00:00+01:00")).toHaveLength(366);
  for (const end of ["2024-01-01T01:00:00+01:00", "2025-01-01T01:00:01+01:00"])
    expect(() => ranges(start, end)).toThrow("366 days");
});

it("refuses empty and oversized files before inspecting any rows", () => {
  const oversized: unknown[] = [];
  oversized.length = 200_001;
  for (const file of [[], oversized]) expect(() => pages(file)).toThrow("1–200,000 rows");
});

it("counts every page as unsent when another write already owns the queue", async () => {
  const result = await transfer(
    [[["a", 1]], [["b", 2]]],
    () => {
      throw new Error("unexpected send");
    },
    async () => undefined,
    () => {
      throw new Error("unexpected progress");
    },
  );
  expect(result).toEqual({ confirmed: 0, uncertain: null, unsent: 2 });
});
