import { describe, expect, it } from "vitest";
import { distinctNames, nameFromId } from "@/domain/names";
import { carryOver, getAt, setAt } from "./draft";
import {
  idFor,
  looseBatteries,
  namePath,
  nameValue,
  newEntry,
  removal,
  restored,
  sideAdded,
  sideRemoved,
  storedName,
  takenIds,
  usesOf,
  withoutGuesses,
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
    const absence = { start: "2026-12-24T08:00:00+01:00" };
    expect(withoutGuesses(["presence", "absences", "0"], absence)).toEqual({ start: null });
    const curve = ["devices", "heat_sources", "pump", "heat_pump", "heating_curve"];
    expect(withoutGuesses(curve, { min_flow_temperature_c: 0 })).toEqual({
      min_flow_temperature_c: null,
    });
  });
});

describe("a name", () => {
  it("is the stored one, else a readable form of the id", () => {
    expect(storedName(home, ["devices", "batteries", "bat1"])).toBe("Keller");
    expect(storedName(home, ["devices", "batteries", "spare"])).toBe(null);
    expect(nameFromId("bat1", "Speicher")).toBe("Speicher 1");
    expect(nameFromId("guest_room", "Raum")).toBe("Guest room");
    const named = distinctNames(["bat1", "battery_1", "spare"], (id) => nameFromId(id, "Speicher"));
    expect(named.get("battery_1")).toBe("Speicher 1 (battery_1)");
    expect(named.get("spare")).toBe("Spare");
    // The name with an id can be the own name of another entry.
    const own: Record<string, string> = { east: "Office", west: "Office", spare: "Office (east)" };
    const rooms = distinctNames(Object.keys(own), (id) => own[id]!);
    expect([...rooms.values()]).toEqual([
      "Office (east)",
      "Office (west)",
      "Office (east) (spare)",
    ]);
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

  it("leaves a sensor that another device reads under its own name", () => {
    const key = "bat1-temperature-degc";
    const links = ["adapter", "homeassistant", "device_measurement_entity_ids"];
    const room = ["thermal", "zones", "living"];
    const linked = setAt(home, links, { [key]: "sensor.a" });
    const draft = setAt(linked, [...room, "room_temperature_measurement_key"], key);
    expect(removal(draft, draft, room).map(([path]) => path)).not.toContainEqual(links);
  });

  it("gives a device that stays only its own things back", () => {
    const alias = ["eosdash", "plan", "device_alias"];
    const names = { bat1: "Keller", spare: "Reserve" };
    const base = setAt(home, alias, names);
    const batteries = ["devices", "batteries"];
    const apply = (draft: unknown, edits: ReturnType<typeof removal>) =>
      edits.reduce<unknown>((next, [path, value]) => setAt(next, path, value), draft);
    const first = apply(base, removal(base, base, [...batteries, "bat1"]));
    const none = apply(first, removal(first, base, [...batteries, "spare"]));
    expect([getAt(none, alias), getAt(none, ["adapter", "mqtt", "device_ids"])]).toEqual([{}, []]);
    const left = apply(none, restored(none, base, [...batteries, "spare"]));
    expect(getAt(left, alias)).toEqual({ spare: "Reserve" });
    expect(getAt(left, ["adapter", "mqtt", "device_ids"])).toEqual(["spare"]);
  });

  it("gives one of two removed rooms the shared sensor and the heating back", () => {
    const links = ["adapter", "homeassistant", "device_measurement_entity_ids"];
    const zones = ["thermal", "zones"];
    const room = { outdoor_temperature_measurement_key: "outdoor" };
    const pump = { enabled: true, zone_ids: ["den", "attic"] };
    const base = {
      adapter: { homeassistant: { device_measurement_entity_ids: { outdoor: "sensor.a" } } },
      devices: { heat_sources: { pump } },
      thermal: { zones: { den: room, attic: room } },
    };
    const apply = (draft: unknown, edits: ReturnType<typeof removal>) =>
      edits.reduce<unknown>((next, [path, value]) => setAt(next, path, value), draft);
    const first = apply(base, removal(base, base, [...zones, "den"]));
    const none = apply(first, removal(first, base, [...zones, "attic"]));
    expect(getAt(none, links)).toBeNull();
    const left = apply(none, restored(none, base, [...zones, "attic"]));
    expect(getAt(left, links)).toEqual({ outdoor: "sensor.a" });
    const pumpPath = ["devices", "heat_sources", "pump"];
    expect(getAt(left, pumpPath)).toEqual({ enabled: true, zone_ids: ["attic"] });
    // Heating that was switched off by hand before stays off, and a newer sensor counts.
    const before = setAt(base, [...pumpPath, "enabled"], false);
    const newer = setAt(base, [...links, "outdoor"], "sensor.b");
    const off = apply(
      setAt(none, [...pumpPath, "enabled"], false),
      restored(none, before, [...zones, "den"], newer),
    );
    expect(getAt(off, [...pumpPath, "enabled"])).toBe(false);
    expect(getAt(off, links)).toEqual({ outdoor: "sensor.b" });
  });

  it("comes back without undoing what somebody did after the removal", () => {
    const pump = ["devices", "heat_sources", "pump"];
    const zones = ["thermal", "zones"];
    const areas = ["presence", "zones"];
    const list = ["presence", "absences"];
    const base = {
      devices: { heat_sources: { pump: { enabled: false, zone_ids: ["attic", "hall"] } } },
      thermal: { zones: { attic: {}, hall: {} } },
      presence: {
        zones: { attic: {}, hall: {}, kitchen: {} },
        absences: [{ start: "a", zone_ids: ["attic", "hall", "kitchen"] }],
      },
    } as unknown;
    let [draft, complete] = [base, base];
    const edit = (path: readonly string[], value: unknown) => {
      const next = setAt(draft, path, value);
      complete = carryOver(draft, next, complete);
      draft = next;
    };
    const drop = (entry: string[]) => {
      for (const [path, value] of removal(draft, base, entry)) draft = setAt(draft, path, value);
    };
    const keep = (entry: string[]) => {
      edit(entry, {});
      for (const [path, value] of restored(draft, complete, entry, base)) edit(path, value);
    };
    edit([...pump, "enabled"], true);
    drop([...zones, "attic"]);
    edit([...pump, "enabled"], false);
    drop([...zones, "hall"]);
    keep([...zones, "attic"]);
    expect(getAt(draft, pump)).toEqual({ enabled: false, zone_ids: ["attic"] });
    drop([...areas, "attic"]);
    edit([...list, "0", "start"], "b");
    drop([...areas, "hall"]);
    keep([...areas, "attic"]);
    keep([...areas, "hall"]);
    expect(getAt(draft, list)).toEqual([{ start: "b", zone_ids: ["attic", "hall", "kitchen"] }]);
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
    expect(getAt(rooms, ["thermal", "tracking"])).toEqual({ zone_id: null, enabled: false });
  });

  it("switches off what cannot go on without the last one", () => {
    const area = { presence: { provider: "PresenceHistory", zones: { hall: {} } } };
    const pump = { enabled: true, zone_ids: ["den"] };
    const den = { devices: { heat_sources: { pump } }, thermal: { zones: { den: {} } } };
    const edits = [
      ...removal(area, area, ["presence", "zones", "hall"]),
      ...removal(den, den, ["thermal", "zones", "den"]),
    ];
    expect(edits).toContainEqual([["presence", "provider"], null]);
    expect(edits).toContainEqual([["devices", "heat_sources", "pump", "enabled"], false]);
  });

  it("keeps the values from Home Assistant at their own roof side", () => {
    const links = (of: Record<string, string>) => ({
      adapter: { homeassistant: { config_entity_ids: of } },
    });
    const at = (index: number) => `pvforecast/planes/${index}/peakpower`;
    const path = ["adapter", "homeassistant", "config_entity_ids"];
    const draft = links({ [at(0)]: "a", [at(1)]: "b", "ems/interval": "c" });
    expect(sideRemoved(draft, 0)).toEqual([[path, { [at(0)]: "b", "ems/interval": "c" }]]);
    const moved = { [at(0)]: "a", [at(2)]: "b", "ems/interval": "c" };
    expect(sideAdded(draft, 1)).toEqual([[path, moved]]);
    expect(sideAdded(draft, 2)).toEqual([]);
    const battery = links({ "devices/batteries/bat1/min_soc_percentage": "d" });
    const all = setAt(battery, ["devices", "batteries"], { bat1: {} });
    expect(removal(all, all, ["devices", "batteries", "bat1"])).toContainEqual([path, null]);
  });

  it("knows the batteries without an inverter", () => {
    expect(looseBatteries(home)).toEqual(["spare"]);
  });
});
