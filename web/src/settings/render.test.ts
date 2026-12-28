import { describe, expect, it } from "vitest";
import { createSSRApp, h } from "vue";
import { renderToString } from "vue/server-renderer";
import { createI18n } from "vue-i18n";
import configured from "./fixtures/config-configured.json";
import fresh from "./fixtures/config-default.json";
import SettingsBlock from "./SettingsBlock.vue";
import SettingsField from "./SettingsField.vue";
import { settingsMessages } from "./messages";
import { nodeAt, type Path } from "./schema";
import { setAt } from "./draft";
import type { Block } from "./sections";

const ui = {
  saving: "…",
  cancel: "Cancel",
  loading: "…",
  refresh: "Refresh",
  failed: "Failed",
  retry: "Retry",
};

async function render(
  component: object,
  props: Record<string, unknown>,
  locale: "en" | "de" = "en",
) {
  const app = createSSRApp({ render: () => h(component, props) });
  app.use(
    createI18n({
      legacy: false,
      locale,
      messages: {
        en: { settings: settingsMessages.en, ui },
        de: { settings: settingsMessages.de, ui },
      },
    }),
  );
  return renderToString(app);
}

const field = (path: Path, value: unknown, base = value) =>
  render(SettingsField, { node: nodeAt(path)!, path, value, base });

describe("SettingsField", () => {
  it("never shows a masked secret and says it is kept", async () => {
    const html = await field(["load", "vrm", "token"], "***");
    expect(html).not.toContain("***");
    expect(html).toContain("Stored, hidden");
    expect(html).toContain('type="password"');
  });

  it("keeps the JSON hint off a German password field without a translation", async () => {
    const path = ["load", "vrm", "token"];
    const html = await render(
      SettingsField,
      { node: nodeAt(path)!, path, value: "", base: "" },
      "de",
    );
    expect(html).toContain('type="password"');
    expect(html).not.toContain(settingsMessages.de.json);
  });

  it("renders an object section with its curated fields and the rest folded", async () => {
    const html = await render(SettingsField, {
      node: nodeAt(["general"])!,
      path: ["general"],
      value: fresh.general,
      base: fresh.general,
      only: ["latitude", "longitude"],
      flat: true,
    });
    expect(html).toContain("Latitude (°)");
    expect(html).toContain("Longitude (°)");
    expect(html).toMatch(/\d+ more settings/);
  });

  it("marks a changed value and reports a broken bound", async () => {
    const html = await field(["general", "latitude"], 120, 52.52);
    expect(html).toContain('data-changed="true"');
    expect(html).toContain("At most 90.");
  });

  it("shows a device map with an entry per device", async () => {
    const html = await render(SettingsField, {
      node: nodeAt(["devices", "batteries"])!,
      path: ["devices", "batteries"],
      value: configured.devices.batteries,
      base: configured.devices.batteries,
      only: ["profile_adjustment/nominal_capacity_wh"],
    });
    expect(html).toContain("bat1");
    expect(html).toContain("bat2");
    expect(html).toContain("Capacity (Wh)");
  });

  it("speaks German", async () => {
    const app = await render(
      SettingsField,
      {
        node: nodeAt(["general", "latitude"])!,
        path: ["general", "latitude"],
        value: 52.52,
        base: 52.52,
      },
      "de",
    );
    expect(app).toContain("Breitengrad (°)");
  });
});

it("marks settings the server ignores and hides adapters an older server does not know", async () => {
  expect(await field(["thermal", "planning_time_limit_seconds"], 60)).toContain("Not used");
  expect(await field(["general", "latitude"], 52)).not.toContain("Not used");
  const mqtt: Block = { kind: "fields", path: ["adapter", "mqtt"], fields: ["host", "password"] };
  const props = (draft: unknown) => ({ block: mqtt, draft, base: draft, errors: {} });
  expect(await render(SettingsBlock, props(fresh))).not.toContain("MQTT");
  const current = setAt(fresh, ["adapter", "mqtt"], { host: null, password: "***" });
  const html = await render(SettingsBlock, props(current), "de");
  expect(html).toContain("Ohne mqtt://".toLowerCase());
  expect(html).toContain('type="password"');
  expect(html).not.toContain("***");
});

describe("SettingsBlock", () => {
  const block = (value: Block, draft: unknown = fresh) =>
    render(SettingsBlock, { block: value, draft, base: draft, errors: {} });

  it("offers the providers the server lists and the settings the chosen one reads", async () => {
    const draft = setAt(fresh, ["pvforecast", "provider"], "PVForecastAkkudoktor");
    const html = await block({ kind: "provider", section: "pvforecast" }, draft);
    expect(html).toContain("Solar forecast");
    expect(html).toContain("PVForecastAkkudoktor");
    expect(html).toContain("Transposition Model");
  });

  it("asks for panels only when the provider uses them", async () => {
    const unused = await block(
      { kind: "planes" },
      setAt(fresh, ["pvforecast", "provider"], "PVForecastImport"),
    );
    expect(unused).toContain("does not use panel data");
    const used = await block(
      { kind: "planes" },
      setAt(fresh, ["pvforecast", "provider"], "PVForecastPVLib"),
    );
    expect(used).toContain("Add entry");
  });
});

it("shows local list and number constraints beside the changed fields", async () => {
  const models = ["pvforecast", "akkudoktor", "weather_models"];
  expect(await field(models, [], ["best_match"])).toContain("Minimum number of entries is 1.");
  expect(await field(models, ["best_match"], [])).not.toContain("Minimum number of entries");
  expect(await field(["thermal", "electric_power_block_seconds"], 901, 900)).toContain(
    "Use a multiple of 900.",
  );
});

it("reports nested constraints at the JSON editor and missing members at their field", async () => {
  const steps = await field(["devices", "batteries", "bat1", "soc_value_steps"], [[1]], null);
  expect(steps).toContain("Minimum number of entries is 2.");
  const household = await field(["measurement", "household"], { topology: "direct" }, null);
  expect(household.slice(household.indexOf("field-measurement/household/inputs"))).toContain(
    "Enter a value.",
  );
  expect(await field(["measurement", "household"], null)).not.toContain("Enter a value.");
});
