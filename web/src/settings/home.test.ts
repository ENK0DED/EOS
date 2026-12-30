import { describe, expect, it } from "vitest";
import { HomeAssistantEntity, type HomeAssistantHome } from "@/api";
import { ProblemError } from "@/api/errors";
import { homeAssistant } from "@/gallery/sample";
import { entityNamed } from "./entities";
import { createHomeSource, dashboardOf, finds, fitting, templateOf, type Purpose } from "./home";

type Entity = typeof HomeAssistantEntity.Type;
const { entities } = homeAssistant;
const entity = (entity_id: string, more: Partial<Entity> = {}): Entity => ({
  entity_id,
  name: entity_id,
  area: null,
  device: null,
  integration: null,
  unit: null,
  device_class: null,
  state_class: null,
  state: "0",
  changed: null,
  ...more,
});
const ids = (purpose: Purpose, from: readonly Entity[] = entities, likely?: RegExp) =>
  fitting(purpose, from, { likely }).map((fit) => fit.entity.entity_id);

describe("fitting entities", () => {
  it("have the kind of unit that the value needs", () => {
    expect(ids("temperature", entities, /outdoor/i)[0]).toBe("sensor.outdoor_temperature");
    expect(ids("power")).toContain("sensor.inverter_pv_power");
    expect(ids("power")).not.toContain("sensor.meter_import");
    expect(ids("flow")).toContain("sensor.meter_import");
    expect(ids("energy")).not.toContain("sensor.battery_capacity");
  });

  it("tell a home battery or car from a phone and a smoke detector", () => {
    const charge = fitting("charge", entities);
    const sure = charge.filter((fit) => fit.sure).map((fit) => fit.entity.entity_id);
    expect(sure).toEqual(expect.arrayContaining(["sensor.battery_soc"]));
    expect(sure).not.toContain("sensor.bedroom_battery");
    expect(ids("charge")).not.toContain("sensor.living_room_humidity");
  });

  it("put the meters of the energy dashboard first and those that start again each day last", () => {
    const meter = { unit: "kWh", device_class: "energy", state_class: "total_increasing" };
    const from = [entity("sensor.import_today", meter), entity("sensor.b", meter)];
    from.push(entity("sensor.import_total", { ...meter, state_class: "total" }));
    const known = ["sensor.import_total"];
    expect(fitting("energy", from, { known }).map((fit) => fit.entity.entity_id)).toEqual([
      "sensor.import_total",
      "sensor.b",
      "sensor.import_today",
    ]);
  });

  it("prefer a helper with 1 and 0 to a person, whose word cannot be used", () => {
    const from = [entity("person.a", { state: "home" }), entity("sensor.presence_home")];
    expect(ids("presence", from)).toEqual(["sensor.presence_home", "person.a"]);
    expect(templateOf(from[0]!)).toContain("states('person.a') == 'home'");
  });

  it("are found by room, device and id", () => {
    const soc = entities.find(({ entity_id }) => entity_id === "sensor.battery_soc")!;
    expect(finds(soc, "cellar charge")).toBe(true);
    expect(finds(soc, "garage")).toBe(false);
  });
});

it("reads the energy dashboard in its old and its new form", () => {
  const energy_sources = [
    { type: "grid", flow_from: [{ stat_energy_from: "a" }], flow_to: [{ stat_energy_to: "b" }] },
    { type: "grid", stat_energy_from: "c", stat_energy_to: null },
    { type: "solar", stat_energy_from: "d" },
  ];
  const home = { ...homeAssistant, energy: { energy_sources, device_consumption: [] } };
  expect(dashboardOf(home as HomeAssistantHome)).toEqual({
    import: ["a", "c"],
    export: ["b"],
    solar: ["d"],
  });
  expect(dashboardOf(null)).toEqual({ import: [], export: [], solar: [] });
});

describe("the list of a visit", () => {
  const refuse = (status: number) => () =>
    Promise.reject(new ProblemError({ title: "No", status } as never));

  it("is asked for once and names the entities everywhere", async () => {
    let asked = 0;
    const source = createHomeSource(async () => ((asked += 1), homeAssistant));
    await Promise.all([source.load(), source.load()]);
    expect([asked, source.state.value]).toEqual([1, "ready"]);
    expect(entityNamed("sensor.battery_soc")?.name).toBe("Battery charge level");
    // Another Home Assistant: the late answer of the one before no longer counts.
    const answers: ((home: typeof homeAssistant) => void)[] = [];
    const moved = createHomeSource(() => new Promise((resolve) => answers.push(resolve)));
    const both = [moved.load(), moved.renew()];
    answers[1]!({ ...homeAssistant, country: "AT" });
    answers[0]!(homeAssistant);
    await Promise.all(both);
    expect(moved.home.value?.country).toBe("AT");
  });

  it("tells why there is none", async () => {
    const states = [];
    for (const read of [refuse(503), refuse(404), refuse(502), () => Promise.reject(new Error())]) {
      const source = createHomeSource(read);
      await source.load();
      states.push(source.state.value);
    }
    expect(states).toEqual(["none", "older", "failed", "failed"]);
  });
});
