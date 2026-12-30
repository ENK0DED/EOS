import { describe, expect, it } from "vitest";
import type { HomeAssistantHome } from "@/api";
import { homeAssistant } from "@/gallery/sample";
import { getAt, setAt } from "./draft";
import fresh from "./fixtures/config-default.json";
import { problemsAt } from "./schema";
import { hasNoPanels } from "./sources";
import { asSuggested, readEnergy, roofOf, solarInputs, suggest, take, type Kind } from "./suggest";

const of = (kind: Kind, home: HomeAssistantHome | null = homeAssistant, draft: unknown = fresh) =>
  suggest(home, draft).find((item) => item.kind === kind);
const energy = (...energy_sources: object[]) => ({
  ...homeAssistant,
  energy: { energy_sources, device_consumption: [] } as HomeAssistantHome["energy"],
});

describe("suggestions from Home Assistant", () => {
  it("reads the meters and prices of old and new energy dashboards", () => {
    const flat = readEnergy(
      energy({
        type: "grid",
        stat_energy_from: "sensor.in",
        stat_energy_to: "sensor.out",
        number_energy_price: 0.31,
        number_energy_price_export: 0.08,
      }),
    );
    expect(flat).toMatchObject({
      gridImport: ["sensor.in"],
      gridExport: ["sensor.out"],
      price: 0.31,
      feedIn: 0.08,
    });
    expect(readEnergy(homeAssistant)).toMatchObject({
      gridImport: ["sensor.meter_import"],
      gridExport: ["sensor.meter_export"],
      price: null,
      feedIn: 0.079,
    });
  });

  it("does not take the battery inputs of the inverter for roof sides", () => {
    expect(solarInputs(homeAssistant).map(({ number, use }) => [number, use])).toEqual([
      [1, "panels"],
      [3, "panels"],
      [4, "battery"],
      [5, "battery"],
    ]);
  });

  it("knows the usual inputs of a battery when the energy dashboard has other sensors for it", () => {
    const other = energy({ type: "battery", stat_energy_from: "sensor.battery_out" });
    expect(solarInputs(other).map(({ use }) => use)).toEqual([
      "panels",
      "panels",
      "battery",
      "battery",
    ]);
  });

  it("says how sure each one is and never ticks a guess", () => {
    expect(of("gridImport")).toMatchObject({ sure: "sure", entities: ["sensor.meter_import"] });
    expect(of("battery")).toMatchObject({
      sure: "likely",
      entities: ["sensor.battery_soc"],
      amount: 10_000,
    });
    expect(of("loadMeter")).toMatchObject({
      sure: "ask",
      entities: ["sensor.house_consumption"],
    });
    expect(of("tibber")).toMatchObject({ sure: "ask" });
    expect(of("feedIn")).toMatchObject({ amount: 0.079 });
  });

  it("leaves alone what has a value, statistics without a sensor and small batteries", () => {
    const own = setAt(fresh, ["feedintariff", "provider"], "FeedInTariffTibber");
    expect(of("feedIn", homeAssistant, own)).toBeUndefined();
    // Without a source, but with amounts that somebody has entered.
    const amounts = "feedintariff/feedintarifffixed/feed_in_tariff_amt_kwh/windows";
    const entered = setAt(fresh, amounts.split("/"), [{ value: 0.12 }]);
    expect(of("feedIn", homeAssistant, entered)).toBeUndefined();
    expect(take([["feedIn", { entities: [], amount: null }]], fresh)).toEqual([]);
    expect(
      of("gridImport", energy({ type: "grid", stat_energy_from: "energy:bought" })),
    ).toBeUndefined();
    const phone = homeAssistant.entities
      .filter(({ entity_id }) => entity_id === "sensor.battery_soc")
      .map((entity) => ({ ...entity, integration: "mobile_app" }));
    expect(of("battery", { ...homeAssistant, energy: null, entities: phone })).toBeUndefined();
    // The dashboard has a battery, but only a door sensor reports a charge level.
    const door = homeAssistant.entities
      .filter(({ entity_id }) => entity_id === "sensor.battery_soc")
      .map((entity) => ({ ...entity, name: "Door", entity_id: "sensor.door", device: "Door" }));
    expect(of("battery", { ...homeAssistant, entities: door })).toMatchObject({ entities: [] });
    expect(suggest(null, fresh).map(({ kind }) => kind)).toEqual(["weather", "loadProfile"]);
  });

  it("turns confirmed ones into settings that the server accepts", () => {
    const all = suggest(homeAssistant, fresh).map(
      (item) => [item.kind, asSuggested(item)] as const,
    );
    const edits = [...take(all, fresh), ...roofOf(2, fresh, fresh)];
    const next = edits.reduce<unknown>((draft, [path, value]) => setAt(draft, path, value), fresh);
    // Only the direction and the tilt of the roof are left to enter.
    const left = edits.flatMap(([path, value]) => problemsAt(path, value));
    expect(left.map(({ path }) => path.join("/"))).toEqual(
      ["0", "1"].flatMap((side) =>
        ["tilt", "azimuth"].map((key) => `pvforecast/planes/${side}/surface_${key}`),
      ),
    );
    expect(getAt(next, ["adapter", "provider"])).toEqual(["HomeAssistant"]);
    expect(getAt(next, ["load", "provider"])).toBe("LoadAkkudoktorAdjusted");
    expect(getAt(next, ["devices", "inverters", "inverter1", "battery_id"])).toBe("battery1");
    expect(getAt(next, ["adapter", "homeassistant", "device_measurement_entity_ids"])).toEqual({
      "battery1-soc-factor": "sensor.battery_soc",
    });
    expect(getAt(next, ["pvforecast", "planes"])).toHaveLength(2);
    expect(getAt(next, ["pvforecast", "planes", "0", "surface_azimuth"])).toBeNull();
    // The way the plan is used stays the choice of the user.
    expect(edits.map(([path]) => path[0])).not.toContain("ems");
  });

  it("plans without solar power when there are no panels", () => {
    const next = roofOf(0, fresh, fresh).reduce<unknown>(
      (draft, [path, value]) => setAt(draft, path, value),
      fresh,
    );
    expect(hasNoPanels(next)).toBe(true);
  });
});
