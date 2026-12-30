import { describe, expect, it } from "vitest";
import { getAt, setAt } from "./draft";
import {
  idFor,
  looseBatteries,
  nameFromId,
  namePath,
  nameValue,
  newEntry,
  removal,
  storedName,
  takenIds,
  usesOf,
} from "./entries";

const home = {
  devices: {
    batteries: { bat1: { measurement_keys: ["bat1-soc-factor"] }, spare: {} },
    inverters: { inv1: { battery_id: "bat1" } },
    heat_sources: { pump: { zone_ids: ["living", "office"] } },
  },
  thermal: {
    zones: { living: { presence_area_id: "ground" }, office: {} },
    tracking: { zone_id: "living" },
  },
  presence: {
    zones: { ground: {}, upper: {} },
    absences: [
      { start: "a", zone_ids: ["ground"] },
      { start: "b", zone_ids: ["ground", "upper"] },
      { start: "c", zone_ids: [] },
    ],
  },
  adapter: {
    homeassistant: {
      device_measurement_entity_ids: { "bat1-soc-factor": "sensor.a", "ev-soc-factor": "sensor.b" },
      device_instruction_entity_ids: ["sensor.eos_bat1"],
    },
    mqtt: { device_ids: ["bat1", "spare"] },
  },
  eosdash: { plan: { device_alias: { bat1: "Keller" } }, home: { cars: [] } },
};
const remove = (...entry: string[]) =>
  removal(home, home, entry).reduce<unknown>(
    (draft, [path, value]) => setAt(draft, path, value),
    home,
  );

describe("a new entry", () => {
  it("gets an id that Home Assistant and MQTT accept and no other entry has", () => {
    const taken = takenIds(home);
    expect(idFor("Heizung im Büro (groß)", "heater", taken)).toBe("heizung_im_buero_gross");
    expect(idFor("Café Zoë", "room", taken)).toBe("cafe_zoe");
    expect(idFor("Living", "battery", taken)).toBe("living_2");
    expect(idFor("🔋", "battery", taken)).toBe("battery");
  });

  it("guesses no needed value", () => {
    const heater = newEntry(["devices", "heat_sources"], "pump2");
    expect(heater).toMatchObject({ device_id: "pump2", kind: "heat_pump", heat_pump: {} });
    expect(heater.max_electric_power_w).toBe(null);
    expect(newEntry(["thermal", "zones"], "office2")).toEqual({ zone_id: "office2" });
  });
});

describe("a name", () => {
  it("is the stored one, else a readable form of the id", () => {
    expect(storedName(home, ["devices", "batteries", "bat1"])).toBe("Keller");
    expect(storedName(home, ["devices", "batteries", "spare"])).toBe(null);
    expect(nameFromId("bat1", "Speicher")).toBe("Speicher 1");
    expect(nameFromId("guest_room", "Raum")).toBe("Guest room");
    expect(namePath({}, ["devices", "batteries", "bat1"])).toBe(null);
    const same = setAt(home, ["thermal", "zones", "bat1"], {});
    expect(namePath(same, ["thermal", "zones", "bat1"])).toBe(null);
    expect(nameValue(`${"x".repeat(31)} y`)).toBe("x".repeat(31));
  });
});

describe("removing", () => {
  it("lets everything go that uses a device", () => {
    expect(usesOf(home, ["devices", "batteries", "bat1"]).map(({ use }) => use)).toEqual([
      "inverter",
      "instructions",
      "mqtt",
      "sensors",
    ]);
    const left = remove("devices", "batteries", "bat1");
    expect(getAt(left, ["devices", "batteries"])).toEqual({ spare: {} });
    expect(getAt(left, ["devices", "inverters", "inv1", "battery_id"])).toBe(null);
    expect(getAt(left, ["adapter"])).toEqual({
      homeassistant: {
        device_measurement_entity_ids: { "ev-soc-factor": "sensor.b" },
        device_instruction_entity_ids: [],
      },
      mqtt: { device_ids: ["spare"] },
    });
    expect(getAt(left, ["eosdash", "plan", "device_alias"])).toEqual({});
  });

  it("lets the sensors go of a battery that is not saved yet", () => {
    const links = ["adapter", "homeassistant", "device_measurement_entity_ids"];
    const group = ["devices", "batteries"];
    const added = setAt({}, [...group, "new1"], newEntry(group, "new1"));
    const draft = setAt(added, links, {
      "new1-soc-factor": "sensor.a",
      "ev-soc-factor": "sensor.b",
    });
    const left = removal(draft, {}, [...group, "new1"]).reduce<unknown>(
      (next, [path, value]) => setAt(next, path, value),
      draft,
    );
    expect(getAt(left, links)).toEqual({ "ev-soc-factor": "sensor.b" });
  });

  it("lets the sensors and readings of a room go, but not what others use", () => {
    const [own, shared] = ["living-room-temperature-degc", "outdoor-temperature-degc"];
    const channels = ["measurement", "channels"];
    const links = ["adapter", "homeassistant", "device_measurement_entity_ids"];
    const keys = {
      room_temperature_measurement_key: own,
      outdoor_temperature_measurement_key: shared,
    };
    const rooms = { living: keys, office: { ...keys, room_temperature_measurement_key: "other" } };
    const withLinks = setAt(home, links, { [own]: "sensor.a", [shared]: "sensor.b" });
    const draft = setAt(setAt(withLinks, channels, { [own]: {} }), ["thermal", "zones"], rooms);
    const left = removal(draft, draft, ["thermal", "zones", "living"]).reduce<unknown>(
      (next, [path, value]) => setAt(next, path, value),
      draft,
    );
    expect(getAt(left, links)).toEqual({ [shared]: "sensor.b" });
    expect(getAt(left, channels)).toEqual({});
  });

  it("never turns an absence of one area into one of the whole home", () => {
    const left = remove("presence", "zones", "ground");
    expect(getAt(left, ["presence", "absences"])).toEqual([
      { start: "b", zone_ids: ["upper"] },
      { start: "c", zone_ids: [] },
    ]);
    expect(getAt(left, ["thermal", "zones", "living", "presence_area_id"])).toBe(null);
    const rooms = remove("thermal", "zones", "living");
    expect(getAt(rooms, ["devices", "heat_sources", "pump", "zone_ids"])).toEqual(["office"]);
    expect(getAt(rooms, ["thermal", "tracking", "zone_id"])).toBe(null);
  });

  it("knows the batteries without an inverter", () => {
    expect(looseBatteries(home)).toEqual(["spare"]);
  });
});
