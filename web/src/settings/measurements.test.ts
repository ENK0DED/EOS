import { describe, expect, it } from "vitest";
import type { HomeAssistantEntity } from "@/api";
import { catalog } from "./catalog";
import { changes, getAt, setAt, joined } from "./draft";
import {
  choose,
  chooseMeters,
  clear,
  companionOf,
  deviceValues,
  doubtOf,
  entityOf,
  keyProblem,
  linksPath,
  receive,
  slotAt,
  usesOf,
  type Edit,
} from "./measurements";
import { rootNode } from "./schema";

const at = (path: string) => path.split("/");
const apply = (draft: unknown, edits: readonly Edit[]) =>
  edits.reduce((value, [path, next]) => setAt(value, path, next), draft);
const entity = (entity_id: string, unit: string | null, state = "1"): HomeAssistantEntity => ({
  entity_id,
  name: entity_id,
  area: null,
  device: null,
  integration: null,
  unit,
  device_class: null,
  state_class: null,
  state,
  changed: null,
});
const home = {
  ems: { interval: 300 },
  devices: {
    batteries: { bat1: { device_id: "bat1", capacity_estimation: { power_key: null } } },
    home_appliances: { washer: { device_id: "washer" } },
  },
  thermal: { zones: { living: { zone_id: "living", outdoor_temperature_measurement_key: null } } },
  pvforecast: { planes: [{ measurement_key: null }], adaptive: {} },
  measurement: { channels: {}, household: { inputs: [{ key: null, branch: "house" }] } },
  adapter: { homeassistant: { device_measurement_entity_ids: null } },
};
const outdoor = at("thermal/zones/living/outdoor_temperature_measurement_key");
const roof = at("pvforecast/planes/0/measurement_key");
const guard = at("pvforecast/adaptive/total_learning_guard_key");
const pick = (draft: unknown, path: string[], chosen: string | HomeAssistantEntity) =>
  apply(draft, choose(draft, slotAt(draft, path)!, chosen));
const links = (draft: unknown) => getAt(draft, linksPath);
const channels = (draft: unknown) => getAt(draft, at("measurement/channels"));

it("knows every setting of the catalog that holds a measurement key", () => {
  const settings = Object.keys(catalog).filter((key) => catalog[key]?.input === "measurement");
  const unknown = settings.filter((key) => !slotAt(null, at(key)));
  expect(unknown.toSorted()).toEqual([
    "devices/batteries/*/capacity_estimate/power_key",
    "devices/electric_vehicles/*/capacity_estimate/power_key",
    "measurement/grid_export_emr_keys/*",
    "measurement/grid_import_emr_keys/*",
    "measurement/load_emr_keys/*",
    "measurement/pv_production_emr_keys/*",
  ]);
});

describe("choosing a sensor", () => {
  it("writes the key and its link, and what the readings mean only where the server needs it", () => {
    const room = pick(home, outdoor, entity("sensor.out", "°F"));
    expect(getAt(room, outdoor)).toBe("living-outdoor-temperature-degc");
    expect(links(room)).toEqual({ "living-outdoor-temperature-degc": "sensor.out" });
    expect(channels(room)).toEqual({});

    const solar = pick(home, roof, entity("sensor.pv", "kW"));
    expect(links(solar)).toEqual({ "side1-pv-power-w": "sensor.pv" });
    expect(channels(solar)).toEqual({
      "side1-pv-power-w": {
        quantity: "power",
        unit: "W",
        integration_method: "hold",
        max_gap_seconds: 900,
      },
    });
  });

  it("changes only the link when the setting already has a key, so its history stays", () => {
    const first = pick(home, outdoor, "sensor.out");
    const second = pick(first, outdoor, "sensor.other");
    expect(getAt(second, outdoor)).toBe(getAt(first, outdoor));
    expect(links(second)).toEqual({ "living-outdoor-temperature-degc": "sensor.other" });
  });

  it("uses the key that a device has for the same sensor", () => {
    const soc = pick(home, [...linksPath, "bat1-soc-factor"], entity("sensor.soc", "%"));
    const guarded = pick(soc, guard, entity("sensor.soc", "%"));
    expect(getAt(guarded, guard)).toBe("bat1-soc-factor");
    expect(getAt(guarded, at("pvforecast/adaptive/total_learning_guard_max"))).toBe(0.95);
    expect(channels(guarded)).toEqual({});
    expect(usesOf(guarded, "bat1-soc-factor")).toHaveLength(2);

    // Clearing one use keeps the sensor of the other.
    const cleared = apply(guarded, clear(guarded, slotAt(guarded, guard)!));
    expect(getAt(cleared, guard)).toBeNull();
    expect(links(cleared)).toEqual({ "bat1-soc-factor": "sensor.soc" });
  });

  it("keeps a link that an earlier version wrote with underscores", () => {
    const old = setAt(home, linksPath, { bat1_soc_factor: "sensor.soc" });
    const slot = slotAt(old, [...linksPath, "bat1_soc_factor"])!;
    expect(slot.key).toBe("bat1-soc-factor");
    expect(entityOf(old, "bat1-soc-factor")).toBe("sensor.soc");
    expect(links(apply(old, choose(old, slot, "sensor.new")))).toEqual({
      bat1_soc_factor: "sensor.new",
    });
  });

  it("links the usual key of a device while the setting is empty", () => {
    const path = at("devices/home_appliances/washer/cycles_completed_measurement_key");
    const next = pick(home, path, "sensor.cycles");
    expect(getAt(next, path)).toBeUndefined();
    expect(links(next)).toEqual({ "washer.cycles_completed": "sensor.cycles" });
  });

  it("takes a running total for a branch of the home, and a meter by its own name", () => {
    const branch = at("measurement/household/inputs/0/key");
    const next = pick(home, branch, entity("sensor.sub", "kWh"));
    expect(channels(next)).toEqual({
      "house-energy": { quantity: "cumulative_energy", unit: "kWh" },
    });
    const meters = at("adapter/homeassistant/load_emr_entity_ids");
    const metered = pick(setAt(home, meters, ["sensor.sub"]), branch, entity("sensor.sub", "kWh"));
    expect(getAt(metered, branch)).toBe("sensor.sub");
    expect(links(metered)).toBeNull();
  });

  it("starts new readings when the present ones are not converted", () => {
    const own = setAt(setAt(home, outdoor, "garden"), linksPath, { garden: "sensor.out" });
    const slot = slotAt(own, outdoor)!;
    const fahrenheit = entity("sensor.out", "°F");
    expect(doubtOf(own, slot, fahrenheit)).toBe("unconverted");
    const next = apply(own, choose(own, slot, fahrenheit, true));
    expect(getAt(next, outdoor)).toBe("living-outdoor-temperature-degc");
    expect(links(next)).toEqual({ "living-outdoor-temperature-degc": "sensor.out" });
  });
});

it("saves a guard sensor together with its limit, which the server refuses one by one", () => {
  const next = pick(home, guard, entity("sensor.soc", "%"));
  const writes = joined(changes(rootNode(), home, next), home).map(({ path }) => path.join("/"));
  expect(writes.toSorted()).toEqual([
    "adapter/homeassistant/device_measurement_entity_ids",
    "measurement/channels",
    "pvforecast/adaptive",
  ]);
});

it("undoes all of it when nothing measures the value any more", () => {
  const solar = pick(home, roof, entity("sensor.pv", "W"));
  const cleared = apply(solar, clear(solar, slotAt(solar, roof)!));
  expect(getAt(cleared, roof)).toBeNull();
  expect(links(cleared)).toBeNull();
  expect(channels(cleared)).toEqual({});
});

it("takes the name of a program and describes its readings", () => {
  const next = apply(home, receive(home, slotAt(home, roof)!, "node-red-pv"));
  expect(getAt(next, roof)).toBe("node-red-pv");
  expect(Object.keys(channels(next) as object)).toEqual(["node-red-pv"]);
  expect(entityOf(next, "node-red-pv")).toBeNull();
  expect([keyProblem("a b"), keyProblem("_a"), keyProblem("pv.power-1")]).toEqual([
    "invalid",
    "invalid",
    null,
  ]);
});

it("doubts a sensor with words, another unit or none", () => {
  const slot = slotAt(home, outdoor)!;
  const doubts = [
    entity("sensor.a", "°C", "warm"),
    entity("sensor.a", "W"),
    entity("sensor.a", null),
    entity("sensor.a", "°C", "unavailable"),
    entity("sensor.a", "K"),
  ].map((item) => doubtOf(home, slot, item));
  expect(doubts).toEqual(["words", "unit", "bare", "silent", null]);
});

it("takes the name of a removed meter out of the keys that Wattwerk added", () => {
  const entities = at("adapter/homeassistant/load_emr_entity_ids");
  const keys = at("measurement/load_emr_keys");
  const both = setAt(setAt(home, entities, ["sensor.a", "sensor.b"]), keys, ["sensor.a", "node"]);
  const next = apply(both, chooseMeters(both, "load", ["sensor.b"]));
  expect([getAt(next, entities), getAt(next, keys)]).toEqual([["sensor.b"], ["node"]]);
  expect(companionOf(entities)).toEqual(keys);
  expect(companionOf(keys)).toBeUndefined();
});

it("lists the values of a device under its own id", () => {
  const keys = deviceValues(home, at("devices/batteries/bat1")).map(({ key }) => key);
  expect(keys).toContain("bat1-discharge-power-w");
  expect(keys).toHaveLength(8);
});
