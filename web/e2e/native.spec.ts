/** Pass every ingress request to an isolated production Wattwerk process. */
import { expect, test, type Page } from "@playwright/test";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { base } from "./ingress";
import { enter, isSaved, removeEntry, row, saveButton, visit } from "./settings";

const binary = process.env.WATTWERK_TEST_BINARY;
/** Start the server and send every ingress request of the page to it. */
async function serve(page: Page, adjust: (config: any) => void) {
  const home = mkdtempSync(join(tmpdir(), "wattwerk-browser-"));
  const marker = join(home, "health-port");
  const port = String(20000 + ((process.pid * 2 + ports++) % 20000));
  const file = join(home, "EOS.config.json");
  const config = JSON.parse(readFileSync("../tests_wattwerk/server_config.json", "utf8"));
  config.ems.startup_delay = 3600;
  adjust(config);
  writeFileSync(file, JSON.stringify(config));
  const server = spawn(resolve(binary!), ["--host", "127.0.0.1", "--port", port], {
    cwd: home,
    stdio: "inherit",
    env: {
      HOME: home,
      EOS_CONFIG_DIR: home,
      EOS_DATA_DIR: home,
      EOS_DIR: home,
      EOS_HEALTHCHECK_PORT_FILE: marker,
      WATTWERK_PACKAGE_ROOT: resolve("../src/akkudoktoreos"),
      WATTWERK_WEB_ROOT: resolve("dist"),
    },
  });
  const exit = once(server, "exit");
  const errors: string[] = [];
  const app = {
    port,
    errors,
    beforeSave: async () => {},
    file: () => readFileSync(file, "utf8"),
    async stop() {
      await page.unrouteAll({ behavior: "wait" });
      server.kill();
      await exit;
      rmSync(home, { recursive: true, force: true });
    },
  };
  await page.route("**/*", async (route) => {
    const url = route.request().url();
    if (!url.startsWith(base)) {
      errors.push("Escaped ingress prefix");
      return route.abort();
    }
    const path = url.slice(base.length);
    if (path === "v1/config/file") await app.beforeSave();
    const response = await route.fetch({
      url: `http://127.0.0.1:${port}/${path}`,
      maxRedirects: 0,
    });
    // This server has no Home Assistant and says so.
    const alone = path === "v1/homeassistant/home" && response.status() === 503;
    if (response.status() >= 500 && !alone) errors.push(path);
    return route.fulfill({ response });
  });
  try {
    await expect
      .poll(() => existsSync(marker) && readFileSync(marker, "utf8").trim(), { timeout: 15_000 })
      .toBe(port);
  } catch (error) {
    await app.stop();
    throw error;
  }
  return app;
}
let ports = 0;
const withPresence = (config: any) => {
  config.measurement = { channels: { motion: { quantity: "presence", unit: "1" } } };
  config.presence = { provider: "PresenceHistory", zones: { hall: { measurement_key: "motion" } } };
};

test("Home Assistant ingress serves native forecasts, optimization and a dashboard reload", async ({
  page,
}) => {
  test.setTimeout(90_000);
  test.skip(!binary, "Set WATTWERK_TEST_BINARY to the local native executable");
  const app = await serve(page, withPresence);
  try {
    await page.goto(base);
    await expect(page.getByRole("heading", { name: "Home overview" })).toBeVisible();
    await page.getByRole("link", { name: "System", exact: true }).click();
    await expect(page.getByText("Active storage")).toBeVisible();
    await page.getByRole("link", { name: "Forecast", exact: true }).click();
    await page.getByRole("button", { name: "Refresh forecasts" }).click();
    await expect(page.getByText("Forecasts refreshed")).toBeVisible({ timeout: 30_000 });
    await page.reload();
    await expect(page.locator("main")).toHaveAttribute("data-page", "/forecast");
    // The first automatic run waits for `startup_delay`: there is no schedule yet.
    await expect(page.getByRole("heading", { name: "Price outlook" })).toBeVisible();
    await expect(page.locator(".track")).toHaveCount(0);
    await page.goto(base);
    const workload = page.waitForResponse(base + "v1/energy-management/workload");
    await page.getByRole("button", { name: "Plan now" }).click();
    const estimate = await workload;
    expect(estimate.status()).toBe(200);
    expect((await estimate.json()).control_slots).toBeGreaterThan(0);
    const planned = page.waitForResponse(base + "v1/energy-management/run");
    await page.getByRole("button", { name: "Start planning" }).click();
    expect((await planned).status()).toBe(200);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(page.locator(".totals")).toContainText("€");
    await expect(page.locator(".plans")).toContainText("dishwasher");
    await page.getByRole("link", { name: "Forecast", exact: true }).click();
    await expect(page.locator(".track").first()).toBeVisible();
    await page.getByRole("link", { name: "Models", exact: true }).click();
    await expect(page.locator("main h2")).toHaveText([
      "Price forecast",
      "Weather forecast",
      "Adaptive PV",
      "Residual-load prices",
      "Presence",
      "Thermal",
    ]);
    await expect(page.getByRole("region", { name: "Weather forecast" })).toContainText(
      "Import only",
    );
    await page.reload();
    const presence = page.getByRole("region", { name: "Presence" });
    await expect(presence).toContainText("Available history");
    await expect(presence.getByRole("button", { name: "Reset" })).toHaveCount(0);
    await presence.getByRole("button", { name: "Retrain" }).click();
    const retrained = page.waitForResponse(base + "v1/models/presence/retrain");
    await page.getByRole("alertdialog").getByRole("button", { name: "Retrain" }).click();
    expect((await retrained).status()).toBe(200);
    await expect(presence.getByRole("status")).toContainText("Training run finished");
    await page.goto(base + "#/settings/appearance");
    await page.getByRole("radio", { name: "Simple image" }).click();
    await page.getByRole("radio", { name: "Castle" }).click();
    await page.getByRole("combobox", { name: "Front door faces" }).click();
    await page.getByRole("option", { name: "East", exact: true }).click();
    await page.goto(base + "#/settings/car");
    await removeEntry(page, "devices/electric_vehicles/ev1");
    const refreshed = page.waitForResponse(base + "v1/config");
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await refreshed;
    // Another client is faster than the save: the page shows its change before it saves it.
    const change = async (path: string, body: string) => {
      const headers = { "content-type": "application/json" };
      const url = `http://127.0.0.1:${app.port}/v1/config/${path}`;
      expect((await fetch(url, { method: "PUT", headers, body })).status).toBe(200);
    };
    app.beforeSave = () => {
      app.beforeSave = async () => {};
      return change("ems/interval", "607");
    };
    const save = async () => {
      const saved = page.waitForResponse(base + "v1/config/file");
      await saveButton(page).click();
      return (await saved).status();
    };
    expect(await save()).toBe(412);
    await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
    expect(await save()).toBe(200);
    await expect(isSaved(page)).toBeVisible();
    // Nor does it save a hidden secret that was replaced after it read the settings.
    await enter(await visit(page, "general/latitude"), "51.5");
    await change("load/vrm/token", '"replaced"');
    await saveButton(page).click();
    await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
    expect(app.file()).not.toContain("replaced");
    expect(await save()).toBe(200);
    expect(app.file()).toContain("replaced");
    const stored = JSON.parse(app.file());
    expect(stored.eosdash.home).toMatchObject({ shape: "castle", facing: "E" });
    expect(stored.eosdash.home).not.toHaveProperty("mode");
    await page.goto(base);
    await page.reload();
    await expect(page.locator(".villa svg[data-shape=castle]")).toBeVisible();
    await expect(page.locator(".villa [data-part=car]")).toHaveCount(0);
    expect(stored.devices.electric_vehicles?.ev1).toBeUndefined();
    expect(stored.devices.batteries.battery1.device_id).toBe("battery1");
    expect(app.errors).toEqual([]);
  } finally {
    await app.stop();
  }
});

test("the server takes what the settings pages save together", async ({ page }) => {
  test.setTimeout(60_000);
  test.skip(!binary, "Set WATTWERK_TEST_BINARY to the local native executable");
  const app = await serve(page, (config) => {
    withPresence(config);
    config.devices.heat_sources = {
      hp: {
        device_id: "hp",
        kind: "heat_pump",
        zone_ids: ["living"],
        max_electric_power_w: 3000,
        electric_power_measurement_key: "hp-power",
        heat_pump: { preset: "aira_12" },
      },
    };
    config.thermal = { zones: { living: { zone_id: "living" } } };
  });
  const save = async () => {
    await saveButton(page).click();
    await expect(isSaved(page)).toBeVisible();
    return JSON.parse(app.file());
  };
  try {
    // Two values of one device.
    await page.goto(base + "#/settings/battery");
    const battery = "devices/batteries/battery1";
    await expect(page.getByRole("heading", { name: "Battery 1" })).toBeVisible();
    await enter(await visit(page, `${battery}/min_soc_percentage`), "15");
    await enter(await visit(page, `${battery}/max_soc_percentage`), "90");
    expect((await save()).devices.batteries.battery1).toMatchObject({
      min_soc_percentage: 15,
      max_soc_percentage: 90,
    });
    // The last area goes with its channel and the forecast that needs both.
    await page.goto(base + "#/settings/presence");
    await removeEntry(page, "presence/zones/hall");
    const { presence, measurement } = await save();
    expect([presence?.provider ?? null, presence?.zones ?? {}]).toEqual([null, {}]);
    expect(measurement?.channels ?? {}).toEqual({});
    // A heat pump needs the temperature of its water, and a heating curve starts without numbers.
    const pump = "devices/heat_sources/hp/heat_pump";
    await page.goto(`${base}#/settings/heating?path=${pump}/heating_curve`);
    await expect(row(page, pump)).toContainText("Something is missing here");
    const curve = row(page, `${pump}/heating_curve`);
    await curve.getByRole("button", { name: /^Set up/ }).click();
    await expect(page.getByText(/^5 values are missing/)).toBeVisible();
    await expect(saveButton(page)).toBeDisabled();
    const temperatures = {
      design_outdoor_temperature_c: -10,
      heating_limit_outdoor_temperature_c: 15,
      min_flow_temperature_c: 25,
      max_flow_temperature_c: 40,
      reference_room_temperature_c: 21,
    };
    for (const [key, value] of Object.entries(temperatures))
      await enter(await visit(page, `${pump}/heating_curve/${key}`, "heating"), String(value));
    expect((await save()).devices.heat_sources.hp.heat_pump.heating_curve).toEqual({
      ...temperatures,
      room_target_correction_gain: 0,
    });
    await expect(row(page, pump)).not.toContainText("Something is missing here");
    // The page says which of two values does not fit, before the server refuses them.
    const [low, high] = ["min", "max"].map(
      (end) => `${pump}/heating_curve/${end}_flow_temperature_c`,
    );
    await enter(await visit(page, low!, "heating"), "45");
    await expect(row(page, low!)).toContainText("Not more than “Heating water on coldest day”.");
    await expect(saveButton(page)).toBeDisabled();
    await enter(await visit(page, high!, "heating"), "45");
    await save();
    // Somebody changes a battery while its removal is being saved: it stays with its connections.
    await page.goto(base + "#/settings/battery");
    await removeEntry(page, battery);
    await page.route(
      "**/v1/config/devices/batteries",
      async (route) => {
        const url = `http://127.0.0.1:${app.port}/v1/config/${battery}/min_soc_percentage`;
        const headers = { "content-type": "application/json" };
        expect((await fetch(url, { method: "PUT", headers, body: "22" })).status).toBe(200);
        await route.fallback();
      },
      { times: 1 },
    );
    await saveButton(page).click();
    await page.getByRole("button", { name: "Keep Battery 1" }).click();
    const { devices } = await save();
    expect(devices.batteries.battery1.min_soc_percentage).toBe(22);
    expect(devices.inverters.inverter1.battery_id).toBe("battery1");
    expect(app.errors).toEqual([]);
  } finally {
    await app.stop();
  }
});

test("what somebody keeps after a conflict is as they left it", async ({ page }) => {
  test.skip(!binary, "Set WATTWERK_TEST_BINARY to the local native executable");
  const app = await serve(page, (config) => {
    const keys = ["attic", "hall", "kitchen"];
    config.measurement = {
      channels: Object.fromEntries(
        keys.map((key) => [`${key}_motion`, { quantity: "presence", unit: "1" }]),
      ),
    };
    config.presence = {
      provider: "PresenceHistory",
      zones: Object.fromEntries(keys.map((key) => [key, { measurement_key: `${key}_motion` }])),
      absences: [
        { start: "2027-01-01T08:00:00Z", end: "2027-01-02T08:00:00Z", zone_ids: keys, label: "" },
      ],
    };
  });
  try {
    await page.goto(base + "#/settings/presence");
    for (const area of ["attic", "hall"]) await removeEntry(page, `presence/zones/${area}`);
    for (const area of ["attic", "hall"]) {
      const url = `http://127.0.0.1:${app.port}/v1/config/presence/zones/${area}/measurement_key`;
      const headers = { "content-type": "application/json" };
      const body = JSON.stringify("kitchen_motion");
      expect((await fetch(url, { method: "PUT", headers, body })).status).toBe(200);
    }
    await saveButton(page).click();
    for (const area of ["Attic", "Hall"])
      await page.getByRole("button", { name: `Keep ${area}` }).click();
    // Typed digit by digit, a value that the setting rounds keeps its text.
    const hours = await visit(page, "prediction/hours", "planning");
    await hours.fill("");
    await hours.pressSequentially("2,25");
    await expect(hours).toHaveValue("2.25");
    // A minus sign is shown and refused, not dropped.
    const power = await visit(page, "devices/batteries/battery1/min_soc_percentage", "battery");
    const stored = await power.inputValue();
    await power.fill("");
    await power.pressSequentially("-5");
    await power.press("Tab");
    await expect(power).toHaveValue("-5");
    await expect(saveButton(page)).toBeDisabled();
    await enter(power, stored);
    await saveButton(page).click();
    await expect(isSaved(page)).toBeVisible();
    const file = JSON.parse(app.file());
    expect(file.presence.absences[0].zone_ids).toEqual(["attic", "hall", "kitchen"]);
    expect(Object.keys(file.presence.zones)).toEqual(["attic", "hall", "kitchen"]);
    expect(file.prediction.hours).toBe(54);
    expect(app.errors).toEqual([]);
  } finally {
    await app.stop();
  }
});
