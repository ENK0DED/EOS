import { test, expect } from "@playwright/test";
import { base, ingress, fits } from "./ingress";
import { answers } from "../src/api/fixtures/recorded.json";

test("the built app loads through HA ingress and shares a home-zone cursor with the schedule", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base);
  await expect(page.getByRole("heading", { name: "Home overview" })).toBeVisible();
  await expect(page.locator(".origin")).toContainText("10:15");
  await expect(page.locator(".plans")).toContainText("dishwasher");
  await expect(page.locator(".totals")).toContainText("€");
  await expect(page.locator(".reading")).toHaveCount(5);
  await page.getByRole("link", { name: "Forecast", exact: true }).click();
  await expect(page.locator("main")).toHaveAttribute("data-page", "/forecast");
  await page.reload();
  const range = page.getByRole("slider");
  await expect(range).toHaveAttribute("aria-valuetext", /10:15/);
  await range.press("ArrowRight");
  await expect(range).toHaveAttribute("aria-valuetext", /10:30/);
  await expect(page.locator(".track").first()).toBeVisible();
  await page.getByText("Prices", { exact: true }).click();
  await expect(page.locator(".legend")).toContainText("Feed-in tariff");
  await page.getByRole("button", { name: "Values by interval" }).click();
  await expect(page.locator("tbody tr")).toHaveCount(96);
  await page.getByRole("button", { name: "Refresh forecasts" }).click();
  await expect(page.getByText("Forecasts refreshed")).toBeVisible();
  expect(app.calls).toContain("POST prediction/update?force_update=true");
  app.check();
});

test("a failed run retains the plan, blocks duplicates and can be retried", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base);
  await page.getByRole("button", { name: "Plan now" }).click();
  const hold = Promise.withResolvers<void>();
  app.state.run = async (route) => {
    await hold.promise;
    return route.fulfill({
      status: 422,
      contentType: "application/problem+json",
      body: answers.runFailed.body,
    });
  };
  const start = page.getByRole("button", { name: "Start planning" });
  await start.click();
  await expect(start).toBeDisabled();
  await expect(page.getByRole("dialog")).toContainText("Planning…");
  hold.resolve();
  await expect(page.getByRole("dialog")).toContainText("Missing or invalid PV");
  expect(app.calls.filter((c) => c === "POST energy-management/run")).toHaveLength(1);
  app.state.run = async (route) =>
    route.fulfill({ contentType: "application/json", body: answers.plan.body });
  await start.click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator(".totals")).toBeVisible();
  app.check();
});

test("a fresh server, an outage and a recovery have distinct states", async ({ page }) => {
  const app = await ingress(page);
  app.state.offline = true;
  await page.goto(base);
  await expect(page.getByRole("alert")).toContainText("Server unavailable");
  app.state.offline = false;
  app.state.fresh = true;
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("No plan yet").first()).toBeVisible();
  await expect(page.locator(".reading")).toHaveCount(2);
  await page.getByRole("link", { name: "Set up your home" }).click();
  await expect(page).toHaveURL(/#\/settings\/setup/);
  await expect(page.locator("main h1")).toBeVisible();
  app.check();
});

test("system status, provider refresh and confirmed restart", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/system");
  await expect(page.getByText("plan 1 ready")).toBeVisible();
  await page.getByRole("button", { name: "Refresh PVForecastImport" }).click();
  await expect(page.getByText("Forecasts refreshed")).toBeVisible();
  await page.getByRole("button", { name: "Restart server" }).click();
  expect(app.calls).not.toContain("POST admin/server/restart");
  await page.getByRole("dialog").getByRole("button", { name: "Restart server" }).click();
  await expect(page.getByRole("status")).toContainText("Waiting for the server");
  expect(app.calls).toContain("POST admin/server/restart");
  app.check();
});

for (const [width, language] of [
  [320, "de"],
  [390, "en"],
  [768, "de"],
  [1240, "en"],
] as const) {
  test("all pages fit at " + width + " in " + language, async ({ page }) => {
    const app = await ingress(page);
    await page.setViewportSize({ width, height: 820 });
    await page.goto(base);
    await expect(page.locator(".flow")).toBeVisible();
    if (language === "de") {
      await page.getByRole("button", { name: "Switch to German" }).click();
      await page.getByRole("button", { name: "Dunkles Design" }).click();
      await page.reload();
      await expect(page.getByText("Mein Zuhause")).toBeVisible();
      await expect(page.locator("html")).toHaveClass(/dark/);
    }
    for (const path of [
      "",
      "forecast",
      "devices",
      "devices/bat1",
      "devices/ev1",
      "devices/dishwasher",
      "settings",
      "settings/setup",
      "settings/location",
      "settings/solar",
      "settings/consumption",
      "settings/prices",
      "settings/weather",
      "settings/devices",
      "settings/heating",
      "settings/planning",
      "settings/adapters",
      "settings/advanced",
      "settings/backups",
      "system",
    ]) {
      await page.goto(base + "#/" + path);
      await expect(page.locator("main")).toHaveAttribute("data-page", "/" + path);
      await expect(page.locator("main h1").first()).toBeAttached();
      await expect(page.locator("main")).not.toContainText(/(?:devices|ui|settings)\.\w+/, {
        useInnerText: true,
      });
      await fits(page);
    }
    app.check();
  });
}

test("settings apply a single scalar, then save to the file", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(answers.configConfigured.body);
  const sent: string[] = [];
  await page.route("**/v1/config/**", async (route) => {
    const req = route.request();
    if (req.method() !== "PUT") return route.fallback();
    const path = req.url().split("/v1/config/")[1]!;
    sent.push(path + " " + (req.postData() ?? ""));
    if (path === "general/latitude") config.general.latitude = Number(req.postData());
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/location");
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  await latitude.fill("51.5");
  await latitude.press("Tab");
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  expect(sent).toEqual(["general/latitude 51.5", "file "]);
  app.check();
});

test("manual state of charge uses a factor, and a run uses percentages", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/devices/bat1");
  await page.locator('input[name="value"]').fill("62,5");
  await page.getByRole("button", { name: "Save reading" }).click();
  await expect(page.getByText(/Reading saved for/)).toBeVisible();
  const call = new URLSearchParams(
    app.calls.find((c) => c.startsWith("PUT measurement/value"))?.split("?")[1],
  );
  expect(call.get("key")).toBe("bat1-soc-factor");
  expect(call.get("value")).toBe("0.625");
  expect(call.get("datetime")).toBe("2026-09-16T08:20:00.000Z");
  await page.getByRole("button", { name: "Plan again with changes" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("switch").first().click();
  await dialog.locator('input[inputmode="decimal"]').fill("62.5");
  const request = page.waitForRequest("**/v1/energy-management/run");
  await dialog.getByRole("button", { name: "Start planning" }).click();
  expect((await request).postDataJSON()).toEqual({
    soc: { bat1: 62.5 },
    changed_devices: ["bat1"],
  });
  await expect(dialog).toHaveCount(0);
  app.check();
});

test("choosing a provider preserves its masked setting and clears a replacement from the draft", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(answers.configConfigured.body);
  const writes: string[] = [];
  await page.route("**/v1/config/**", async (route) => {
    const request = route.request();
    if (request.method() !== "PUT") return route.fallback();
    const path = request.url().split("/v1/config/")[1]!;
    writes.push(path + " " + (request.postData() ?? ""));
    if (path === "load/provider") config.load.provider = request.postDataJSON();
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/consumption");
  await page.getByRole("combobox").first().click();
  await page.getByRole("option", { name: "LoadVrm" }).click();
  const key = page.locator('input[type="password"]').first();
  await expect(key).toHaveValue("");
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  expect(writes).toEqual(['load/provider "LoadVrm"']);
  await key.fill("unit-test-value");
  await page.getByRole("button", { name: "Apply and save" }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await expect(key).toHaveValue("");
  expect(writes.slice(1)).toEqual(['load/vrm/token "unit-test-value"', "file "]);
  app.check();
});

test("a confirmed reset goes to the file while cancel keeps the current settings", async ({
  page,
}) => {
  const app = await ingress(page);
  let resets = 0;
  await page.route("**/v1/config/reset", async (route) => {
    resets++;
    await route.fulfill({ json: JSON.parse(answers.configConfigured.body) });
  });
  await page.goto(base + "#/settings/backups");
  const reset = page.getByRole("button", { name: "Reset to file", exact: true });
  await reset.click();
  const confirm = page.getByRole("alertdialog");
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(confirm).toHaveCount(0);
  expect(resets).toEqual(0);
  await reset.click();
  await confirm.getByRole("button", { name: "Reset to file" }).click();
  await expect.poll(() => resets).toBe(1);
  app.check();
});

test("show expired schedules and reload on document visibility", async ({ page }) => {
  const app = await ingress(page);
  await page.clock.setFixedTime(new Date("2026-09-18T08:20:30Z"));
  await page.goto(base);
  await expect(page.getByText(/This plan has expired/)).toBeVisible();
  app.state.fresh = true;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByText(/This plan has expired/)).toHaveCount(0);
  await expect(page.getByText("No plan yet")).toBeVisible();
  app.check();
});

test("a missing server log does not block the rest of the system page", async ({ page }) => {
  const app = await ingress(page);
  await page.route("**/v1/logging/log?*", (route) =>
    route.fulfill({
      status: 500,
      contentType: "application/problem+json",
      body: answers.logsFailed.body,
    }),
  );
  await page.goto(base + "#/system");
  await expect(page.locator(".logs")).toContainText("Unavailable");
  await expect(page.getByRole("button", { name: "Refresh PVForecastImport" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "Restart server" })).toBeEnabled();
  app.check();
});
