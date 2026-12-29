/** Pass every ingress request to an isolated production Wattwerk process. */
import { expect, test } from "@playwright/test";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { base } from "./ingress";

const binary = process.env.WATTWERK_TEST_BINARY;
test("Home Assistant ingress serves native forecasts, optimization and a dashboard reload", async ({
  page,
}) => {
  test.setTimeout(90_000);
  test.skip(!binary, "Set WATTWERK_TEST_BINARY to the local native executable");
  const home = mkdtempSync(join(tmpdir(), "wattwerk-browser-"));
  const marker = join(home, "health-port");
  const port = String(20000 + (process.pid % 20000));
  const config = JSON.parse(readFileSync("../tests_wattwerk/server_config.json", "utf8"));
  config.ems.startup_delay = 3600;
  config.measurement = { channels: { motion: { quantity: "presence", unit: "1" } } };
  config.presence = { provider: "PresenceHistory", zones: { hall: { measurement_key: "motion" } } };
  writeFileSync(join(home, "EOS.config.json"), JSON.stringify(config));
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
  try {
    await expect
      .poll(() => existsSync(marker) && readFileSync(marker, "utf8").trim(), { timeout: 15_000 })
      .toBe(port);
    const errors: string[] = [];
    let beforeSave = async () => {};
    await page.route("**/*", async (route) => {
      const url = route.request().url();
      if (!url.startsWith(base)) {
        errors.push("Escaped ingress prefix");
        return route.abort();
      }
      const path = url.slice(base.length);
      if (path === "v1/config/file") await beforeSave();
      const response = await route.fetch({
        url: `http://127.0.0.1:${port}/${path}`,
        maxRedirects: 0,
      });
      if (response.status() >= 500) errors.push(path);
      return route.fulfill({ response });
    });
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
    await page.getByRole("radio", { name: "SVG" }).click();
    await page.getByRole("radio", { name: "Castle" }).click();
    await page.getByRole("combobox", { name: "Front door faces" }).click();
    await page.getByRole("option", { name: "East", exact: true }).click();
    await page.goto(base + "#/settings/devices");
    await page.getByRole("button", { name: "Remove ev1" }).click();
    const refreshed = page.waitForResponse(base + "v1/config");
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await refreshed;
    // Another client is faster than the save: the page shows its change before it saves it.
    const change = async (path: string, body: string) => {
      const headers = { "content-type": "application/json" };
      const url = `http://127.0.0.1:${port}/v1/config/${path}`;
      expect((await fetch(url, { method: "PUT", headers, body })).status).toBe(200);
    };
    beforeSave = () => {
      beforeSave = async () => {};
      return change("ems/interval", "607");
    };
    const save = async (name: string) => {
      const saved = page.waitForResponse(base + "v1/config/file");
      await page.getByRole("button", { name, exact: true }).click();
      return (await saved).status();
    };
    expect(await save("Apply and save")).toBe(412);
    await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
    expect(await save("Save")).toBe(200);
    await expect(page.getByText("Saved", { exact: true })).toBeVisible();
    // Nor does it save a hidden secret that was replaced after it read the settings.
    await page.goto(base + "#/settings/location");
    const latitude = page.getByLabel("Latitude (°)", { exact: true });
    await latitude.fill("51.5");
    await latitude.press("Tab");
    await change("load/vrm/token", '"replaced"');
    await page.getByRole("button", { name: "Apply and save", exact: true }).click();
    await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
    const file = () => readFileSync(join(home, "EOS.config.json"), "utf8");
    expect(file()).not.toContain("replaced");
    expect(await save("Apply and save")).toBe(200);
    expect(file()).toContain("replaced");
    const stored = JSON.parse(readFileSync(join(home, "EOS.config.json"), "utf8"));
    expect(stored.eosdash.home).toMatchObject({ shape: "castle", facing: "E" });
    expect(stored.eosdash.home).not.toHaveProperty("mode");
    await page.goto(base);
    await page.reload();
    await expect(page.locator(".villa svg[data-shape=castle]")).toBeVisible();
    await expect(page.locator(".villa [data-part=car]")).toHaveCount(0);
    expect(stored.devices.electric_vehicles?.ev1).toBeUndefined();
    expect(stored.devices.batteries.battery1.device_id).toBe("battery1");
    expect(errors).toEqual([]);
  } finally {
    await page.unrouteAll({ behavior: "wait" });
    server.kill();
    await exit;
    rmSync(home, { recursive: true, force: true });
  }
});
