import { readFile } from "node:fs/promises";
import { test, expect, type Page, type Route } from "@playwright/test";
import { base, fits, gate, ingress, newerServer, problem, recording } from "./ingress";
import { golden } from "../src/api/fixtures/golden";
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
  await expect(page.locator(".main-nav a > svg[aria-hidden=true]:not(:empty)")).toHaveCount(6);
  await expect(page.locator(".reading svg[aria-hidden=true]:not(:empty)")).toHaveCount(5);
  await page.getByRole("link", { name: "Forecast", exact: true }).click();
  await expect(page.locator("main")).toHaveAttribute("data-page", "/forecast");
  await page.reload();
  const range = page.getByRole("slider");
  await expect(range).toHaveAttribute("aria-valuetext", /10:15/);
  await range.press("ArrowRight");
  await expect(range).toHaveAttribute("aria-valuetext", /10:30/);
  await expect(page.locator(".track").first()).toBeVisible();
  await expect(page.locator(".axis-unit")).toHaveText("kW");
  await expect(page.getByText(/No forecast data from PVForecastImport/)).toBeVisible();
  const chart = page.locator('[data-slot="chart"]');
  await expect(chart).toHaveCSS("--color-solar", /\S/);
  await page.getByText("Prices", { exact: true }).click();
  await expect(chart).toHaveCSS("--color-price", /\S/);
  await expect(chart).toHaveCSS("--color-solar", "");
  await expect(page.locator(".legend")).toContainText("Feed-in tariff");
  await expect(page.locator(".axis-unit")).toHaveText("ct/kWh");
  await page.getByRole("button", { name: "Values by interval" }).click();
  await expect(page.locator("tbody tr")).toHaveCount(96);
  const selected = page.locator('tbody tr[aria-current="true"]');
  await expect(selected).toContainText("10:30");
  await range.press("ArrowRight");
  await expect(selected).toContainText("10:45");
  await expect(page.locator(".legend")).toContainText("10:45");
  const plotCursor = await page.locator(".plot .cursor").boundingBox();
  const trackCursor = await page.locator(".track .cursor").first().boundingBox();
  expect(plotCursor!.x).toBeCloseTo(trackCursor!.x, 0);
  await expect(page.locator(".plot")).toHaveCSS("height", "255px");
  await expect(page.getByRole("columnheader", { name: "Consumption" })).toBeVisible();
  await page.getByRole("button", { name: "Refresh forecasts" }).click();
  await expect(page.getByText("Forecasts refreshed")).toBeVisible();
  expect(app.calls).toContain("POST prediction/update?force_update=true");
  // A failed update may have renewed some forecasts: they are read, and the error stays.
  const seen = app.calls.length;
  await page.route("**/v1/prediction/update?*", (route) =>
    route.fulfill(problem(503, "Update failed", "One source did not answer")),
  );
  await page.getByRole("button", { name: "Refresh forecasts" }).click();
  await expect
    .poll(() => app.calls.slice(seen))
    .toEqual(expect.arrayContaining(["GET config", "GET prediction/overview"]));
  await expect(page.getByText("One source did not answer")).toBeVisible();
  await expect(page.getByText("Forecasts refreshed")).toHaveCount(0);
  // An older server leaves out the comparison without an error.
  expect(app.calls).toContain("GET prediction/overview");
  await expect(page.getByRole("heading", { name: "Forecast and reality" })).toHaveCount(0);
  app.check();
});

test("one reporting battery shows a partial reading without claiming the fleet is charging", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.route("**/v1/measurement/keys", (route) =>
    route.fulfill({ json: ["bat1-charge-power-w"] }),
  );
  await page.route("**/v1/measurement/series?*", (route) =>
    route.fulfill({
      json: { tz: "UTC", dtype: "float64", data: { "2026-09-16T08:20:25Z": 1200 } },
    }),
  );
  await page.goto(base);
  await expect(page.locator(".reading.battery")).toContainText("Partial reading");
  await expect(page.locator(".reading.battery")).toContainText("1.2");
  await expect(page.locator(".charge-level")).toContainText("Battery");
  app.check();
});

test("solar meters alone show partial production even without a forecast source", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.pvforecast = { provider: null, planes: null };
  config.measurement.pv_production_emr_keys = ["east", "west"];
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/measurement/keys", (route) => route.fulfill({ json: ["east"] }));
  await page.route("**/v1/measurement/series?*", (route) =>
    route.fulfill({
      json: {
        tz: "UTC",
        dtype: "float64",
        data: { "2026-09-16T08:05:00Z": 15, "2026-09-16T08:20:00Z": 15.5 },
      },
    }),
  );
  await page.goto(base);
  await expect(page.locator(".reading.battery")).toBeVisible();
  const solar = page.locator(".reading.solar");
  await expect(solar).toContainText("Partial reading");
  await expect(solar).toContainText("2.0");
  app.check();
});

test("reported actuator mode and planned mode stay visible together", async ({ page }) => {
  const app = await ingress(page);
  await page.route("**/v1/resource/status?resource_id=bat1", (route) =>
    route.fulfill({
      json: {
        type: "FRBCActuatorStatus",
        active_operation_mode_id: "FORCED_CHARGE",
        operation_mode_factor: 1,
        transition_timestamp: "2026-09-16T08:20:28Z",
      },
    }),
  );
  await page.goto(base + "#/devices/bat1");
  const detail = page.locator('[aria-labelledby="device-title"]');
  await expect(detail.getByRole("status")).toContainText("Reported mode differs from the plan");
  await expect(detail).toContainText("Charge from grid");
  await expect(detail).toContainText("Hold");
  await expect(detail).toContainText("Last transition");
  await expect(detail).not.toContainText("Measured power");
  app.check();
});

test("scheduled runs report the active stage in both languages", async ({ page }) => {
  const app = await ingress(page);
  await page.route("**/v1/runtime", async (route) => {
    await route.fulfill({
      json: {
        started_at: "2026-09-16T08:20:30Z",
        revision: 1,
        queued: 0,
        draining: false,
        running: "scheduled",
        stage: "FORECAST_RETRIEVAL",
        storage: {
          active: "SQLite",
          requested: "SQLite",
          pending: 0,
          folder_changed: false,
          restart_required: false,
        },
        operations: [],
        jobs: [],
      },
    });
  });
  await page.goto(base);
  await expect(page.getByRole("status")).toContainText("Updating forecasts");
  await page.getByRole("button", { name: "Switch to German" }).click();
  await expect(page.getByRole("status")).toContainText("Prognosen werden aktualisiert");
  app.check();
});

const workload = {
  control_slots: 96,
  tail_slots: 24,
  forecast_slots: 192,
  cycle_slots: 19200,
  warnings: ["Many appliance cycles can slow down planning."],
  errors: [],
};

test("Plan now shows the estimated work and allows a heavy run", async ({ page }) => {
  const app = await ingress(page);
  app.state.workload = (route) => route.fulfill({ json: workload });
  await page.goto(base);
  await expect(page.locator(".flow")).toBeVisible();
  expect(app.calls).not.toContain("GET energy-management/workload");
  await page.getByRole("button", { name: "Plan now" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Estimated workload" })).toBeVisible();
  await expect(dialog.getByRole("term")).toHaveText([
    "Control intervals",
    "Extra lookahead intervals",
    "Forecast intervals",
    "Appliance cycles × control intervals",
  ]);
  await expect(dialog.getByRole("definition")).toHaveText(["96", "24", "192", "19,200"]);
  await expect(dialog.getByText(workload.warnings[0]!)).toBeVisible();
  // Layout widths ignore the opening animation.
  const [footer, content] = await dialog.evaluate((box) => [
    box.querySelector<HTMLElement>('[data-slot="dialog-footer"]')!.offsetWidth,
    box.clientWidth,
  ]);
  expect(footer).toBe(content);
  const override = dialog.getByRole("switch").first();
  await override.click();
  await expect(dialog.getByText("1 value for this run", { exact: true })).toBeVisible();
  await override.click();
  await dialog.getByRole("button", { name: "Start planning" }).click();
  await expect(dialog).toHaveCount(0);
  expect(app.calls).toContain("POST energy-management/run");
  app.check();
});

test("German setting errors prevent submission until a new preview clears them", async ({
  page,
}) => {
  const app = await ingress(page);
  const error = "devices.home_appliances.dishwasher.num_cycles exceeds the limit.";
  app.state.workload = (route) =>
    route.fulfill({ json: { ...workload, tail_slots: 0, cycle_slots: null, errors: [error] } });
  await page.setViewportSize({ width: 320, height: 760 });
  await page.goto(base + "#/devices/bat1");
  await page.getByRole("button", { name: "Switch to German" }).click();
  await page.getByRole("button", { name: "Mit Änderungen neu planen" }).click();
  const dialog = page.getByRole("dialog");
  const start = dialog.getByRole("button", { name: "Planung starten" });
  await expect(dialog.getByText("Geschätzter Rechenaufwand")).toBeVisible();
  await expect(dialog.getByRole("definition")).toHaveText(["96", "0", "192", "Nicht verfügbar"]);
  await expect(dialog.getByText("Korrigiere vor der Planung diese Einstellungen")).toBeVisible();
  await expect(dialog.getByText(error)).toBeVisible();
  await expect(start).toBeDisabled();
  await expect(start).toHaveAccessibleDescription(/dishwasher\.num_cycles/);
  await dialog.locator("form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  app.state.workload = (route) => route.fulfill({ json: workload });
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(start).toBeEnabled();
  await expect(start).toHaveAccessibleDescription("");
  await expect(dialog.getByText(error)).toHaveCount(0);
  await expect(dialog.getByText("19.200")).toBeVisible();
  expect(app.calls).not.toContain("POST energy-management/run");
  app.check();
});

test("a closed preview cannot block a later run when the new check times out", async ({ page }) => {
  const app = await ingress(page);
  const hold = Promise.withResolvers<void>();
  app.state.workload = async (route) => {
    await hold.promise;
    await route.fulfill({ json: { ...workload, errors: ["Old setting error"] } });
  };
  await page.goto(base);
  const open = page.getByRole("button", { name: "Plan now" });
  const dialog = page.getByRole("dialog");
  const start = dialog.getByRole("button", { name: "Start planning" });
  const path = base + "v1/energy-management/workload";
  const first = page.waitForRequest(path);
  await open.click();
  const request = await first;
  const cancelled = page.waitForEvent("requestfailed", (r) => r === request);
  await page.keyboard.press("Escape");
  await cancelled;
  await expect(dialog).toHaveCount(0);
  const next = page.waitForRequest(path);
  await open.click();
  await next;
  await expect(start).toBeDisabled();
  await page.clock.fastForward(2_000);
  await expect(start).toBeEnabled();
  hold.resolve();
  await expect(dialog).not.toContainText("Old setting error");
  await start.click();
  await expect(dialog).toHaveCount(0);
  expect(app.calls).toContain("POST energy-management/run");
  app.check();
});

const failedRun = "00000000-0000-4000-8000-000000000002";
test("a failed run retains the plan, blocks duplicates and can be retried", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base);
  await page.getByRole("button", { name: "Plan now" }).click();
  await expect(
    page
      .getByRole("dialog")
      .getByRole("button", { name: "Close", exact: true })
      .locator("svg[aria-hidden=true]:not(:empty)"),
  ).toBeVisible();
  const hold = Promise.withResolvers<void>();
  app.state.run = async (route) => {
    await hold.promise;
    return route.fulfill({
      status: 422,
      contentType: "application/problem+json",
      json: { ...JSON.parse(answers.runFailed.body), report_id: failedRun },
    });
  };
  const start = page.getByRole("button", { name: "Start planning" });
  await expect(page.getByRole("dialog")).toContainText("The plan has 96 intervals");
  await start.click();
  await expect(start).toBeDisabled();
  await expect(page.getByRole("dialog")).toContainText("Planning…");
  hold.resolve();
  await expect(page.getByRole("dialog")).toContainText("Missing or invalid PV");
  const report = new RegExp(`#/system\\?report=${failedRun}$`);
  await expect(
    page.getByRole("dialog").getByRole("link", { name: "Open the report" }),
  ).toHaveAttribute("href", report);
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
  await page.clock.install();
  const app = await ingress(page);
  await newerServer(page);
  await page.goto(base + "#/system?report=" + failedRun);
  const report = page.getByRole("dialog", { name: /^Report · Sep 16/ });
  await expect(report).toContainText('"error": "KeyError"');
  const file = page.waitForEvent("download");
  await report.getByRole("button", { name: "Download" }).click();
  expect((await file).suggestedFilename()).toBe(failedRun + ".json");
  await report.getByRole("button", { name: "Close", exact: true }).click();
  await expect(page.getByRole("button", { name: /^View the report of/ })).toHaveCount(3);
  await expect(page.getByText("plan 1 ready")).toBeVisible();
  await expect(page.getByText("Active storage")).toBeVisible();
  await expect(page.getByRole("button", { name: "Refresh PVForecastImport" })).toBeEnabled();
  const before = app.calls.length;
  await page.getByRole("combobox", { name: "All levels" }).click();
  await page.getByRole("option", { name: "WARNING", exact: true }).click();
  await page.getByRole("searchbox", { name: "Message or provider" }).fill("market");
  await page.getByRole("button", { name: "Filter", exact: true }).click();
  await expect.poll(() => app.calls.some((x) => x.includes("contains=market"))).toBe(true);
  await expect(page.getByRole("button", { name: "Filter", exact: true })).toBeEnabled();
  expect(app.calls.slice(before).at(0)).toContain("level=WARNING");
  expect(app.calls.slice(before)).toEqual([
    expect.stringMatching(/^GET logging\/log\?.*contains=market/),
  ]);
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect
    .poll(() => app.calls.filter((call) => call.includes("contains=market")).length)
    .toBe(2);
  await expect
    .poll(() => app.calls.filter((call) => call === "GET admin/database/stats").length)
    .toBe(2);
  await page.getByRole("button", { name: "Refresh PVForecastImport" }).click();
  await expect(page.getByText("Forecasts refreshed")).toBeVisible();
  const reads = () => app.calls.filter((call) => call === "GET admin/database/stats").length;
  const seen = reads();
  await page.route("**/v1/prediction/update/PVForecastImport*", (route) =>
    route.fulfill(problem(503, "Update failed", "One source did not answer")),
  );
  await page.getByRole("button", { name: "Refresh PVForecastImport" }).click();
  await expect(page.getByText("One source did not answer")).toBeVisible();
  await expect.poll(reads).toBeGreaterThan(seen);
  await expect(page.getByText("One source did not answer")).toBeVisible();
  await page.getByRole("button", { name: "Restart server" }).click();
  expect(app.calls).not.toContain("POST admin/server/restart");
  await page.getByRole("alertdialog").getByRole("button", { name: "Restart server" }).click();
  await expect(page.getByRole("status")).toContainText("Waiting for the server");
  expect(app.calls).toContain("POST admin/server/restart");
  const original = JSON.parse(answers.health.body);
  await page.route("**/v1/health", (route) =>
    route.fulfill({ json: { ...original, pid: original.pid + 1 } }),
  );
  await page.clock.fastForward(4000);
  await expect(page.getByRole("status")).toContainText("Done");
  expect(app.calls.filter((call) => call === "POST admin/server/restart")).toHaveLength(1);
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
    await newerServer(page);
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
      "models",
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
      if (path === "forecast") {
        const review = page.locator("section", { has: page.locator("table") });
        await expect(review).toHaveCount(2);
        await expect(review.last()).toContainText(language === "de" ? "32,1" : "32.1");
        const ends =
          language === "de"
            ? /^Niedrigste und höchste Grenze der Stundenbereiche: wahrscheinlich 7,0 und /
            : /^Lowest and highest end of the hourly ranges: likely 7\.0 and /;
        await expect(review.first().getByRole("cell", { name: ends })).toBeVisible();
        const table = review.first().locator("div:has(> table)");
        if (width >= 390)
          expect(await table.evaluate((box) => box.scrollWidth - box.clientWidth)).toBe(0);
        await page.getByRole("button", { name: /^(Price ranges by|Preisbereiche je)/ }).click();
        const hours = review.first().getByRole("table").last().locator("tbody tr");
        await expect(hours).toHaveCount(24);
        await expect(hours.first()).toContainText(
          language === "de" ? /[\d,]+ bis [\d,]+/ : /[\d.]+ to [\d.]+/,
        );
      }
      if (path === "models") await expect(page.locator("main h2")).toHaveCount(6);
      await expect(page.locator("main")).not.toContainText(/(?:devices|ui|settings|models)\.\w+/, {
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
  await expect(page.locator(".settings [data-slot=badge][role=status]")).toHaveText(
    "1 change not applied",
  );
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  expect(sent).toEqual(["general/latitude 51.5", "file "]);
  // A page that loads later tells what the server knows about the file, and saves only that.
  config.general.config_save_mode = "MANUAL";
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  app.state.settings = { saved: false, pending: false };
  await page.reload();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  // A server that does not tell leaves it open.
  app.state.settings = null;
  await page.reload();
  await expect(page.getByText("Not known whether saved")).toBeVisible();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toHaveCount(0);
  app.state.settings = { saved: false, pending: false };
  await page.reload();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  expect(sent).toEqual(["general/latitude 51.5", "file ", "file "]);
  app.check();
});

test("manual state of charge uses a factor, and a run uses percentages", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/devices/bat1");
  await expect(page.locator('[aria-labelledby="reading-title"] > .muted')).toHaveCSS(
    "margin-bottom",
    "16px",
  );
  const link = page.locator(".facts .field-link").first();
  const color = () => link.evaluate((el) => getComputedStyle(el).color);
  const resting = await color();
  await link.hover();
  await expect.poll(color).not.toBe(resting);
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
  const reveal = page.getByRole("button", { name: "Show value" }).first();
  await reveal.click();
  await expect(page.locator(".secret input").first()).toHaveAttribute("type", "text");
  await reveal.click();
  await expect(key).toBeVisible();
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  expect(writes).toEqual(['load/provider "LoadVrm"']);
  await key.fill("unit-test-value");
  await page.getByRole("button", { name: "Apply and save" }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await expect(key).toHaveValue("");
  expect(writes.slice(1)).toEqual(['load/vrm/token "unit-test-value"', "file "]);
  // A refused replacement stays in its field, and the answer that repeats it is not shown.
  let etag = '"1"';
  let refuse = true;
  const tags: (string | undefined)[] = [];
  await page.route("**/v1/config/load/vrm/token", (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fulfill({ json: "***", headers: { etag } });
    tags.push(request.headers()["if-match"]);
    if (!refuse) return route.fulfill({ json: config });
    const detail = "Not a token: " + request.postDataJSON();
    return route.fulfill(problem(422, "Refused", detail));
  });
  await key.fill("unit-test-other");
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await apply.click();
  await expect(page.getByText(/refused the new value/).first()).toBeVisible();
  await expect(page.getByText(/unit-test-other/)).toHaveCount(0);
  await page.goto(base + "#/settings/weather");
  await expect(key).toHaveCount(0);
  await page.goto(base + "#/settings/consumption");
  await expect(key).toHaveValue("unit-test-other");
  // The mask looks the same after somebody else replaced the secret: only its tag tells.
  etag = '"2"';
  refuse = false;
  await apply.click();
  await expect(page.getByText(/changed on the server after you edited it/)).toBeVisible();
  await page.getByRole("button", { name: "Keep my change" }).click();
  await apply.click();
  await expect(key).toHaveValue("");
  expect(tags).toEqual(['"1"', '"2"']);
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

test("a restore without an answer allows no save before the settings are read again", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.general.config_save_mode = "MANUAL";
  // This server does not tell what it still works on.
  app.state.settings = null;
  let readable = true;
  let saves = 0;
  const lost = { status: 502, json: { title: "Bad gateway", status: 502 } };
  await page.route("**/v1/config", (route) => route.fulfill(readable ? { json: config } : lost));
  await page.route("**/v1/config/file", (route) => {
    saves += 1;
    return route.fulfill({ json: config });
  });
  await page.route("**/v1/config/backup", (route) =>
    route.fulfill({ json: { b1: { date_time: "2026-09-15T08:00:00Z", version: "0.4.0" } } }),
  );
  await page.route("**/v1/config/revert?*", (route) => {
    readable = false;
    config.general.latitude = 47.5;
    return route.fulfill(lost);
  });
  await page.goto(base + "#/settings/backups");
  await page.getByRole("button", { name: "Restore", exact: true }).first().click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Restore" }).click();
  const unread = page.getByText(/could not be read again/);
  await expect(unread).toBeVisible();
  const save = page.getByRole("button", { name: "Save", exact: true });
  await expect(save).toBeDisabled();
  await expect(page.getByText("Not known whether saved").first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Reset to file" })).toBeDisabled();
  await page.getByRole("link", { name: "Home & location" }).click();
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  await expect(latitude).toBeDisabled();
  // Leaving the page does not end the lock, and neither does another failed read.
  await page.getByRole("link", { name: "System", exact: true }).click();
  await page.getByRole("link", { name: /^Settings/ }).click();
  const retry = page.locator(".content").getByRole("button", { name: "Try again" });
  await retry.click();
  await expect(retry).toBeEnabled();
  await expect(save).toHaveCount(0);
  // The page also tries by itself.
  readable = true;
  await expect(latitude).toHaveValue("47.5");
  await expect(unread).toHaveCount(0);
  await expect(page.getByText(/not known whether all settings were replaced/)).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  expect(saves).toBe(0);
  await save.click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  expect(saves).toBe(1);
  app.check();
});

test("a queued restore keeps saving locked until its settings are read", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.general.config_save_mode = "MANUAL";
  const reads = gate();
  await page.route("**/v1/config", async (route) => {
    const json = structuredClone(config);
    await reads.pass();
    return route.fulfill({ json });
  });
  await page.route("**/v1/config/backup", (route) =>
    route.fulfill({ json: { b1: { date_time: "2026-09-15T08:00:00Z", version: "0.4.0" } } }),
  );
  await page.route("**/v1/config/revert?*", (route) => {
    app.state.settings = { saved: false, pending: true };
    return route.fulfill({ status: 504, json: { title: "Gateway timeout", status: 504 } });
  });
  await page.goto(base + "#/settings/backups");
  await page.getByRole("button", { name: "Restore", exact: true }).first().click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Restore" }).click();
  // The settings can be read, but they are still the ones from before the restore.
  const queued = page.getByText(/^Wattwerk is still working on a change of the settings/);
  await expect(queued).toBeVisible();
  await page.getByRole("link", { name: "Home & location" }).click();
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  const save = page.getByRole("button", { name: "Save", exact: true });
  await expect(latitude).toBeDisabled();
  await expect(save).toHaveCount(0);
  reads.close();
  config.general.latitude = 47.5;
  app.state.revision += 1;
  app.state.settings = { saved: false, pending: false };
  await expect.poll(() => reads.waiting()).toBeGreaterThan(0);
  await expect(save).toHaveCount(0);
  await expect(latitude).toBeDisabled();
  reads.open();
  await expect(latitude).toHaveValue("47.5");
  await expect(latitude).toBeEnabled();
  await expect(page.getByText(/not known whether all settings were replaced/)).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  await expect(save).toBeEnabled();
  expect(app.calls.some((call) => call.startsWith("PUT config/"))).toBe(false);
  app.check();
});

/** Settings in MANUAL mode with another client that can change them while an answer waits. */
async function twoClients(page: Page) {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  Object.assign(config.general, { config_save_mode: "MANUAL", latitude: 45 });
  app.state.scripted = true;
  const answers = gate();
  const files: number[] = [];
  /** What another client did, with the state the server has then. */
  const change = (latitude: number, settings: { saved: boolean; pending: boolean }) => {
    config.general.latitude = latitude;
    app.state.revision += 1;
    app.state.settings = settings;
  };
  const header = "x-wattwerk-settings";
  const answer = () => ({
    json: structuredClone(config),
    headers: { [header]: `settings-${app.state.revision}` },
  });
  /** What another client does when the server has the request, before or after it is handled. */
  const between = { check: () => {}, write: () => {}, file: () => {}, lost: false };
  /** The server refuses a write of a client that has not seen the settings in effect. */
  const outdated = (route: Route) => {
    const seen = route.request().headers()[header];
    return seen !== undefined && seen !== answer().headers[header]
      ? route.fulfill(problem(412, "Settings changed meanwhile", "Read them again"))
      : null;
  };
  await page.route("**/v1/config", (route) => route.fulfill(answer()));
  await page.route(/\/v1\/config\/general\/(latitude|longitude)$/, async (route) => {
    const name = route.request().url().split("/").at(-1)!;
    if (route.request().method() === "GET") {
      if (name === "longitude") between.check();
      return route.fulfill({ json: config.general[name] });
    }
    const refused = outdated(route);
    if (refused) return refused;
    config.general[name] = route.request().postDataJSON();
    change(config.general.latitude, { saved: false, pending: false });
    const reply = answer();
    if (name === "longitude") between.write();
    await answers.pass();
    if (between.lost) return route.abort("connectionreset");
    return route.fulfill(reply);
  });
  await page.route("**/v1/config/file", (route) => {
    between.file();
    const refused = outdated(route);
    if (refused) return refused;
    files.push(config.general.latitude);
    app.state.settings = { saved: true, pending: false };
    return route.fulfill(answer());
  });
  await page.goto(base + "#/settings/location");
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  const longitude = page.getByLabel("Longitude (°)", { exact: true });
  const enter = async (value: string, field = latitude) => {
    await field.fill(value);
    await field.press("Tab");
  };
  return { app, config, change, between, answers, files, latitude, longitude, enter };
}

test("a restore between two writes or before the save is not saved with them", async ({ page }) => {
  const { app, config, change, between, files, latitude, longitude, enter } =
    await twoClients(page);
  const changed = page.getByText(/^The settings changed on the server meanwhile/);
  const save = page.getByRole("button", { name: "Apply and save", exact: true });
  const interval = config.general.config_save_interval_sec;
  const restore = () => {
    // Nothing this page edits, and at the last moment only a secret, which no answer shows.
    config.general.config_save_interval_sec += 60;
    change(config.general.latitude, { saved: false, pending: false });
  };
  const rotate = () => change(config.general.latitude, { saved: false, pending: false });
  for (const [moment, other, open] of [
    ["check", restore, true],
    ["write", restore, false],
    ["write", rotate, false],
    ["file", rotate, false],
  ] as const) {
    const at = String(Number(config.general.latitude) + 1);
    await enter(at);
    await enter(at, longitude);
    between[moment] = () => {
      between[moment] = () => {};
      other();
    };
    await save.click();
    await expect(changed, moment).toBeVisible();
    await expect(page.getByText("In effect, not saved")).toHaveCount(open ? 0 : 1);
    expect(files).toEqual([]);
    // The edit that was not written stays open.
    await expect(longitude).toHaveValue(at);
    await expect(page.getByText("1 change not applied", { exact: true })).toHaveCount(open ? 1 : 0);
    if (open) await page.getByRole("button", { name: "Apply", exact: true }).click();
    await expect(page.getByText("In effect, not saved")).toBeVisible();
  }
  expect(config.general.config_save_interval_sec).toBe(interval + 120);
  // The other client has the value of the second write already, but another one for the first.
  await enter("60");
  await enter("61", longitude);
  between.check = () => {
    between.check = () => {};
    config.general.longitude = 61;
    change(47, { saved: false, pending: false });
  };
  await save.click();
  await expect(changed).toBeVisible();
  await expect(latitude).toHaveValue("47");
  await expect(longitude).toHaveValue("61");
  // An answer that got lost does not tell what else happened.
  await enter("48");
  between.lost = true;
  await save.click();
  await expect(page.getByText(/^Wattwerk did not confirm every change/)).toBeVisible();
  await expect(latitude).toHaveValue("48");
  between.lost = false;
  // A secret that was replaced since the page read the settings.
  await enter("49");
  rotate();
  await save.click();
  await expect(changed).toBeVisible();
  expect(files).toEqual([]);
  // A computed value, e.g. after the first plan, is no change of the settings.
  config.optimization.keys = ["computed"];
  await save.click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await expect(changed).toHaveCount(0);
  expect(files).toEqual([49]);
  app.check();
});

test("a failed refresh no longer says that the settings are saved", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/location");
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  app.state.offline = true;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByText("Not known whether saved")).toBeVisible();
  await expect(page.getByText("Saved", { exact: true })).toHaveCount(0);
  app.state.offline = false;
  await refreshSettings(page);
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  app.check();
});

test("a link opens the section around its field on a page that is open already", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.adapter.homeassistant.config_entity_ids = { interval: "sensor.interval" };
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  const follow = (query: string) =>
    page.evaluate((to) => {
      location.hash = "#/settings/advanced?" + to;
    }, query);
  const entry = "adapter/homeassistant/config_entity_ids/interval";
  const field = page.locator(`[id="field-${entry}"]`);
  await page.goto(base + "#/settings/advanced?part=adapter");
  await expect(page.getByLabel("Port", { exact: true }).first()).toBeVisible();
  await expect(field).toHaveCount(0);
  await follow("part=adapter&path=" + entry);
  await expect(field.locator("input")).toBeFocused();
  // It can be closed again, and the next link opens it again.
  const trigger = page.locator(".content button[aria-expanded=true]");
  await trigger.click();
  await expect(field).toHaveCount(0);
  await follow("part=adapter");
  await follow("part=adapter&path=" + entry);
  await expect(field.locator("input")).toBeFocused();
  app.check();
});

test("a restore that waits when the write is answered is not saved with it", async ({ page }) => {
  const { app, change, answers, files, latitude, enter } = await twoClients(page);
  await enter("51");
  answers.close();
  await page.getByRole("button", { name: "Apply and save", exact: true }).click();
  await expect.poll(() => answers.waiting()).toBe(1);
  change(51, { saved: false, pending: true });
  answers.open();
  await expect(page.getByText(/^Wattwerk is still working on a change/)).toBeVisible();
  await expect(latitude).toBeDisabled();
  change(47, { saved: false, pending: false });
  await expect(latitude).toBeEnabled();
  await expect(latitude).toHaveValue("47");
  expect(files).toEqual([]);
  await expect(page.getByText(/^The settings were read again/)).toBeVisible();
  // A restore that is done by then is not saved unseen either.
  await enter("51");
  answers.close();
  await page.getByRole("button", { name: "Apply and save", exact: true }).click();
  await expect.poll(() => answers.waiting()).toBe(1);
  change(48, { saved: false, pending: false });
  answers.open();
  await expect(latitude).toHaveValue("48");
  await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  expect(files).toEqual([]);
  // The user has seen them now and decides.
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  expect(files).toEqual([48]);
  app.check();
});

test("a late answer to a write does not hide a later reset", async ({ page }) => {
  const { app, change, answers, latitude, enter } = await twoClients(page);
  await enter("47");
  answers.close();
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect.poll(() => answers.waiting()).toBe(1);
  change(49, { saved: true, pending: false });
  answers.open();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  await expect(latitude).toHaveValue("49");
  await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
  app.check();
});

test("a value the file cannot hold and a late automatic save are explained", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/config/file", (route) => route.fulfill({ json: config }));
  Object.assign(app.state, { unstorable: true, settings: { saved: false, pending: false } });
  await page.goto(base + "#/settings/location");
  await expect(page.getByText(/^Changes are saved automatically every/)).toBeVisible();
  const interval = config.general.config_save_interval_sec * 1000;
  await page.clock.setFixedTime(Date.parse("2026-09-16T08:20:30Z") + 2 * interval + 40_000);
  await refreshSettings(page);
  await expect(page.getByText(/has not saved the changes automatically yet/)).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText(/cannot keep one of the values in effect/)).toBeVisible();
  await expect(page.getByText(/has not saved the changes automatically yet/)).toBeVisible();
  await expect(page.getByText("Saved", { exact: true })).toHaveCount(0);
  // A server that knows it before promises no automatic save.
  app.state.settings = { saved: false, pending: false, autosave: false };
  await page.clock.setFixedTime(Date.parse("2026-09-16T08:20:30Z"));
  await page.reload();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  await expect(page.getByText(/^Changes are unsaved/)).toBeVisible();
  await expect(page.getByText(/^Changes are saved automatically/)).toHaveCount(0);
  app.check();
});

test("a confirmed reset discards open edits unless the server refused it", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  let answer: ReturnType<typeof problem> | { status: number; body: string } = problem(
    409,
    "Refused",
    "No reset now",
  );
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/config/reset", (route) => route.fulfill(answer));
  await page.goto(base + "#/settings/location");
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  const before = await latitude.inputValue();
  await latitude.fill("51.5");
  await latitude.press("Tab");
  const reset = async () => {
    await page.getByRole("link", { name: /^Save & backups/ }).click();
    await page.getByRole("button", { name: "Reset to file" }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Reset to file" }).click();
  };
  await reset();
  await expect(page.getByText("No reset now")).toBeVisible();
  await expect(page.getByText("1 change not applied", { exact: true })).toBeVisible();
  answer = { status: 502, body: "Bad gateway" };
  await reset();
  await expect(page.getByText("1 change not applied", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Saved", { exact: true }).first()).toBeVisible();
  await expect(page.getByText(/not known whether all settings were replaced/)).toBeVisible();
  await page.getByRole("link", { name: "Home & location" }).click();
  await expect(latitude).toHaveValue(before);
  app.check();
});

test("show expired schedules and reload on document visibility", async ({ page }) => {
  const app = await ingress(page);
  await page.clock.setFixedTime(new Date("2026-09-18T08:20:30Z"));
  await page.goto(base);
  await expect(page.getByText(/This plan has expired/)).toBeVisible();
  await expect(page.locator(".plans")).not.toContainText("No plan yet");
  app.state.fresh = true;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByText(/This plan has expired/)).toHaveCount(0);
  await expect(page.getByText("No plan yet")).toBeVisible();
  app.check();
});

test("a slow log request leaves diagnostics available and cannot overwrite a refresh", async ({
  page,
}) => {
  const app = await ingress(page);
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(
    "**/v1/logging/log?*",
    async (route) => {
      await delayed;
      await route.fulfill({ status: 500, json: { detail: "log unavailable" } });
    },
    { times: 1 },
  );
  await page.goto(base + "#/system");
  await expect(page.locator(".logs")).toContainText("Loading log");
  await expect(page.getByRole("button", { name: "Refresh PVForecastImport" })).toBeEnabled();
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(page.locator(".logs")).toContainText("plan 1 ready");
  const failed = page.waitForResponse(
    (r) => r.url().includes("logging/log?") && r.status() === 500,
  );
  release();
  await failed;
  await expect(page.locator(".logs")).toContainText("plan 1 ready");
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

test("a six-node home can submit heat blocks, plug-in slots and a temporary absence", async ({
  page,
}) => {
  const app = await ingress(page);
  // No parity recording contains an active heat pump. Extend the recorded home
  // with a ThermalPlan in the shape defined by the reference schema.
  const config = JSON.parse(answers.configConfigured.body);
  config.devices.heat_sources = {
    hp1: {
      device_id: "hp1",
      kind: "heat_pump",
      enabled: true,
      max_electric_power_w: 3000,
      zone_ids: ["living"],
    },
  };
  config.thermal.zones = {
    living: { zone_id: "living", room_temperature_measurement_key: "living-temperature-degc" },
  };
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/energy-management/thermal-plan", (route) =>
    route.fulfill({
      json: [
        {
          zone_id: "living",
          plan_id: "room",
          source: "hp1",
          revision: 1,
          basis_control_revision: 0,
          issued_at: "2026-09-16T08:20:30Z",
          valid_until: "2026-09-16T09:15:00Z",
          intervals: [
            {
              start_datetime: "2026-09-16T08:15:00Z",
              end_datetime: "2026-09-16T09:15:00Z",
              min_temperature_c: 19,
              target_temperature_c: 21,
              max_temperature_c: 23,
              heating_allowed: true,
            },
          ],
        },
      ],
    }),
  );
  await page.setViewportSize({ width: 320, height: 760 });
  await page.goto(base);
  await expect(page.locator(".reading")).toHaveCount(6);
  await fits(page);
  await page.goto(base + "#/devices/hp1");
  await expect(page.getByRole("heading", { name: "Zone living" })).toBeVisible();
  await expect(page.getByText(/Now 21.0 °C/)).toBeVisible();
  await fits(page);
  await page.getByRole("button", { name: "Plan again with changes" }).click();
  const dialog = page.getByRole("dialog");
  for (const name of ["Plug-in time of ev1", "Block of hp1", "Absence for this run"]) {
    await dialog.getByRole("switch", { name }).click();
  }
  await fits(page);
  const request = page.waitForRequest("**/v1/energy-management/run");
  await dialog.getByRole("button", { name: "Start planning" }).click();
  const body = (await request).postDataJSON();
  expect(body).toMatchObject({
    heat_source_blocks: {
      hp1: [{ start: "2026-09-16T09:20:00.000Z", end: "2026-09-16T11:20:00.000Z" }],
    },
    absences: [{ start: "2026-09-16T08:20:00.000Z", end: "2026-09-16T16:20:00.000Z" }],
    changed_devices: ["hp1"],
  });
  expect(body.vehicle_available.ev1).toHaveLength(96);
  expect(body.vehicle_available.ev1.filter(Boolean)).toHaveLength(49);
  await expect(dialog).toHaveCount(0);
  app.check();
});

test("price defaults survive edits, explicit resets and omitted response keys", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  const writes: string[] = [];
  await page.route("**/v1/config/prediction/*", (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fallback();
    const key = request.url().split("/").at(-1)!;
    const value = request.postDataJSON();
    writes.push(`${request.method()} ${key} ${value}`);
    if (value === 35 || value === false) delete config.prediction[key];
    else config.prediction[key] = value;
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/prices");
  const days = page.getByLabel("Price forecast lookback (days)", { exact: true });
  const keep = page.getByRole("switch", { name: "Keep price history indefinitely" });
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await expect(days).toHaveValue("35");
  await expect(keep).not.toBeChecked();
  await expect(keep).toHaveAccessibleDescription(
    /Only with SQLite.*electricity prices and feed-in tariffs/,
  );
  await keep.press("Space");
  await keep.press("Space");
  await expect(apply).toHaveCount(0);
  await days.fill("");
  await days.press("Tab");
  await expect(apply).toBeDisabled();
  await days.fill("90");
  await keep.press("Space");
  await apply.click();
  await expect(apply).toHaveCount(0);
  await expect(days).toHaveValue("90");
  await expect(keep).toBeChecked();
  await days.fill("35");
  await keep.press("Space");
  await apply.click();
  await expect(apply).toHaveCount(0);
  await expect(days).toHaveValue("35");
  await expect(keep).not.toBeChecked();
  expect(writes).toEqual([
    "PUT price_lookback_days 90",
    "PUT keep_price_history true",
    "PUT price_lookback_days 35",
    "PUT keep_price_history false",
  ]);
  await page.getByRole("button", { name: "Switch to German" }).click();
  await expect(
    page.getByRole("switch", { name: "Preisverlauf dauerhaft speichern" }),
  ).toHaveAccessibleDescription(/Nur mit SQLite/);
  app.check();
});

test("the overview names skipped heat sources and preserves the planning reason", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.devices.heat_sources = { hp1: { device_id: "hp1", kind: "heat_pump", enabled: true } };
  const report = JSON.parse(recording("report"));
  report.warnings = [
    {
      code: "thermal_not_planned",
      devices: ["hp1", "hp2"],
      message: "No recent room temperature for the hall.",
    },
    { code: "presence_missing", devices: ["hp1"], message: "No readings for Kitchen." },
    { code: "presence_stale", devices: ["hp1"], message: "Hall readings are stale." },
    {
      code: "presence_insufficient_history",
      devices: ["hp1"],
      message: "Short history for Study.",
    },
    { code: "thermal_heat_plan_failed", devices: ["hp1"], message: "Solver failed." },
  ];
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/energy-management/optimization/solution/OHMRAKEL42", (route) =>
    route.fulfill({ json: report }),
  );
  await page.goto(base);
  const notice = page
    .locator(".notice")
    .filter({ hasText: "No recent room temperature for the hall." });
  await expect(notice).toContainText("Heating not planned");
  await expect(notice).toContainText("hp1, hp2");
  await expect(page.locator(".notice.warning").filter({ hasText: "hp1" })).toContainText([
    "Heating not planned",
    "No presence readings for heating",
    "Outdated presence readings for heating",
    "Too little presence history for heating",
    "Heat plan could not be computed",
  ]);
  await page.getByRole("button", { name: "Switch to German" }).click();
  await expect(notice).toContainText("Heizung nicht eingeplant");
  await page.goto(base + "#/devices/hp1");
  const notes = page.getByRole("region", { name: "Hinweise der Planung" });
  await expect(notes.getByRole("listitem")).toContainText([
    "No recent room temperature for the hall.",
    "No readings for Kitchen.",
    "Hall readings are stale.",
    "Short history for Study.",
    "Solver failed.",
  ]);
  await expect(notes).toContainText("Veraltete Anwesenheitsdaten für die Heizung");
  app.check();
});

test("the weather preset stages the online order and age until Apply", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.weather.provider = "WeatherImport";
  const writes: Record<string, unknown> = {};
  await page.route(base + "v1/config", (route) => route.fulfill({ json: config }));
  await page.route(base + "v1/config/*/*", (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fallback();
    const [section, key] = request.url().split("/").slice(-2) as [string, string];
    expect(request.method()).toBe("PUT");
    const value = request.postDataJSON();
    config[section][key] = value;
    writes[section + "/" + key] = value;
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/weather");
  const preset = page.getByRole("button", { name: "Use recommended settings" });
  await expect(preset).toHaveAccessibleDescription(/OpenMeteo.*BrightSky.*ClearOutside.*3 hours/);
  const provider = page.getByRole("combobox", { name: "Provider" });
  await expect(provider).toContainText("WeatherImport");
  await preset.press("Enter");
  await expect(provider).toContainText("OpenMeteo");
  await expect(
    page.getByRole("group", { name: "Fallback providers" }).getByRole("listitem"),
  ).toHaveText([/1\.\s*BrightSky/, /2\.\s*ClearOutside/]);
  await expect(page.getByLabel("Maximum forecast age (hours)", { exact: true })).toHaveValue("3");
  expect(writes).toEqual({});
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await apply.click();
  await expect(apply).toHaveCount(0);
  expect(writes).toEqual({
    "weather/provider": "OpenMeteo",
    "prediction/weather_fallback_providers": ["BrightSky", "ClearOutside"],
    "prediction/weather_max_age_hours": 3,
  });
  await page.setViewportSize({ width: 320, height: 760 });
  await page.getByRole("button", { name: "Switch to German" }).click();
  await expect(page.getByRole("button", { name: "Empfehlung übernehmen" })).toBeVisible();
  await fits(page);
  app.check();
});

test("weather fallbacks keep their order and reset without changing the primary provider", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.weather.provider = "OpenMeteo";
  const writes: string[] = [];
  await page.route(base + "v1/config", (route) => route.fulfill({ json: config }));
  await page.route(base + "v1/config/prediction/*", (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fallback();
    const key = request.url().split("/").at(-1)!;
    const value = request.postDataJSON();
    writes.push(`${request.method()} ${key} ${request.postData()}`);
    if (value === 0 || (Array.isArray(value) && !value.length)) delete config.prediction[key];
    else config.prediction[key] = value;
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/weather");
  const providers = page.getByRole("group", { name: "Fallback providers" });
  const button = (name: string) => providers.getByRole("button", { name, exact: true });
  const age = page.getByLabel("Maximum forecast age (hours)", { exact: true });
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await expect(age).toHaveValue("0");
  await expect(age).toHaveAccessibleDescription(/Set 0 to disable reuse/);
  await expect(providers).toContainText(
    "OpenMeteo as the primary provider, then BrightSky and optionally ClearOutside",
  );
  await expect(button("Add WeatherImport")).toHaveCount(0);
  await expect(button("Add OpenMeteo")).toHaveCount(0);
  await button("Add ClearOutside").press("Enter");
  await expect(button("Add ClearOutside")).toHaveCount(0);
  await button("Add BrightSky").click();
  await expect(button("Move ClearOutside up")).toBeDisabled();
  await expect(button("Move BrightSky down")).toBeDisabled();
  await button("Move BrightSky up").click();
  await expect(providers.getByRole("listitem")).toHaveText([
    /1\.\s*BrightSky/,
    /2\.\s*ClearOutside/,
  ]);
  await age.fill("");
  await age.press("Tab");
  await expect(apply).toBeDisabled();
  await age.fill("24");
  await age.press("Tab");
  await apply.click();
  await expect(apply).toHaveCount(0);
  await expect(age).toHaveValue("24");
  await page.setViewportSize({ width: 320, height: 760 });
  await fits(page);
  await button("Move BrightSky down").click();
  await expect(providers.getByRole("listitem").first()).toContainText("ClearOutside");
  await button("Remove ClearOutside").click();
  await button("Remove BrightSky").click();
  await age.fill("0");
  await age.press("Tab");
  await apply.click();
  await expect(apply).toHaveCount(0);
  await expect(age).toHaveValue("0");
  await expect(providers).toContainText("No fallback providers selected.");
  expect(writes).toEqual([
    'PUT weather_fallback_providers ["BrightSky","ClearOutside"]',
    "PUT weather_max_age_hours 24",
    "PUT weather_fallback_providers []",
    "PUT weather_max_age_hours 0",
  ]);
  await page.getByRole("button", { name: "Switch to German" }).click();
  await expect(page.getByRole("button", { name: "BrightSky hinzufügen" })).toBeVisible();
  await fits(page);
  app.check();
});

test("settings choices support keyboard selection and clearing in both modes", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/weather");
  const provider = page.getByRole("combobox", { name: "Provider" });
  await provider.press("Enter");
  await page.keyboard.press("End");
  await page.keyboard.press("Enter");
  await expect(provider).toContainText("OpenMeteo");
  await provider.press("Enter");
  await expect(page.getByRole("option", { selected: true }).locator("svg")).toBeVisible();
  await page.keyboard.press("Home");
  await page.keyboard.press("Enter");
  await expect(provider).toContainText("Not set");

  await page.goto(base + "#/settings/adapters");
  await provider.press("Enter");
  const options = page.getByRole("option");
  await expect(options).toHaveCount(2);
  const checked = page.getByRole("option", { selected: true }).locator("svg");
  for (const count of [2, 0]) {
    await page.keyboard.press("Home");
    await page.keyboard.press("Enter");
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await expect(checked).toHaveCount(count);
  }
  await page.keyboard.press("Escape");
  await expect(provider).toContainText("None");
  app.check();
});

test("disabled and import-only weather keep their primary selection when staging fallbacks", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/weather");
  const primary = page.getByRole("combobox", { name: "Provider" });
  const inactive = page.getByText(/Wattwerk skips fallbacks and forecast reuse/);
  await expect(inactive).toBeVisible();
  await page.getByRole("button", { name: "Add BrightSky" }).click();
  await expect(primary).toContainText("Not set");
  await primary.click();
  await page.getByRole("option", { name: "WeatherImport" }).click();
  await expect(inactive).toBeVisible();
  await page.getByRole("button", { name: "Add OpenMeteo" }).click();
  await expect(primary).toContainText("WeatherImport");
  await primary.click();
  await page.getByRole("option", { name: "BrightSky" }).click();
  await expect(inactive).toHaveCount(0);
  await expect(page.getByText("Already selected as primary")).toBeVisible();
  await expect(page.getByRole("button", { name: "Add BrightSky" })).toHaveCount(0);
  app.check();
});

for (const outcome of ["completed", "failed", "unknown", "reload"] as const) {
  test(`a lost planning response is tracked without another POST (${outcome})`, async ({
    page,
  }) => {
    await page.clock.install();
    const app = await ingress(page);
    let id = "";
    let resolved = false;
    const initial = outcome === "reload" ? "queued" : "running";
    app.state.run = async (route) => {
      id = route.request().headers()["idempotency-key"] ?? "";
      await route.abort("connectionreset");
    };
    await page.route("**/v1/operations/*", async (route) => {
      expect(route.request().url()).toBe(base + "v1/operations/" + id);
      if (resolved && outcome === "unknown") return route.fulfill({ status: 404 });
      await route.fulfill({
        json: {
          id,
          operation: "fastapi_energy_management_run_post",
          state: resolved ? (outcome === "failed" ? "failed" : "completed") : initial,
          accepted_at: "2026-09-16T08:20:30Z",
          finished_at: resolved ? "2026-09-16T08:20:34Z" : null,
        },
      });
    });
    await page.goto(base);
    const open = page.getByRole("button", { name: "Plan now" });
    await open.click();
    const dialog = page.getByRole("dialog");
    const start = dialog.getByRole("button", { name: "Start planning" });
    const firstLookup = page.waitForResponse("**/v1/operations/*");
    await start.click();
    await firstLookup;
    expect(id).toMatch(/^[a-f0-9]{32}$/);
    await expect(dialog).toContainText(
      initial === "queued"
        ? "The request is queued."
        : "The server is still processing the request.",
    );
    await expect(start).toBeDisabled();
    await expect(dialog.getByRole("alert")).toHaveCount(0);
    if (outcome === "reload") {
      await page.reload();
      await expect(page.locator('[role="status"] code')).toHaveText(id);
      await open.click();
      await expect(start).toBeDisabled();
    }
    resolved = true;
    await page.clock.fastForward(5000);
    if (outcome === "unknown") {
      await expect(dialog).toContainText("Unconfirmed run");
      await expect(start).toBeDisabled();
      await dialog.getByRole("button", { name: "Close", exact: true }).click();
      await page.getByRole("button", { name: "I checked the result" }).click();
      await open.click();
      await expect(dialog).not.toContainText("Unconfirmed run");
    } else {
      await expect(dialog).toContainText(
        outcome === "failed" ? "The previous run failed." : "The previous request completed.",
      );
      await expect(page.locator('[role="status"] code')).toHaveCount(0);
    }
    await expect(start).toBeEnabled();
    expect(app.calls.filter((c) => c === "POST energy-management/run")).toHaveLength(1);
    app.check();
  });
}

test("Save retries only the refused coordinate before writing the file", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(answers.configConfigured.body);
  const writes: string[] = [];
  await page.route("**/v1/config/**", (route) => {
    const request = route.request();
    if (request.method() !== "PUT") return route.fallback();
    const path = request.url().split("/v1/config/")[1]!;
    writes.push(path);
    if (writes.length === 2)
      return route.fulfill(problem(422, "Invalid location", "Check this coordinate"));
    if (path.startsWith("general/")) config.general[path.slice(8)] = request.postDataJSON();
    if (request.postDataJSON() === 53.5) readable = false;
    if (request.postDataJSON() === 52.5) app.state.settings = { saved: false, pending: false };
    if ([52.5, 53.5].includes(request.postDataJSON()))
      return route.fulfill(problem(412, "Configuration changed meanwhile", "changed"));
    return route.fulfill({ json: config });
  });
  let readable = true;
  await page.route("**/v1/config", (route) =>
    readable ? route.fulfill({ json: config }) : route.fulfill(problem(503, "Busy", "Busy")),
  );
  await page.goto(base + "#/settings/location");
  const latitude = page.getByLabel(/Latitude \(°\)/);
  const longitude = page.getByLabel(/Longitude \(°\)/);
  await latitude.fill("51.5");
  await longitude.fill("7.5");
  await longitude.press("Tab");
  const save = page.getByRole("button", { name: "Apply and save", exact: true });
  await save.click();
  await expect(page.getByText(/Check this coordinate/).first()).toBeVisible();
  expect(writes).toEqual(["general/latitude", "general/longitude"]);
  await expect(latitude).toHaveValue("51.5");
  await expect(longitude).toHaveValue("7.5");
  await longitude.fill("7.6");
  await longitude.press("Tab");
  await save.click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  expect(writes).toEqual(["general/latitude", "general/longitude", "general/longitude", "file"]);
  expect(config.general.longitude).toBe(7.6);
  // The browser repeated a write that had taken effect. Nobody knows what happened in between,
  // so the page shows the settings before it writes the file.
  await latitude.fill("52.5");
  await latitude.press("Tab");
  await save.click();
  await expect(page.getByText(/^Wattwerk did not confirm every change/)).toBeVisible();
  expect(writes.slice(4)).toEqual(["general/latitude"]);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect.poll(() => writes.slice(4)).toEqual(["general/latitude", "file"]);
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  // Without the settings read again nobody knows what the repeated write left behind.
  app.state.settings = null;
  await latitude.fill("53.5");
  await latitude.press("Tab");
  await save.click();
  await expect(page.getByText(/could not be read again/)).toBeVisible();
  await expect(page.getByText("Saved", { exact: true })).toHaveCount(0);
  await expect(latitude).toBeDisabled();
  readable = true;
  await page.locator(".content").getByRole("button", { name: "Try again" }).click();
  await expect(latitude).toBeEnabled();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  expect(writes.slice(6)).toEqual(["general/latitude"]);
  // What this page saved last does not count after a change of another client.
  await latitude.fill("54.5");
  await latitude.press("Tab");
  await save.click();
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  config.general.latitude = 49;
  await page.getByRole("link", { name: /^Save & backups/ }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
  await expect(page.getByText("Saved", { exact: true })).toHaveCount(0);
  app.check();
});

test("numeric export preserves zero and negative readings across UTC pages", async ({ page }) => {
  const app = await ingress(page);
  const starts: string[] = [];
  await page.route("**/v1/measurement/series?*", (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (params.get("key") !== "test_meter") return route.fallback();
    expect(params.get("processing")).toBe("raw");
    const start = params.get("start_datetime")!;
    starts.push(start);
    return route.fulfill({ json: { data: { [start]: starts.length === 1 ? 0 : -2 } } });
  });
  await page.goto(base + "#/system");
  await page.getByText("Transfer numeric readings").click();
  const panel = page.locator("details").filter({ hasText: "Transfer numeric readings" });
  await panel.getByLabel("Column key").fill("test_meter");
  await panel.getByLabel("Start").fill("2026-10-25T00:00:00+02:00");
  await panel.getByLabel("End (excluded)").fill("2026-10-26T00:00:00+01:00");
  const downloaded = page.waitForEvent("download");
  await panel.getByText("Export JSON").click();
  const file = await downloaded;
  expect(file.suggestedFilename()).toBe("test_meter.json");
  const instants = ["2026-10-24T22:00:00.000Z", "2026-10-25T22:00:00.000Z"];
  expect(starts).toEqual(instants);
  expect(JSON.parse(await readFile(await file.path(), "utf8"))).toEqual([
    [instants[0], 0],
    [instants[1], -2],
  ]);
  await expect(panel.getByRole("status")).toContainText("Exported values · 2");
  app.check();
});

test("a changed key invalidates the preview and an uncertain import stops later pages", async ({
  page,
}) => {
  const app = await ingress(page);
  const writes: unknown[] = [];
  await page.route("**/v1/measurement/dataframe", (route) => {
    writes.push(route.request().postDataJSON().data);
    return writes.length === 2 ? route.abort("connectionfailed") : route.fulfill({ json: {} });
  });
  await page.goto(base + "#/system");
  await page.getByText("Transfer numeric readings").click();
  const panel = page.locator("details").filter({ hasText: "Transfer numeric readings" });
  const column = panel.getByLabel("Column key");
  const preview = (rows: unknown[]) =>
    panel.getByLabel("Check JSON file").setInputFiles({
      name: "meters.json",
      mimeType: "application/json",
      buffer: Buffer.from(JSON.stringify(rows)),
    });
  const confirm = panel.getByRole("button", { name: "Import pages (3)" });
  const rows = [1, 2, 3].map((day) => ["2026-09-0" + day + "T00:00:00Z", day]);
  await column.fill("bad key");
  await preview(rows);
  await expect(panel.getByRole("status")).toContainText("Key must");
  await column.fill("load0_emr");
  await preview([...rows, rows[2]]);
  await expect(panel.getByRole("status")).toContainText("Row 4");
  await preview(rows);
  await expect(confirm).toBeVisible();
  await column.fill("load1_emr");
  await expect(confirm).toHaveCount(0);
  expect(writes).toHaveLength(0);
  await preview(rows);
  await confirm.click();
  await expect(panel.getByRole("status")).toContainText("Confirmed pages · 1 / 3");
  await expect(panel.getByRole("status")).toContainText("Unsent pages 1");
  await expect(confirm).toHaveCount(0);
  expect(writes).toEqual([
    { "2026-09-01T00:00:00.000Z": { load1_emr: 1 } },
    { "2026-09-02T00:00:00.000Z": { load1_emr: 2 } },
  ]);
  app.check();
});

test("a confirmed forecast import writes to the selected provider and refreshes the dashboard", async ({
  page,
}) => {
  const app = await ingress(page);
  app.state.importProviders = ["PVForecastImport"];
  const writes: unknown[] = [];
  await page.route("**/v1/prediction/import/PVForecastImport", (route) => {
    writes.push(route.request().postDataJSON().data);
    return route.fulfill({ json: {} });
  });
  await page.goto(base + "#/system");
  await page.getByText("Transfer numeric readings").click();
  const panel = page.locator("details").filter({ hasText: "Transfer numeric readings" });
  await panel.getByRole("combobox", { name: "Destination" }).click();
  await page.getByRole("option", { name: "PVForecastImport" }).click();
  await panel.getByLabel("Column key").fill("pvforecast_ac_power");
  await panel.getByLabel("Check JSON file").setInputFiles({
    name: "pv.json",
    mimeType: "application/json",
    buffer: Buffer.from('[["2026-09-16T08:30:00+02:00",0]]'),
  });
  const button = panel.getByRole("button", { name: "Import pages (1)" });
  await expect(button).toBeVisible();
  expect(writes).toEqual([]);
  const refreshed = page.waitForResponse("**/v1/health");
  await button.click();
  await refreshed;
  await expect(panel.getByRole("status")).toContainText("Imported · 1 / 1");
  expect(writes).toEqual([{ "2026-09-16T06:30:00.000Z": { pvforecast_ac_power: 0 } }]);
  app.check();
});

test("the heat source rejects a reversed absence and reports an open end in home time", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.devices.heat_sources = {
    hp1: { device_id: "hp1", kind: "heat_pump", enabled: true, zone_ids: ["hall", "study"] },
  };
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  const reports: unknown[] = [];
  await page.route("**/v1/thermal/absences", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { absences: reports } });
    const report = { id: "away", ...route.request().postDataJSON() };
    reports.push(report);
    return route.fulfill({ json: report });
  });
  await page.goto(base + "#/devices/hp1");
  const panel = page.getByRole("region", { name: "Absences", exact: true });
  await expect(panel).toContainText("No absences reported");
  const submit = panel.getByRole("button", { name: "Report absence" });
  await panel.getByLabel("Away from").fill("2026-09-16T12:15");
  const end = panel.getByLabel("Back at");
  await end.fill("2026-09-16T11:00");
  await submit.click();
  await expect(panel).toContainText("Enter a start, and an end after it.");
  expect(reports).toEqual([]);
  await end.clear();
  const hall = panel.getByRole("checkbox", { name: "hall" });
  await expect(hall).toHaveAttribute("data-slot", "checkbox");
  await hall.press("Space");
  await panel.getByLabel("Note").fill("  Trip  ");
  await submit.click();
  await expect(panel.getByRole("listitem")).toContainText("Trip · hall");
  expect(reports).toEqual([
    { id: "away", start: "2026-09-16T10:15:00.000Z", end: null, zone_ids: ["hall"], label: "Trip" },
  ]);
  app.check();
});

test("provider failures explain the recovery action for each reason", async ({ page }) => {
  const app = await ingress(page);
  app.state.failures = ["connection", "http", "limit", "invalid", "other"];
  await page.goto(base + "#/system");
  for (const [reason, advice] of [
    ["connection", "Check the connection and retry."],
    ["http", "Check service availability and access."],
    ["limit", "Try a shorter range."],
    ["invalid", "Check values, units and coverage."],
    ["other", "Check provider settings and logs."],
  ])
    await expect(page.getByText(reason + " · " + advice, { exact: true })).toBeVisible();
  app.check();
});

test("invalid JSON alone survives a refresh and guards leaving until discarded", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/advanced?part=optimization");
  const input = page.locator('[id="field-optimization/penalties"] textarea');
  await page.setViewportSize({ width: 390, height: 830 });
  await expect(input).toHaveCSS("font-size", "16px");
  await page.setViewportSize({ width: 1240, height: 900 });
  const original = await input.inputValue();
  await input.fill("{");
  await input.press("Tab");
  await expect(page.getByRole("button", { name: "Apply", exact: true })).toBeDisabled();
  const refresh = page.waitForResponse("**/v1/config");
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await refresh;
  await page.getByRole("link", { name: "Forecast", exact: true }).click();
  await expect(page.getByText("Leave the settings?")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(input).toHaveValue("{");
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard" }).click();
  await expect(input).toHaveValue(original);
  await expect(page.locator(".bar-text")).toHaveCount(0);
  app.check();
});

test("invalid JSON blocks the selection but allows an unrelated wizard step and correction", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  const writes: string[] = [];
  await page.route("**/v1/config/**", (route) => {
    const req = route.request();
    if (req.method() !== "PUT") return route.fallback();
    writes.push(req.url().split("/v1/config/")[1]!);
    config.general.latitude = req.postDataJSON();
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/location");
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  await latitude.fill("51.5");
  await latitude.press("Tab");
  const url = base + "#/settings/advanced?part=optimization";
  await page.goto(url);
  const input = page.locator('[id="field-optimization/penalties"] textarea');
  const original = await input.inputValue();
  await input.fill("{");
  await input.press("Tab");
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await expect(apply).toBeDisabled();
  await expect(page.getByRole("button", { name: "Apply and save" })).toBeDisabled();
  expect(writes).toEqual([]);
  await page.goto(base + "#/settings/setup");
  await page.getByRole("button", { name: "Apply and continue" }).click();
  await expect.poll(() => writes).toEqual(["general/latitude"]);
  await page.goto(url);
  await expect(input).toHaveValue("{");
  await expect(page.locator("main").getByText("This is not valid JSON.")).toBeVisible();
  await input.fill(original);
  await input.press("Tab");
  await expect(apply).toHaveCount(0);
  await expect(page.locator("main").getByText("This is not valid JSON.")).toHaveCount(0);
  app.check();
});

for (const fresh of [false, true]) {
  test(
    fresh
      ? "charge suggestions expire while the dialog is open"
      : "stale charge readings leave the override blank",
    async ({ page }) => {
      const app = await ingress(page);
      const stamp = fresh ? "2026-09-16T08:19:30Z" : "2026-09-16T07:20:30Z";
      await page.route("**/v1/measurement/keys", (route) =>
        route.fulfill({ json: ["bat1-soc-factor"] }),
      );
      await page.route("**/v1/measurement/series?*", (route) =>
        route.fulfill({
          json: { tz: "UTC", dtype: "float64", data: { [stamp]: 0.83 } },
        }),
      );
      await page.goto(base);
      await page.getByRole("button", { name: "Plan now" }).click();
      const dialog = page.getByRole("dialog");
      await dialog.getByRole("switch").first().click();
      const field = dialog.locator('input[inputmode="decimal"]');
      await expect(field).toHaveValue(fresh ? "83" : "");
      if (fresh) await page.clock.setFixedTime(new Date("2026-09-16T08:25:00Z"));
      const start = dialog.getByRole("button", { name: "Start planning" });
      await start.click();
      await expect(dialog).toContainText(
        fresh ? "This reading has expired" : "Enter a value from 0 to 100.",
      );
      expect(app.calls).not.toContain("POST energy-management/run");
      await field.fill("0");
      const post = page.waitForRequest("**/v1/energy-management/run");
      await start.click();
      expect((await post).postDataJSON()).toEqual({ soc: { bat1: 0 } });
      app.check();
    },
  );
}

test("a planned charge alone cannot prefill a measured override", async ({ page }) => {
  const app = await ingress(page);
  await page.route("**/v1/measurement/keys", (route) => route.fulfill({ json: [] }));
  await page.goto(base);
  await page.getByRole("button", { name: "Plan now" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("switch").first().click();
  await expect(dialog.locator('input[inputmode="decimal"]')).toHaveValue("");
  app.check();
});

test("an open planning draft follows device additions and removals", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  const refresh = async () => {
    const preview = page.waitForResponse("**/v1/energy-management/workload");
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await preview;
  };
  await page.goto(base);
  await page.getByRole("button", { name: "Plan now" }).click();
  const dialog = page.getByRole("dialog");
  const battery = (id: string) => dialog.getByRole("switch", { name: "State of charge of " + id });
  await battery("bat1").click();
  const input = dialog.locator('input[inputmode="decimal"]');
  await input.fill("67");
  const batteries = config.devices.batteries;
  batteries.bat3 = {
    ...batteries.bat1,
    device_id: "bat3",
    measurement_key_soc_factor: "bat3-soc-factor",
  };
  await refresh();
  await expect(battery("bat3")).not.toBeChecked();
  await expect(input).toHaveValue("67");
  await battery("bat3").click();
  await input.last().fill("43");
  delete batteries.bat1;
  await refresh();
  await expect(battery("bat1")).toHaveCount(0);
  await expect(dialog.getByRole("alert")).toContainText("bat1");
  await expect(input).toHaveValue("43");
  const post = page.waitForRequest("**/v1/energy-management/run");
  await dialog.getByRole("button", { name: "Start planning" }).click();
  expect((await post).postDataJSON()).toEqual({ soc: { bat3: 43 } });
  app.check();
});

async function refreshSettings(page: import("@playwright/test").Page) {
  const response = page.waitForResponse("**/v1/config");
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await response;
}

test("a stored absence needs review when rooms disappear or home time changes", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  const hp = {
    device_id: "hp1",
    kind: "heat_pump",
    enabled: true,
    zone_ids: ["hall", "study", "kitchen"],
  };
  config.devices.heat_sources = { hp1: hp };
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  const reports: unknown[] = [];
  await page.route("**/v1/thermal/absences", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { absences: [] } });
    const body = route.request().postDataJSON();
    reports.push(body);
    return route.fulfill({ json: { id: "away", ...body } });
  });
  await page.goto(base + "#/devices/hp1");
  const panel = page.getByRole("region", { name: "Absences", exact: true });
  const submit = panel.getByRole("button", { name: "Report absence" });
  const zone = (name: string) => panel.getByRole("checkbox", { name });
  await zone("hall").press("Space");
  await zone("study").press("Space");
  await panel.getByLabel("Note").fill("Trip");
  hp.zone_ids.push("office");
  await refreshSettings(page);
  await expect(zone("office")).toBeVisible();
  await expect(zone("hall")).toBeChecked();
  await expect(zone("study")).toBeChecked();
  await expect(panel.getByLabel("Note")).toHaveValue("Trip");
  await expect(submit).toBeEnabled();
  hp.zone_ids = ["study", "kitchen"];
  await refreshSettings(page);
  await expect(zone("hall")).toHaveCount(0);
  await expect(submit).toBeDisabled();
  await expect(zone("study")).toBeChecked();
  await panel.getByRole("button", { name: "Keep selected zones" }).click();
  await expect(submit).toBeEnabled();
  hp.zone_ids = ["kitchen"];
  config.general.timezone = "UTC";
  await refreshSettings(page);
  await expect(zone("study")).toHaveCount(0);
  await expect(submit).toBeDisabled();
  await panel.getByRole("button", { name: "Use all zones" }).click();
  await expect(submit).toBeDisabled();
  await panel.locator("form").evaluate((form) => (form as HTMLFormElement).requestSubmit());
  await panel.getByRole("button", { name: "Use these times in UTC" }).click();
  await submit.click();
  await expect(panel).toContainText("Absence reported");
  expect(reports).toEqual([
    {
      start: "2026-09-16T10:20:00.000Z",
      end: "2026-09-16T18:20:00.000Z",
      zone_ids: [],
      label: "Trip",
    },
  ]);
  app.check();
});

test("manual readings survive unrelated refreshes but never follow a replacement key", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.goto(base + "#/devices/bat1");
  const panel = page.locator('[aria-labelledby="reading-title"]');
  const field = panel.locator('input[name="value"]');
  const time = panel.getByLabel("Measured at");
  const submit = panel.getByRole("button", { name: "Save reading" });
  await field.fill("67");
  await time.fill("2026-09-16T10:00");
  await refreshSettings(page);
  await expect(field).toHaveValue("67");
  await expect(time).toHaveValue("2026-09-16T10:00");
  config.devices.batteries.bat1.measurement_key_soc_factor = "another-battery-soc";
  await refreshSettings(page);
  await expect(panel.getByRole("combobox")).toContainText("another-battery-soc");
  await expect(field).toHaveValue("");
  await expect(panel.getByRole("alert")).toContainText("measurement");
  await submit.click();
  expect(app.calls.some((c) => c.startsWith("PUT measurement/value"))).toBe(false);
  await field.fill("41");
  config.general.timezone = "UTC";
  await refreshSettings(page);
  await expect(panel.getByRole("alert")).toContainText("time zone");
  await expect(field).toHaveValue("");
  await expect(time).toHaveValue("");
  await field.fill("43");
  await time.fill("2026-09-16T08:00");
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/v1/measurement/value?*", async (route) => {
    await delayed;
    await route.fallback();
  });
  const saving = page.waitForRequest("**/v1/measurement/value?*");
  await submit.click();
  await saving;
  try {
    await expect(panel.getByRole("combobox")).toBeDisabled();
    await expect(field).toBeDisabled();
    await expect(time).toBeDisabled();
  } finally {
    release();
  }
  await expect(panel).toContainText("Reading saved");
  await expect(field).toBeEnabled();
  const puts = app.calls.filter((c) => c.startsWith("PUT measurement/value"));
  expect(puts).toHaveLength(1);
  const query = new URLSearchParams(puts[0]!.split("?")[1]);
  expect(Object.fromEntries(query)).toMatchObject({
    key: "another-battery-soc",
    value: "0.43",
    datetime: "2026-09-16T08:00:00.000Z",
  });
  app.check();
});

test("late readings from the old key cannot replace the new latest value", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  const battery = config.devices.batteries.bat1;
  battery.measurement_key_soc_factor = "old-soc";
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/v1/measurement/series?*", async (route) => {
    const key = new URL(route.request().url()).searchParams.get("key");
    if (key !== "old-soc" && key !== "new-soc") return route.fallback();
    if (key === "old-soc") await delayed;
    await route.fulfill({
      json: {
        tz: "UTC",
        dtype: "float64",
        data: { "2026-09-16T08:00:00Z": key === "old-soc" ? 0.25 : 0.73 },
      },
    });
  });
  const first = page.waitForRequest("**/v1/measurement/series?*old-soc*");
  await page.goto(base + "#/devices/bat1");
  await first;
  battery.measurement_key_soc_factor = "new-soc";
  await refreshSettings(page);
  const latest = page.locator('[aria-labelledby="reading-title"] dl');
  await expect(latest).toContainText("73");
  const done = page.waitForResponse("**/v1/measurement/series?*old-soc*");
  release();
  await (await done).finished();
  await expect(latest).toContainText("73");
  app.check();
});

test("a pending battery removal survives refresh and a concurrent addition", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  const writes: string[][] = [];
  await page.route("**/v1/config/devices/batteries", (route) => {
    if (route.request().method() === "GET") return route.fallback();
    config.devices.batteries = route.request().postDataJSON();
    writes.push(Object.keys(config.devices.batteries));
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/devices");
  const remove = page.getByRole("button", { name: "Remove bat2" });
  await remove.click();
  const batteries = config.devices.batteries;
  batteries.bat3 = { ...batteries.bat1, device_id: "bat3" };
  await refreshSettings(page);
  await expect(page.getByRole("button", { name: "Remove bat3" })).toBeVisible();
  await expect(remove).toHaveCount(0);
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect(page.getByRole("button", { name: "Apply", exact: true })).toHaveCount(0);
  expect(writes).toEqual([["bat1", "bat3"]]);
  await refreshSettings(page);
  await expect(remove).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Apply", exact: true })).toHaveCount(0);
  app.check();
});

test("conflicting removals need a decision and discard restores the server entry", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.goto(base + "#/settings/devices");
  const remove = page.getByRole("button", { name: "Remove bat2" });
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await remove.click();
  config.devices.batteries.bat2.max_soc_percentage = 83;
  await refreshSettings(page);
  const keep = page.getByRole("button", { name: "Keep bat2" });
  await expect(keep).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCSS("color", "rgb(180, 35, 24)");
  await refreshSettings(page);
  await expect(apply).toBeDisabled();
  await keep.click();
  await expect(apply).toHaveCount(0);
  await remove.click();
  config.devices.batteries.bat2.max_soc_percentage = 85;
  await refreshSettings(page);
  await page.getByRole("button", { name: "Confirm removal of bat2" }).click();
  await expect(apply).toBeEnabled();
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard", exact: true }).click();
  await expect(remove).toBeVisible();
  // An edited value that changes on the server needs a decision as well.
  await page.goto(base + "#/settings/location");
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  const edit = async (value: string, meanwhile: number) => {
    await latitude.fill(value);
    await latitude.press("Tab");
    config.general.latitude = meanwhile;
  };
  await edit("51.5", 50);
  await refreshSettings(page);
  await expect(latitude).toHaveValue("51.5");
  await expect(apply).toBeDisabled();
  await expect(page.getByText(/^Latitude \(°\) changed on the server/)).toBeVisible();
  await page.getByRole("button", { name: "Use the new value" }).click();
  await expect(page.getByRole("heading", { name: "Home & location" })).toBeFocused();
  await expect(latitude).toHaveValue("50");
  await expect(apply).toHaveCount(0);
  // A change the page has not seen yet stops the write.
  await page.route("**/v1/config/general/latitude", (route) =>
    route.fulfill({ json: config.general.latitude }),
  );
  await edit("51.5", 49);
  await apply.click();
  await expect(page.getByText(/^Latitude \(°\) changed on the server/)).toBeVisible();
  await page.getByRole("button", { name: "Keep my change" }).click();
  await expect(latitude).toHaveValue("51.5");
  await expect(apply).toBeEnabled();
  // So does a server that cannot tell its value.
  const answer = { status: 503, json: { title: "Busy", status: 503 } as unknown };
  let puts = 0;
  await page.route("**/v1/config/general/latitude", (route) => {
    if (route.request().method() === "GET") return route.fulfill(answer);
    puts += 1;
    config.general.latitude = route.request().postDataJSON();
    app.state.settings = { saved: false, pending: false };
    return route.fulfill({ status: 502, json: { title: "Bad gateway", status: 502 } });
  });
  await apply.click();
  await expect(page.getByText(/could not check the current value/).first()).toBeVisible();
  await expect(latitude).toHaveValue("51.5");
  expect(puts).toBe(0);
  // A lost answer to a write that took effect leaves the file unsaved.
  Object.assign(answer, { status: 200, json: 49 });
  await apply.click();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  await expect(apply).toHaveCount(0);
  expect(puts).toBe(1);
  // A value that is no valid JSON yet needs the decision too.
  await page.goto(base + "#/settings/advanced?part=optimization");
  const penalties = page.locator('[id="field-optimization/penalties"] textarea');
  await penalties.fill("{");
  config.optimization.penalties = { ev_soc_miss: 25 };
  await refreshSettings(page);
  await expect(page.getByText(/^Penalties changed on the server/)).toBeVisible();
  await penalties.fill('{ "ev_soc_miss": 15 }');
  await penalties.press("Tab");
  await expect(apply).toBeDisabled();
  await page.getByRole("button", { name: "Use the new value" }).click();
  await expect(penalties).toHaveValue(/"ev_soc_miss": 25/);
  await expect(apply).toHaveCount(0);
  expect(app.calls.some((c) => c.startsWith("PUT config/"))).toBe(false);
  app.check();
});

test("nothing but the page itself moves while a refused write is checked", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  Object.assign(config.general, { config_save_mode: "MANUAL", latitude: 51.3 });
  const reads = gate();
  await page.route("**/v1/config", async (route) => {
    await reads.pass();
    return route.fulfill({ json: config });
  });
  await page.route("**/v1/config/**", (route) => {
    const { method, path } = {
      method: route.request().method(),
      path: route.request().url().split("/v1/config/")[1],
    };
    if (method === "PUT") return route.fulfill({ json: config });
    return path === "general/latitude"
      ? route.fulfill({ json: config.general.latitude })
      : route.fallback();
  });
  await page.goto(base + "#/settings/setup");
  await page
    .locator(".steps")
    .getByRole("button", { name: /Location/ })
    .click();
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  await latitude.fill("51.5");
  await latitude.press("Tab");
  config.general.latitude = 48;
  reads.close();
  await page.getByRole("button", { name: "Apply and save", exact: true }).click();
  await expect.poll(() => reads.waiting()).toBeGreaterThan(0);
  const discard = page.getByRole("button", { name: "Discard", exact: true });
  const step = page.locator(".steps").getByRole("button", { name: /Solar/ });
  for (const control of [discard, step, latitude]) await expect(control).toBeDisabled();
  reads.open();
  await expect(page.getByText(/^Latitude \(°\) changed on the server/)).toBeVisible();
  await expect(latitude).toHaveValue("51.5");
  await discard.click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard", exact: true }).click();
  await expect(latitude).toHaveValue("48");
  await expect(step).toBeEnabled();
  expect(app.calls.some((call) => call.startsWith("PUT config/"))).toBe(false);
  app.check();
});

test("keeping a secret that somebody set meanwhile still asks when it changes again", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.load.vrm.token = null;
  let tag = '"none"';
  const written: unknown[] = [];
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/config/load/vrm/token", (route) => {
    if (route.request().method() === "GET")
      return route.fulfill({ json: config.load.vrm.token, headers: { etag: tag } });
    written.push(route.request().headers()["if-match"]);
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/advanced?part=load");
  const token = page.locator('[id="field-load/vrm/token"] input');
  await token.fill("mine");
  await token.press("Tab");
  const rotate = (next: string) => {
    config.load.vrm.token = "***";
    tag = next;
  };
  rotate('"first"');
  await refreshSettings(page);
  const keep = page.getByRole("button", { name: "Keep my change" });
  // Without the read the write below goes through, which is what must not happen.
  const tagRead = () =>
    page.waitForResponse("**/v1/config/load/vrm/token", { timeout: 3000 }).catch(() => null);
  const read = tagRead();
  await keep.click();
  await read;
  rotate('"second"');
  const apply = page.getByRole("button", { name: "Apply", exact: true });
  await apply.click();
  await expect(keep).toBeVisible();
  expect(written).toEqual([]);
  const again = tagRead();
  await keep.click();
  await again;
  await apply.click();
  await expect.poll(() => written).toEqual(['"second"']);
  app.check();
});

test("the set-up keeps edits in view and tells a failed check from nothing missing", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  config.elecfee.provider = "ElecFeeFixed";
  config.prediction.hours = 12;
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/config/**", (route) => {
    const request = route.request();
    if (request.method() !== "PUT") return route.fallback();
    const [section, key] = request.url().split("/v1/config/")[1]!.split("/");
    if (key) config[section!][key] = request.postDataJSON();
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/setup");
  const steps = page.locator(".steps");
  await steps.getByRole("button", { name: /Prices/ }).click();
  // Clearing the fees keeps their field until the change is applied.
  const fees = page.locator('[id="field-elecfee/provider"]');
  await fees.getByRole("combobox").click();
  await page.getByRole("option", { name: "Not set" }).click();
  await expect(fees.getByRole("combobox")).toContainText("Not set");
  await page.getByRole("button", { name: "Apply and continue" }).click();
  await expect(steps.locator("[aria-current=step]")).toContainText("Planning");
  expect(config.elecfee.provider).toBeNull();
  // An older server does not check, so the page tells that the forecasts end too early.
  await expect(page.getByText(/^The forecasts cover 12 h, but the plan covers 24 h/)).toBeVisible();
  const checks = gate();
  await page.route("**/v1/config/readiness", async (route) => {
    await checks.pass();
    return route.fulfill(problem(503, "Busy", "Busy"));
  });
  const release = async () => {
    await expect.poll(() => checks.waiting()).toBeGreaterThan(0);
    const answered = page.waitForResponse("**/v1/config/readiness");
    checks.open();
    await answered;
  };
  checks.close();
  // An edit during the check after the save stays in view.
  const finish = page.getByRole("button", { name: "Apply and save all changes", exact: true });
  await finish.click();
  await expect.poll(() => checks.waiting()).toBeGreaterThan(0);
  const hours = page.locator('[id="field-prediction/hours"] input[type=text]');
  await hours.fill("20");
  await hours.press("Tab");
  await release();
  await expect(page.getByText("Wattwerk could not check what is still missing.")).toBeVisible();
  await expect(hours).toHaveValue("20");
  await expect(page.locator(".done")).toHaveCount(0);
  // Neither does the result cover an edit that was applied meanwhile, nor another step.
  const retry = page.locator(".wizard").getByRole("button", { name: "Try again" });
  checks.close();
  await finish.click();
  await expect.poll(() => checks.waiting()).toBeGreaterThan(0);
  await expect(hours).toBeEnabled();
  await hours.fill("22");
  await hours.press("Tab");
  await page.getByRole("button", { name: "Apply", exact: true }).click();
  await expect.poll(() => config.prediction.hours).toBe(22);
  await release();
  await expect(retry).toBeVisible();
  await expect(hours).toHaveValue("22");
  await expect(page.locator(".done")).toHaveCount(0);
  checks.close();
  await finish.click();
  await expect.poll(() => checks.waiting()).toBeGreaterThan(0);
  await steps.getByRole("button", { name: /Weather/ }).click();
  await release();
  await expect(retry).toBeVisible();
  await expect(steps.locator("[aria-current=step]")).toContainText("Weather");
  await expect(page.locator(".done")).toHaveCount(0);
  await steps.getByRole("button", { name: /Planning/ }).click();
  await page.unroute("**/v1/config/readiness");
  let status = 503;
  await page.route("**/v1/config/readiness", (route) =>
    status === 503
      ? route.fulfill(problem(503, "Busy", "Busy"))
      : route.fulfill({ body: golden("c/readiness").get("first start")!.body }),
  );
  await finish.click();
  const result = page.locator(".done");
  await expect(result).toContainText("could not check everything, but some settings");
  status = 200;
  await result.getByRole("button", { name: "Try again" }).click();
  await expect(result).not.toContainText("could not check");
  await steps.getByRole("button", { name: /Planning/ }).click();
  await expect(result).toHaveCount(0);
  await expect(hours).toHaveValue("22");
  app.check();
});

test("a set-up step writes only what it shows and names the other open edits", async ({ page }) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  const writes: string[] = [];
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/config/**", (route) => {
    const request = route.request();
    if (request.method() !== "PUT") return route.fallback();
    writes.push(request.url().split("/v1/config/")[1]!);
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/advanced?part=load");
  const token = page.locator('[id="field-load/vrm/token"] input');
  await token.fill("mine");
  await token.press("Tab");
  await page.goto(base + "#/settings/setup");
  const steps = page.locator(".steps");
  await steps.getByRole("button", { name: /Consumption/ }).click();
  await expect(page.locator(".wizard .setting").first()).toContainText("LoadImport");
  await expect(token).toHaveCount(0);
  const open = page.getByText("Not part of this step and not applied yet:");
  await expect(open).toBeVisible();
  await page.getByRole("button", { name: "Apply and continue" }).click();
  await expect(steps.locator("[aria-current=step]")).toContainText("Prices");
  expect(writes).toEqual([]);
  // An edit in a closed section opens it, and the page moves to the field.
  await page.goto(base + "#/settings/advanced?part=devices");
  const nested = "devices/batteries/bat1/profile_adjustment";
  const group = page
    .locator(`[id="field-devices/batteries/bat1"]`)
    .getByRole("button", { name: /^BatteryProfileAdjustment/ });
  await group.click();
  const field = page.locator(`[id="field-${nested}/nominal_capacity_wh"] input[type=text]`);
  await field.fill("9000");
  await field.press("Tab");
  await page.goto(base + "#/settings/setup");
  await steps.getByRole("button", { name: /Prices/ }).click();
  await open.getByRole("link", { name: /bat1/ }).click();
  await expect(field).toHaveValue("9000");
  await expect(field).toBeFocused();
  await expect(field).toBeInViewport();
  await page.goto(base + "#/settings/setup");
  // The edit is still there, one click away.
  await open.getByRole("link", { name: "Consumption forecast: Token" }).click();
  await expect(token).toHaveValue("mine");
  app.check();
});

test("wizard steps leave separate changes pending until an explicit save of all settings", async ({
  page,
}) => {
  const app = await ingress(page);
  const config = JSON.parse(recording("config"));
  Object.assign(config.pvforecast, {
    provider: "PVForecastAkkudoktor",
    planes: [{ peakpower: 5, surface_azimuth: 180, surface_tilt: 30 }],
  });
  await page.route("**/v1/config/readiness", (route) =>
    route.fulfill({ body: golden("c/readiness").get("first start")!.body }),
  );
  const home = golden("a/location_no_access").get("location")!;
  await page.route("**/v1/homeassistant/location", (route) =>
    route.fulfill({
      status: home.status,
      contentType: "application/problem+json",
      body: home.body,
    }),
  );
  const writes: string[] = [];
  await page.route("**/v1/config/**", (route) => {
    const req = route.request();
    if (req.method() !== "PUT") return route.fallback();
    const path = req.url().split("/v1/config/")[1]!;
    writes.push(path);
    if (path.startsWith("general/")) config.general[path.split("/")[1]!] = req.postDataJSON();
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/location");
  const interval = page.locator('[id="field-general/config_save_interval_sec"] input[type=text]');
  await interval.fill("900");
  await interval.press("Tab");
  const latitude = page.getByLabel("Latitude (°)", { exact: true });
  await latitude.fill("51.5");
  await latitude.press("Tab");
  await page.goto(base + "#/settings/setup");
  await expect(interval).toHaveCount(0);
  const fields = page.locator(".wizard div:has(> .setting)");
  await expect(fields.first()).toHaveCSS("row-gap", "18px");
  // The wizard says what the server still needs and fills in the coordinates of a place.
  await expect(page.getByText(/^The location is still the preset one \(52\.52, /)).toBeVisible();
  const places: string[] = [];
  await page.route("https://geocoding-api.open-meteo.com/**", (route) => {
    places.push(new URL(route.request().url()).searchParams.get("name")!);
    return route.fulfill({
      json: {
        results: [
          { name: "Musterstadt", country: "Germany", latitude: 51.25, longitude: 9.5 },
          { name: "Musterdorf", latitude: 50, longitude: 8 },
        ],
      },
    });
  });
  const finder = page.getByRole("region", { name: "Find your location" });
  const search = finder.getByRole("searchbox", { name: "Place or postal code" });
  await expect(search).toHaveAccessibleDescription(/sends this text to Open-Meteo/);
  await search.fill("Musterstadt");
  expect(places).toEqual([]);
  await search.press("Enter");
  await expect(finder.getByRole("status")).toHaveText("2 places found.");
  await finder.getByRole("button", { name: "Use Musterstadt, Germany" }).click();
  await expect(finder.getByRole("status")).toBeFocused();
  expect(places).toEqual(["Musterstadt"]);
  await expect(latitude).toHaveValue("51.25");
  const ask = finder.getByRole("button", { name: "Ask Home Assistant" });
  await ask.click();
  await expect(finder.getByRole("alert")).toContainText("no access to Home Assistant");
  await expect(ask).toBeFocused();
  const next = page.getByRole("button", { name: "Apply and continue" });
  await next.click();
  const step = page.locator(".steps [aria-current=step] button");
  await expect(step).toContainText("Solar");
  await expect(step).toHaveAttribute("type", "button");
  await expect(step).toHaveAttribute("data-slot", "button");
  const location = ["general/latitude", "general/longitude"];
  expect(writes).toEqual(location);
  const calculate = page.getByRole("button", { name: "Calculate from the modules" });
  await calculate.first().click();
  await page.getByLabel("Number of modules").fill("12");
  const watts = page.getByLabel("Power of one module (Wp)");
  await watts.fill("2001");
  await watts.press("Tab");
  await expect(watts).toHaveValue("2001");
  await expect(page.getByText("At most 2000.")).toBeVisible();
  await watts.fill("440.5");
  await watts.press("Tab");
  const usePower = page.getByRole("button", { name: "Use 5.286 kWp" });
  await expect(usePower).toBeEnabled();
  // The numbers belong to the surface they were entered for, which somebody else replaces.
  config.pvforecast.planes = [{ peakpower: 3, surface_azimuth: 90, surface_tilt: 15 }];
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await refreshSettings(page);
  await expect(page.getByLabel("Peak power (kWp)")).toHaveValue("3");
  await expect(usePower).toHaveCount(0);
  await calculate.first().click();
  await expect(watts).toHaveValue("");
  for (const name of ["Weather", "Consumption", "Prices", "Planning"]) {
    await next.click();
    await expect(page.locator(".steps [aria-current=step]")).toContainText(name);
  }
  expect(writes).toEqual(location);
  const open = page.locator(".wizard section:has(> h3)");
  await expect(open.getByRole("link", { name: "Connections" })).toHaveAttribute(
    "href",
    /#\/settings\/adapters$/,
  );
  await expect(open).toContainText("No source is known for charge levels.");
  // A failed check of what is missing is neither "nothing" nor the rules of an older server.
  await page.route("**/v1/config/readiness", (route) =>
    route.fulfill({ status: 503, json: { title: "Busy", status: 503 } }),
  );
  const finish = page.getByRole("button", { name: "Apply and save all changes", exact: true });
  // The set-up ends also if the file cannot keep a value, but it does not say "saved".
  app.state.unstorable = true;
  await finish.click();
  const done = page.locator(".done");
  await expect(done).toContainText("Set-up completed");
  await expect(done).not.toContainText(/saved/i);
  await expect(page.getByText(/cannot keep one of the values in effect/)).toBeVisible();
  const saved = [...location, "general/config_save_interval_sec", "file"];
  expect(writes).toEqual(saved);
  app.state.unstorable = false;
  await page.locator(".steps button").last().click();
  await expect(done).toHaveCount(0);
  await finish.click();
  await expect.poll(() => writes).toEqual([...saved, "file"]);
  await expect(done).toContainText("could not check whether settings");
  await expect(done).toContainText("Settings saved");
  // What another client changes later is not saved.
  app.state.settings = { saved: false, pending: false };
  await refreshSettings(page);
  await expect(done).toContainText("Set-up completed");
  await expect(done).not.toContainText("Settings saved");
  app.check();
});
