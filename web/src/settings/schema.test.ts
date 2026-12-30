import { providerPaths } from "./providerpaths";
import { describe, expect, it } from "vitest";
import fresh from "./fixtures/config-default.json";
import { getAt } from "./draft";
import {
  check,
  entryFor,
  keyField,
  kindOf,
  nodeAt,
  problemsAt,
  problemsOf,
  providerSettings,
  rootNode,
  schema,
  template,
  usesPlanes,
} from "./schema";
import { generate, repositoryRoot } from "./schemagen";
import { withOwnSeparator } from "./units";

describe("schema.json", () => {
  it("is generated from the native openapi.json and provider sources", () => {
    expect(generate(repositoryRoot)).toEqual(schema);
  });

  it("offers only SQLite and disabled storage", () => {
    const node = nodeAt(["database", "provider"])!;
    expect(node.enum).toEqual(["SQLite", "NoDB"]);
    expect(check(node, "LMDB")).toEqual({ code: "choice" });
  });

  it("knows every section and value of a recorded configuration answer", () => {
    expect(Object.keys(rootNode().props ?? {}).sort()).toEqual(Object.keys(fresh).sort());
    const missing: string[] = [];
    const walk = (value: unknown, path: string[]) => {
      if (path.length > 0 && !nodeAt(path)) missing.push(path.join("/"));
      if (value && typeof value === "object" && !Array.isArray(value) && path.length < 3) {
        for (const [key, item] of Object.entries(value)) walk(item, [...path, key]);
      }
    };
    walk(fresh, []);
    expect(missing).toEqual([]);
  });
});

describe("kinds", () => {
  it.each([
    [["general", "latitude"], "number"],
    [["general", "config_save_interval_sec"], "integer"],
    [["general", "config_save_mode"], "enum"],
    [["ems", "mode"], "enum"],
    [["pvforecast", "provider"], "string"],
    [["pvforecast", "planes"], "list"],
    [["devices", "batteries"], "map"],
    [["devices", "batteries", "bat0"], "object"],
    [["devices", "grid_connection"], "object"],
    [["adapter", "provider"], "list"],
    [["feedintariff", "direct_marketing_enabled"], "boolean"],
  ] as const)("edits %j as %s", (path, kind) => {
    expect(kindOf(nodeAt(path)!)).toBe(kind);
  });

  it("marks computed fields read-only", () => {
    expect(nodeAt(["general", "timezone"])?.readOnly).toBe(true);
    expect(nodeAt(["devices", "batteries", "x", "effective_nominal_capacity_wh"])?.readOnly).toBe(
      true,
    );
    expect(nodeAt(["general", "latitude"])?.readOnly).toBeUndefined();
  });
});

describe("check", () => {
  it("bounds the price lookback independently of SQLite retention", () => {
    const window = nodeAt(["prediction", "price_lookback_days"])!;
    expect(window.default).toBe(35);
    expect(check(window, 1)).toBeNull();
    expect(check(window, 365)).toBeNull();
    expect(check(window, 0)).toEqual({ code: "min", limit: 1 });
    expect(check(window, 366)).toEqual({ code: "max", limit: 365 });
    expect(check(window, 1.5)).toEqual({ code: "integer" });
    expect(check(window, null)).toEqual({ code: "required" });
    expect(nodeAt(["prediction", "keep_price_history"])).toMatchObject({
      type: "boolean",
      default: false,
    });
  });

  it("applies the bounds of the schema before a write", () => {
    const latitude = nodeAt(["general", "latitude"])!;
    expect(check(latitude, 48.1)).toBeNull();
    expect(check(latitude, 91)).toEqual({ code: "max", limit: 90 });
    expect(check(nodeAt(["general", "config_save_interval_sec"])!, 1.5)).toEqual({
      code: "integer",
    });
    expect(check(nodeAt(["ems", "mode"])!, "SOMETIMES")).toEqual({ code: "choice" });
    expect(check(nodeAt(["general", "timezone_override"])!, null)).toBeNull();
  });

  it("finds problems deep in a written value", () => {
    const planes = nodeAt(["pvforecast", "planes"]);
    expect(
      problemsOf(planes, [{ surface_tilt: 30, surface_azimuth: 180 }], ["pvforecast", "planes"]),
    ).toEqual([]);
    // What the server refuses although the schema allows it.
    const missing = (path: string, value: unknown) =>
      problemsAt(path.split("/"), value).map((item) => item.path.at(-1));
    const appliance = "devices/home_appliances/dryer";
    const run = { consumption_wh: null, duration_h: null };
    expect(missing(appliance, run)).toEqual(["consumption_wh", "duration_h"]);
    expect(missing(appliance, { ...run, load_profile_power_w: [1000] })).toEqual([]);
    expect(missing(`${appliance}/load_profile_power_w`, [-50, 100])).toHaveLength(1);
    expect(missing("optimization/penalties", { ev_soc_miss: -1 })).toHaveLength(1);
    expect(missing("optimization/penalties", { ev_soc_miss: "2" })).toEqual([]);
    expect(missing("optimization/penalties", { ev_soc_miss: 0 })).toEqual([]);
    expect(missing("measurement/channels/meter", { quantity: "power", unit: "W" })).toEqual([
      "integration_method",
      "max_gap_seconds",
    ]);
    expect(missing("thermal/zones/living", { enabled: true })).toContain("model_reference");
    const gains = { room_loss_per_hour: null, heat_gain_kelvin_per_kwh: null };
    const building = { ...gains, room_mass_exchange_per_hour: 0.4, mass_capacity_ratio: 8 };
    expect(missing("thermal/zones/living/model_parameters", building)).toEqual(Object.keys(gains));
    // What a heat distribution only takes together.
    const heating = "thermal/zones/living/distribution";
    const wrong = (path: string, value: unknown) =>
      problemsAt(path.split("/"), value)
        .filter(({ problem }) => problem.code.startsWith("together."))
        .map(({ path: at, problem }) => `${at.slice(4).join("/")} ${problem.code.slice(9)}`);
    const tank = (...values: (number | null)[]) => ({
      transfer_conductance_w_per_k: values[0],
      transfer_mass_flow_kg_per_s: values[1],
      fluid_specific_heat_j_per_kg_k: values[2],
    });
    const [ways, water] = ["buffer/transfer", "buffer/fluid_specific_heat_j_per_kg_k"];
    for (const [values, found] of [
      [[null, null, null], [`${ways}_conductance_w_per_k either`]],
      [[1, 1, 4190], [`${ways}_mass_flow_kg_per_s both`]],
      [[null, 0, null], [`${water} needed`]],
      [[1, null, 4190], [`${water} unused`]],
      [[null, 1, 4190], []],
      [[1, null, null], []],
    ] as const)
      expect(wrong(`${heating}/buffer`, tank(...values))).toEqual(found);
    expect(wrong(heating, { kind: "water", source_mass_flow_kg_per_s: 1 })).toHaveLength(1);
    const fan = (usual: string, ...names: string[]) => ({
      kind: "air",
      fan_levels: names.map((level_id) => ({ level_id, conductance_w_per_k: 1 })),
      default_fan_level_id: usual,
    });
    expect(wrong(heating, fan("low", "low", "high"))).toEqual([]);
    expect(wrong(heating, fan("low", "high", "high"))).toEqual([
      "fan_levels/1/level_id taken",
      "default_fan_level_id gone",
    ]);
    expect(wrong(heating, fan(" ", " "))).toEqual(["fan_levels/0/level_id blank"]);
    // Sensors and values of a room that do not fit the way its heat reaches it.
    const room = (kind: string | null, own: object) =>
      problemsAt(["thermal", "zones", "living"], { distribution: kind && { kind }, ...own })
        .filter(({ problem }) => problem.code === "together.unfit")
        .map(({ path: at }) => at.at(-1));
    const probe = (place: string) => ({
      distribution_measurements: { [`${place}_temperature_measurement_key`]: "probe" },
    });
    expect(room("water", probe("buffer"))).toEqual(["buffer_temperature_measurement_key"]);
    expect(room("water", probe("emitter"))).toEqual([]);
    expect(room("air", probe("water"))).toHaveLength(1);
    expect(room(null, probe("air"))).toHaveLength(1);
    expect(room("air", { ...probe("air"), distribution_observer: {} })).toHaveLength(1);
    expect(room("air", { model_parameters: { electric_gain_kelvin_per_kwh: 1 } })).toHaveLength(1);
    expect(room(null, { state_room_observation_window_seconds: 600 })).toEqual([]);
    // An empty limit is none, a left out one has its default.
    const battery = { profile_adjustment: { max_charge_power_w: 40 } };
    expect(missing("devices/batteries/bat1", { ...battery, min_charge_power_w: null })).toEqual([]);
    expect(missing("devices/batteries/bat1", battery)).toEqual(["max_charge_power_w"]);
    expect(missing("devices/batteries/bat1", { min_soc_percentage: 101 })).toContain(
      "max_soc_percentage",
    );
    const absence = (start: string, end: string) => missing("presence/absences/0", { start, end });
    expect(absence("2026-12-30T10:00:00+01:00", "2026-12-30T09:30:00Z")).toEqual([]);
    expect(absence("2026-12-30T10:00:00+01:00", "2026-12-30T08:30:00Z")).toEqual(["end"]);
    expect(absence("2027-03-14T02:45:00", "2027-03-14 03:15:00")).toEqual([]);
    const found = problemsOf(nodeAt(["general"]), { latitude: 200 }, ["general"]);
    expect(found).toEqual([{ path: ["general", "latitude"], problem: { code: "max", limit: 90 } }]);
  });
});

describe("template", () => {
  it("creates a new device from its required, writable fields", () => {
    expect(template(nodeAt(["devices", "batteries", "x"])!)).toEqual({});
    expect(entryFor(nodeAt(["devices", "batteries"])!, "bat0")).toEqual({ device_id: "bat0" });
    expect(entryFor(nodeAt(["devices", "heat_sources"])!, "hp")).toMatchObject({ device_id: "hp" });
    expect(entryFor(nodeAt(["thermal", "zones"])!, "living")).toMatchObject({ zone_id: "living" });
    expect(keyField(nodeAt(["measurement", "channels"])!)).toBeNull();
    expect(template(nodeAt(["pvforecast", "planes", "0"])!)).toEqual({});
  });
});

describe("providers", () => {
  it("knows which providers compute the solar forecast from planes", () => {
    for (const id of ["PVForecastAkkudoktor", "PVForecastAdaptiveAkkudoktor", "PVForecastPVLib"]) {
      expect(usesPlanes(id)).toBe(true);
    }
    for (const id of ["PVForecastImport", "PVForecastHomeAssistant", "PVForecastVrm", null]) {
      expect(usesPlanes(id)).toBe(false);
    }
  });

  it("names the settings each provider reads", () => {
    const paths = (id: string) =>
      providerSettings(id, ["pvforecast", "load", "elecprice", "feedintariff"]);
    expect(paths("PVForecastAkkudoktor")).toEqual([["pvforecast", "akkudoktor"]]);
    expect(paths("LoadAkkudoktorAdjusted")).toEqual([["load", "loadakkudoktor"]]);
    expect(paths("ElecPriceTibber")).toEqual([["elecprice", "tibber"]]);
    expect(paths("FeedInTariffTibber")).toEqual([["elecprice", "tibber"]]);
    expect(paths("ElecPriceAkkudoktor")).toEqual([]);
  });

  it("offers every provider id the server lists", () => {
    for (const section of [
      "pvforecast",
      "load",
      "elecprice",
      "feedintariff",
      "elecfee",
      "weather",
    ]) {
      const listed = getAt(fresh, [section, "providers"]) as string[];
      for (const id of listed) expect(Object.keys(schema.providers)).toContain(id);
    }
  });
});

describe("collection drafts", () => {
  it("copies defaults and keeps required writable fields editable", () => {
    const list = nodeAt(["pvforecast", "akkudoktor", "weather_models"])!;
    const items = template(list) as string[];
    expect(items).toEqual(["best_match"]);
    items.pop();
    expect(check(list, items)).toEqual({ code: "minItems", limit: 1 });
    expect(check(list, template(list))).toBeNull();
    const entry = nodeAt(["presence", "absences", "0"])!;
    expect(template(entry)).toEqual({ start: entry.props!.start!.example });
    expect(problemsOf(entry, {})).toEqual([{ path: ["start"], problem: { code: "required" } }]);
    expect(check(nodeAt(["presence", "absences"])!, Array(32))).toBeNull();
  });

  it("leaves missing values for the editor and respects masks and nulls", () => {
    const entry = {
      type: "object",
      required: ["name", "token", "computed"],
      props: {
        name: { type: "string", minLength: 1 },
        token: { type: "string", minLength: 5 },
        computed: { type: "string", readOnly: true },
      },
    } as const;
    const node = { ...entry, required: [...entry.required] };
    expect(template(node)).toEqual({ name: "", token: "" });
    expect(problemsOf(node, { name: "", token: "***" })).toEqual([
      { path: ["name"], problem: { code: "minLength", limit: 1 } },
    ]);
    expect(check({ type: "string", maxLength: 1 }, "🌞")).toBeNull();
    const block = nodeAt(["thermal", "electric_power_block_seconds"])!;
    expect(check(block, null)).toBeNull();
    expect(check(block, 900)).toBeNull();
    expect(check(block, 1800)).toBeNull();
    expect(check(block, 901)).toEqual({ code: "step", limit: 900 });
  });
});

it("inherits settings in any file order and overrides only directly used sections", () => {
  const sources = [
    'class Child(Middle):\n    def provider_id(self): return "ChildID"\n    x = self.config.pvforecast.provider',
    'class Middle(Parent):\n    def provider_id(self): return "MiddleID"\n    x = self.config.elecprice.tibber',
    'class Parent(Base):\n    def provider_id(self): return "ParentID"\n    x = (self.config.elecprice.provider, self.config.pvforecast.planes, self.config.unknown.field)',
  ];
  for (const order of [sources, [...sources].reverse()]) {
    expect(providerPaths(order, schema.defs)).toEqual({
      ChildID: ["elecprice/tibber", "pvforecast/planes", "pvforecast/provider"],
      MiddleID: ["elecprice/tibber", "pvforecast/planes"],
      ParentID: ["elecprice/provider", "pvforecast/planes"],
    });
  }
});

it("refuses blank text entries but keeps an empty penalty distinct from null", () => {
  const penalties = nodeAt(["optimization", "penalties"]);
  expect(problemsOf(penalties, { custom: "" })).toEqual([]);
  const units = nodeAt(["measurement", "load_emr_keys"]);
  expect(problemsOf(units, ["meter", " "])).toEqual([
    { path: ["1"], problem: { code: "required" } },
  ]);
  expect(problemsOf(penalties, { custom: null })).toEqual([
    { path: ["custom"], problem: { code: "required" } },
  ]);
});

it("refuses own forecast data that nobody can read", () => {
  const path = ["pvforecast", "pvforecastimport", "import_json"];
  expect(problemsAt(path, "{ 1,5 }")).toEqual([{ path, problem: { code: "json" } }]);
  // The server also takes the text in quotes.
  for (const text of [`'{"pvforecast_ac_power": [1]}'`, '{"data": {}}', "", null])
    expect(problemsAt(path, text)).toEqual([]);
});

it("starts the decimals with a point and a comma in every language", () => {
  const typed = (locale: string) =>
    ["32.5", "32,5", "1.234,5", "1,234.5", "1.234.567", "12"].map((text) =>
      withOwnSeparator(text, locale),
    );
  expect(typed("de")).toEqual(["32,5", "32,5", "1.234,5", "1,234.5", "1.234.567", "12"]);
  expect(typed("en").slice(0, 4)).toEqual(["32.5", "32.5", "1.234,5", "1,234.5"]);
});
