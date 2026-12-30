import { describe, expect, it } from "vitest";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import SettingRow from "./SettingRow.vue";
import SettingsBlock from "./SettingsBlock.vue";
import { setAt } from "./draft";
import type { Block } from "./sections";
import { renderSetting, type TestPage } from "./testpage";

/** The row of a setting, open. */
const row = (path: string, page: TestPage = {}) =>
  renderSetting(SettingRow, { path: path.split("/") }, { base: fresh, target: path, ...page });
const part = (block: Block, page: TestPage = {}) =>
  renderSetting(SettingsBlock, { block }, { base: fresh, ...page });

describe("a setting", () => {
  it("is named and explained in the language of the page and says its value in plain words", async () => {
    const german = await row("ems/interval", { locale: "de" });
    expect(german).toContain("Zeit zwischen zwei Plänen");
    expect(german).toContain("5 Minuten");
    expect(german).toContain("Empfohlen");
    expect(german).not.toContain("Anders als empfohlen");
    expect(await row("ems/interval")).toContain("5 minutes");
  });

  it("tells when it differs from the recommendation, and when only a default applies", async () => {
    const html = await row("ems/interval", { edits: { "ems/interval": 900 } });
    expect(html).toContain('data-changed="true"');
    expect(html).toContain("Differs from the recommendation");
    expect(html).toContain("Recommended: 5 minutes");
  });

  it("never shows a masked secret and says it is kept", async () => {
    const html = await row("load/vrm/token", {
      base: setAt(fresh, ["load", "vrm", "token"], "***"),
    });
    expect(html).not.toContain("***");
    expect(html).toContain("Stored, hidden");
    expect(html).toContain('type="password"');
    // Behind the mask can still be the default, which does not work.
    expect(html).toContain("only an example");
  });

  it("reports a broken bound and a refusal of the server", async () => {
    expect(await row("general/latitude", { edits: { "general/latitude": 120 } })).toContain(
      "At most 90\u00a0°.",
    );
    // The bound has the unit and the decimals of the field.
    const share = "devices/batteries/battery1/profile_adjustment/charge_efficiency";
    const page = { base: configured, locale: "de", edits: { [share]: 1.2 } } as const;
    expect(await row(share, page)).toContain("Höchstens 100\u00a0%.");
    expect(await row("general/latitude", { errors: { "general/latitude": "No." } })).toContain(
      "No.",
    );
  });

  it("can be removed again when it is a group that need not be there", async () => {
    const tank = "thermal/zones/living/distribution/buffer";
    const zones = { living: { distribution: { kind: "water", buffer: { capacity_j_per_k: 1 } } } };
    const html = await row("thermal/zones/living/distribution", {
      base: setAt(fresh, ["thermal", "zones"], zones),
      target: tank,
    });
    expect(html).toContain("Remove: Buffer tank");
  });

  it("is marked when the server ignores it", async () => {
    expect(await row("thermal/planning_time_limit_seconds")).toContain("Not used");
    expect(await row("general/latitude")).not.toContain("Not used");
  });
});

describe("a part", () => {
  it("shows a device by name with its needed values, the rest folded", async () => {
    const html = await part(
      { kind: "entries", path: ["devices", "batteries"] },
      { base: configured, locale: "de" },
    );
    expect(html).toContain("Speicher 1");
    expect(html).toContain("<code");
    expect(html).toContain("Nutzbare Speichergröße");
    expect(html).toMatch(/Feinheiten \(\d+\)/);
    expect(html).toMatch(/Für Fachleute \(\d+\)/);
  });

  it("offers the settings the chosen source reads", async () => {
    const html = await part(
      { kind: "provider", path: ["pvforecast"] },
      { edits: { "pvforecast/provider": "PVForecastAkkudoktor" } },
    );
    expect(html).not.toContain("PVForecastAkkudoktor<");
    expect(html).toContain('id="field-pvforecast/akkudoktor/calibration_enabled"');
    expect(html).not.toContain('id="field-pvforecast/vrm/token"');
  });

  it("asks for the contract, and warns when fees count twice", async () => {
    const fees = [{ start_time: "00:00", end_time: "00:00", value: 0.15 }];
    const page = {
      edits: {
        "elecprice/provider": "ElecPriceTibber",
        "elecfee/provider": "ElecFeeFixed",
        "elecfee/elecfeefixed/consumption_amt_kwh/windows": fees,
      },
      locale: "de",
    } as const;
    const price = await part({ kind: "provider", path: ["elecprice"] }, page);
    expect(price).toContain("Was für einen Stromvertrag hast du?");
    expect(price).toContain("zählen doppelt");
    const dynamic = { ...page.edits, "elecprice/provider": "ElecPriceSMARD" };
    const fee = await part({ kind: "provider", path: ["elecfee"] }, { ...page, edits: dynamic });
    expect(fee).toMatch(/>15\sct\/kWh</);
    expect(fee).toContain("+ 15 ct/kWh");
  });

  it("asks for solar panels first and is silent about the roof without them", async () => {
    const zeros = JSON.stringify({ pvforecast_ac_power: [0, 0] });
    const page = {
      edits: {
        "pvforecast/provider": "PVForecastImport",
        "pvforecast/pvforecastimport/import_json": zeros,
        "pvforecast/planes": [{ peakpower: 5.4, surface_azimuth: 180, surface_tilt: 30 }],
      },
    };
    const roof: Block = { kind: "planes", path: ["pvforecast", "planes"] };
    expect(await part({ kind: "panels", path: ["pvforecast", "provider"] }, page)).toContain(
      "The zeros only cover 2 hours",
    );
    expect(await part(roof, page)).not.toContain("5.4 kWp");
    const chosen = { edits: { ...page.edits, "pvforecast/provider": "PVForecastAkkudoktor" } };
    expect(await part(roof, chosen)).toContain("Roof side facing south");
  });
});
