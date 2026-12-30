import { describe, expect, it } from "vitest";
import configured from "../fixtures/config-configured.json";
import fresh from "../fixtures/config-default.json";
import SettingRow from "../SettingRow.vue";
import { catalog, entryAt, isWhole } from "../catalog";
import { resultsOf } from "../pickers/members";
import { kindOf, nodeAt, problemsAt, resolve, type Path, type SchemaNode } from "../schema";
import { renderSetting } from "../testpage";
import JsonControl from "./JsonControl.vue";
import ListControl from "./ListControl.vue";
import { exampleFor, readImport, seriesFor } from "./importdata";
import { controlFor } from "./index";
import { resample } from "./levels";
import { knownZone, localOf, storedMoment } from "./moments";
import { linesOf, pointProblem, sorted } from "./points";
import {
  allDay,
  gapOf,
  isAlways,
  lengthOf,
  overruled,
  periodsOf,
  windowsOf,
  withDays,
  withEnd,
  withStart,
  type Stored,
} from "./windows";

describe("the control of a setting", () => {
  /** Every setting that can be written, with one entry in every list, map and part of a union. */
  function settings(path: Path = [], seen: readonly string[] = []): Path[] {
    const node = path.length ? nodeAt(path) : { props: rootProps() };
    if (!node || node.readOnly) return [];
    const resolved = resolve(node);
    const own = path.length ? [path] : [];
    if (path.length && isWhole(entryAt(path))) return own;
    // A schema that contains itself ends here.
    const name = node.ref ?? "";
    if (name && seen.filter((item) => item === name).length > 1) return own;
    const keys = [resolved, ...(resolved.anyOf ?? []).map((part) => resolve(part))].flatMap(
      (part) => [
        ...Object.keys(part.props ?? {}),
        ...(part.map ? ["x"] : []),
        ...(part.items ? ["0"] : []),
      ],
    );
    return [
      ...own,
      ...[...new Set(keys)].flatMap((key) => settings([...path, key], [...seen, name])),
    ];
  }
  const rootProps = (): Record<string, SchemaNode> =>
    Object.fromEntries(Object.keys(fresh).map((key) => [key, nodeAt([key])!]));

  it("is never raw JSON and never a bare list of numbers", () => {
    const all = settings();
    expect(all.length).toBeGreaterThan(500);
    const raw = all.filter((path) => {
      const node = resolve(nodeAt(path)!);
      const control = controlFor(node, entryAt(path));
      return (
        control === JsonControl ||
        (control === ListControl && ["number", "integer"].includes(kindOf(node.items ?? {})))
      );
    });
    expect(raw.map((path) => path.join("/"))).toEqual([]);
  });

  it("says the stored value in plain words", async () => {
    const said = async (path: string, value: unknown, locale: "en" | "de" = "de") => {
      const html = await renderSetting(
        SettingRow,
        { path: path.split("/") },
        { base: configured, edits: { [path]: value }, locale },
      );
      // The text without the tags around it.
      return html.replaceAll(/<[^>]+>/g, " ").replaceAll(/\s+/g, " ");
    };
    const night = { start_time: "22:00:00.000000", duration: "8 hours", value: 0.24 };
    const windows = "elecprice/elecpricefixed/elecprice_marketprice_amt_kwh/windows";
    const list = [0, 1, 2, 3, 4].map((day_of_week) => ({ ...night, day_of_week }));
    expect(await said(windows, list)).toContain("Mo-Fr, 22:00 bis 06:00: 24 ct/kWh");
    expect(await said(windows, [{ ...allDay, value: 0.3 }])).toContain("30 ct/kWh");
    expect(
      await said("devices/inverters/inverter1/profile_adjustment/dc_to_ac_efficiency_curve", [
        [0.1, 0.9],
        [1, 0.96],
      ]),
    ).toContain("10 %: 90 %; 100 %: 96 %");
    expect(await said("pvforecast/planes/0/surface_azimuth", 180)).toContain("Süden, 180°");
    expect(await said("devices/batteries/bat1/charge_rates", [0, 0.5, 1], "en")).toContain(
      "0 %, 50 %, 100 %",
    );
    expect(
      await said(
        "pvforecast/pvforecastimport/import_json",
        JSON.stringify({ pvforecast_ac_power: Array.from({ length: 48 }, (_, i) => i * 100) }),
        "en",
      ),
    ).toContain("48 hourly values from now on: solar power 0 to 4.7 kW");
  });
});

describe("time windows", () => {
  const at = (start_time: string, end_time: string, rest: Stored = {}): Stored => ({
    start_time,
    duration: "PT0S",
    end_time,
    ...rest,
  });
  const week = [0, 1, 2, 3, 4];

  it("become sentences and the same list again", () => {
    const lists: Stored[][] = [
      week.map((day_of_week) => at("22:00", "06:00", { day_of_week, value: 1, later: "kept" })),
      [6, 5].map((day_of_week) => at("22:00", "06:00", { day_of_week })),
      [at("1:00", "2:00", { day_of_week: "Monday" }), at("1:00", "2:00", { day_of_week: 0 })],
      [at("1:00", "2:00", { day_of_week: "someday", locale: "xx" }), at("bad", "worse")],
      [1, 2].flatMap((month) =>
        [0, 1].map((day_of_week) => at("1:00", "2:00", { day_of_week, month })),
      ),
      [
        at("1:00", "2:00", { day_of_week: 0, month: 1 }),
        at("1:00", "2:00", { day_of_week: 1, month: 2 }),
      ],
      [at("1:00", "2:00"), at("1:00", "2:00", { day_of_week: 2 })],
    ];
    for (const list of lists) expect(windowsOf(periodsOf(list))).toEqual(list);
    expect(lists.map((list) => periodsOf(list).length)).toEqual([1, 1, 2, 2, 1, 2, 2]);
  });

  it("last until the later end, over midnight if it is not after the start", () => {
    expect(lengthOf(at("22:00", "06:00"))).toBe(8 * 3600);
    expect(lengthOf(at("00:00", "00:00"))).toBe(86_400);
    expect(lengthOf({ start_time: "06:00", duration: "2 hours 30 minutes" })).toBe(9000);
    expect(lengthOf({ start_time: "06:00", duration: "PT4H", end_time: "08:00" })).toBe(4 * 3600);
    expect(lengthOf({ start_time: "06:00", duration: "soon" })).toBeNull();
  });

  it("change only what somebody edits", () => {
    const [period] = periodsOf(
      week.map((day) => at("22:00", "06:00", { day_of_week: day, value: 1 })),
    );
    const weekend = withDays(period!, [4, 5]);
    expect(weekend.windows[0]).toBe(period!.windows[4]);
    expect(weekend.windows[1]).toEqual(at("22:00", "06:00", { day_of_week: 5, value: 1 }));
    expect(withDays(period!, [0, 1, 2, 3, 4, 5, 6]).windows).toEqual([
      at("22:00", "06:00", { day_of_week: null, value: 1 }),
    ]);
    const [stored] = periodsOf([{ start_time: "22:00:00.000000", duration: "8 hours" }]);
    expect(withStart(stored!, 23 * 3600).windows[0]).toEqual({
      start_time: "23:00:00.000000",
      duration: "PT0S",
      end_time: "06:00:00.000000",
    });
    expect(lengthOf(withEnd(stored!, 7 * 3600).windows[0]!)).toBe(9 * 3600);
  });

  it("tell what they leave open and which one counts", () => {
    const day = at("06:00", "22:00", { value: 2 });
    expect(gapOf([day])).toEqual({ from: 0, until: 360, month: null });
    expect(gapOf([day, { ...allDay, value: 1 }])).toBeNull();
    expect(gapOf([{ ...allDay, month: 1 }])?.month).toBe(2);
    expect(overruled(periodsOf([day, { ...allDay, value: 1 }]))).toEqual([1]);
    expect(overruled(periodsOf([day, at("22:00", "06:00", { value: 1 })]))).toEqual([]);
    expect(isAlways(periodsOf([allDay])[0]!)).toBe(true);
  });
});

describe("moments", () => {
  it("are local at home, with the offset of that day", () => {
    const zone = "Europe/Berlin";
    expect(localOf("2026-07-16T05:00:00Z", zone)).toBe("2026-07-16T07:00");
    expect([zone, "Europe/Berli", null].map(knownZone)).toEqual([zone, null, null]);
    expect(localOf("2026-07-16T07:00:00", zone)).toBe("2026-07-16T07:00");
    expect(storedMoment("2026-07-16T07:00", zone, null)).toBe("2026-07-16T07:00:00+02:00");
    expect(storedMoment("2026-01-16T07:00", zone, null)).toBe("2026-01-16T07:00:00+01:00");
    // Untouched text stays, and a pair is either with or without an offset.
    expect(storedMoment("2026-07-16T07:00", zone, "2026-07-16T05:00:00Z")).toBe(
      "2026-07-16T05:00:00Z",
    );
    expect(storedMoment("2026-07-16T07:00", zone, null, "2026-07-15T07:00:00")).toBe(
      "2026-07-16T07:00:00",
    );
  });
});

describe("tables", () => {
  it("are sorted and checked as the server does", () => {
    const curve = ["dc_to_ac_efficiency_curve"];
    const points = [
      [1, 0.96],
      [0.1, 0.9],
    ];
    expect(sorted(points, ["0", "1"])).toEqual(points.toReversed());
    expect(pointProblem(curve, points, ["0", "1"])).toBeNull();
    expect(pointProblem(curve, [[1, 0.96]], ["0", "1"])).toBe("twoPoints");
    expect(pointProblem(curve, [...points, [null, 1]], ["0", "1"])).toBe("incomplete");
    const steps = [
      [50, 0.1],
      [80, 0.2],
    ];
    expect(pointProblem(["soc_value_steps"], steps, ["0", "1"])).toBe("rising");
    const cop = [35, 55].map((flow) => ({ outdoor: 7, flow, cop: 4 }));
    expect(linesOf(cop, ["outdoor", "flow", "cop"]).map(({ group }) => group)).toEqual([35, 55]);
    expect(resample([0, 20], 4)).toEqual([0, 10, 20, 10]);
  });
});

describe("own forecasts as text", () => {
  const series = seriesFor(["pvforecast", "pvforecastimport", "import_json"]);
  const code = (data: unknown) => {
    const reading = readImport(typeof data === "string" ? data : JSON.stringify(data), series);
    return "problem" in reading ? reading.problem.code : "fine";
  };
  it("have an example that passes the check, and mistakes are named", () => {
    const key = series[0]!.key;
    expect(code(exampleFor(series))).toBe("fine");
    expect(code({ [key]: [1, 2], interval: "15 minutes" })).toBe("fine");
    expect(code({ [key]: [1, 2], interval: "7 minutes" })).toBe("interval");
    expect(code("{")).toBe("syntax");
    expect(code([1, 2])).toBe("form");
    expect(code({ price: [1] })).toBe("unknown");
    expect(code({ [key]: ["1"] })).toBe("fine");
    expect(code({ [key]: ["much"] })).toBe("values");
    expect(code({ [key]: [1], [series[1]!.key]: [1, 2] })).toBe("lengths");
  });
  it("and unfinished tables stop the save", () => {
    const own = ["pvforecast", "pvforecastimport", "import_json"];
    const curve = "devices/inverters/a/profile_adjustment/dc_to_ac_efficiency_curve".split("/");
    const text = JSON.stringify({ [series[0]!.key]: ["much"] });
    expect(problemsAt(own, text).map(({ problem }) => problem.code)).toEqual(["import.values"]);
    expect(problemsAt(own, exampleFor(series))).toEqual([]);
    expect(problemsAt(curve, [[1, 0.96]])[0]?.problem.code).toBe("points.twoPoints");
  });
});

it("offers the plan results of the devices that have them", () => {
  const patterns = Object.keys(catalog["adapter/mqtt/solution_keys"]!.options!);
  const found = resultsOf([{ id: "bat1", kind: "batteries" }], patterns);
  expect(found).toEqual(expect.arrayContaining(["costs_amt", "bat1_soc_factor"]));
  expect(found.join()).not.toMatch(/<device>|bat1_run_op|bat1_fault/);
});
