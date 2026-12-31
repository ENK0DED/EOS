import { readFile } from "node:fs/promises";
import { test, expect, type Page, type Route } from "@playwright/test";
import { base, fits, gate, ingress, newerServer, problem, recording, speak } from "./ingress";
import {
  chooseSource,
  enter,
  input,
  isSaved,
  keepSettings,
  notSaved,
  open,
  refreshSettings,
  removeEntry,
  row,
  saveButton,
  section,
  visit,
} from "./settings";
import { golden } from "../src/api/fixtures/golden";
import { answers } from "../src/api/fixtures/recorded.json";

test("the built app loads through HA ingress and shares a home-zone cursor with the schedule", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base);
  await expect(page.getByRole("heading", { name: "Home overview" })).toBeVisible();
  await expect(page.locator(".origin")).toContainText("10:15");
  await expect(page.locator(".plans")).toContainText("Dishwasher");
  await expect(page.locator(".totals")).toContainText("€");
  await expect(page.locator(".reading")).toHaveCount(5);
  await expect(page.locator(".main-nav a svg[aria-hidden=true]:not(:empty)")).toHaveCount(5);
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
  await expect(page.getByText(/^Forecasts are missing for .*solar/)).toBeVisible();
  const chart = page.locator('[data-slot="chart"]');
  await expect(chart).toHaveCSS("--color-solar", /\S/);
  await page.evaluate(() => scrollTo(0, 120));
  await page.getByText("Prices", { exact: true }).click();
  await expect(chart).toHaveCSS("--color-price", /\S/);
  expect(await page.evaluate(() => scrollY)).toBe(120);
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
  await expect(page.locator(".toast")).toHaveCount(0);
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
  await keepSettings(page, (config) => {
    config.eosdash.plan = { device_alias: { bat1: "Basement" } };
  });
  await page.goto(base + "#/devices/bat1");
  const detail = page.locator('[aria-labelledby="device-title"]');
  // A name of one's own does not say what the device is.
  await expect(detail.getByRole("paragraph").first()).toHaveText("Battery");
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
        providers: [{ id: "OpenMeteo", failure: "connection", updated_at: null }],
      },
    });
  });
  await page.goto(base);
  await expect(page.locator(".message[role=status]")).toContainText("Updating forecasts");
  await speak(page, "de");
  await expect(page.locator(".message[role=status]")).toContainText(
    "Prognosen werden aktualisiert",
  );
  // A failure of a source shows also while the list of the sources is not available.
  await page.route("**/v1/prediction/providers*", (route) => route.fulfill({ status: 503 }));
  await page.getByRole("link", { name: "Einstellungen", exact: true }).click();
  await page.getByRole("link", { name: "Server und Datenquellen" }).click();
  await expect(page.locator("main")).toContainText("Verbindung prüfen");
  await expect(page.locator("main")).not.toContainText("Inaktiv");
  app.check();
});

const workload = {
  control_slots: 96,
  tail_slots: 24,
  forecast_slots: 192,
  cycle_slots: 19200,
  warnings: [
    "Home appliances require 19200 cycle-slot combinations. Reduce num_cycles or shorten optimization.horizon_hours to speed up scheduling.",
  ],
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
  await expect(dialog.getByText(/19,200 combinations of runs and times/)).toBeVisible();
  // Layout widths ignore the opening animation.
  const [footer, content] = await dialog.evaluate((box) => [
    box.querySelector<HTMLElement>('[data-slot="dialog-footer"]')!.offsetWidth,
    box.clientWidth,
  ]);
  expect(footer).toBe(content);
  const override = dialog.getByRole("checkbox").first();
  await override.click();
  await expect(dialog.getByText("1 value for this run", { exact: true })).toBeVisible();
  await override.click();
  // The rest of the app stays usable while the server plans, and hears about the result.
  const hold = gate();
  hold.close();
  app.state.run = async (route) => {
    await hold.pass();
    return route.fulfill({ contentType: "application/json", body: answers.plan.body });
  };
  await dialog.getByRole("button", { name: "Start planning" }).click();
  await expect(dialog).toContainText("Planning…");
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Plan now" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog).toHaveCount(0);
  await page.getByRole("link", { name: "Devices", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Devices", exact: true })).toBeVisible();
  // Until the new values are there as well, the finished request must not open the old dialog again.
  const refresh = gate();
  refresh.close();
  await page.route(/\/v1\/config$/, async (route) => {
    await refresh.pass();
    return route.fallback();
  });
  const refreshing = page.waitForRequest(/\/v1\/config$/);
  hold.open();
  await refreshing;
  const again = page.getByRole("button", { name: "Plan now" });
  await expect(again).toHaveAttribute("aria-disabled", "true");
  await again.focus();
  await page.keyboard.press("Enter");
  await expect(dialog).toHaveCount(0);
  refresh.open();
  await expect(page.locator(".toast")).toHaveText("The plan is ready");
  await expect(again).not.toHaveAttribute("aria-disabled");
  expect(app.calls.filter((call) => call === "POST energy-management/run")).toHaveLength(1);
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
  await speak(page, "de");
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
  await expect(dialog.getByText("19.200", { exact: true })).toBeVisible();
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
  await page.setViewportSize({ width: 360, height: 640 });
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
  await expect(page.getByRole("dialog").getByText(/Missing or invalid PV/)).toBeInViewport();
  // Large text leaves room for the form, and the whole dialog scrolls to the buttons.
  await page.addStyleTag({ content: "html { font-size: 24px !important }" });
  const form = page.locator('[data-slot="dialog-body"]');
  expect(await form.evaluate((box) => box.clientHeight)).toBeGreaterThanOrEqual(200);
  await start.scrollIntoViewIfNeeded();
  await expect(start).toBeInViewport();
  // The dialog ends with its buttons and its padding of 24px.
  const below = await page.getByRole("dialog").evaluate((box) => {
    const footer = box.querySelector('[data-slot="dialog-footer"]')!;
    box.scrollTop = box.scrollHeight;
    return box.getBoundingClientRect().bottom - footer.getBoundingClientRect().bottom;
  });
  expect(Math.abs(below - 24)).toBeLessThanOrEqual(2);
  const report = new RegExp(`#/system\\?report=${failedRun}$`);
  await expect(
    page.getByRole("dialog").getByRole("link", { name: "Open the report" }),
  ).toHaveAttribute("href", report);
  expect(app.calls.filter((c) => c === "POST energy-management/run")).toHaveLength(1);
  // A long error stays on the page without covering it.
  app.state.run = async (route) =>
    route.fulfill(problem(422, "Refused", "A setting of the device is missing. ".repeat(45)));
  await start.click();
  await expect(page.getByRole("dialog").getByText(/of the device is missing/)).toBeVisible();
  await page.keyboard.press("Escape");
  const failure = page.getByRole("main").getByRole("alert");
  await expect(failure.getByRole("button", { name: "Close" })).toBeInViewport({ ratio: 1 });
  expect(await failure.evaluate((box) => box.clientHeight)).toBeLessThan(320);
  await page.getByRole("button", { name: "Plan now" }).click();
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
  await expect(page.locator("main").getByRole("alert")).toContainText("Server unavailable");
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
  const report = page.getByRole("dialog", { name: /^Report \(/ });
  await expect(report).toContainText('"error": "KeyError"');
  const file = page.waitForEvent("download");
  await report.getByRole("button", { name: "Download" }).click();
  expect((await file).suggestedFilename()).toBe(failedRun + ".json");
  await report.getByRole("button", { name: "Close", exact: true }).click();
  await expect(page.getByRole("button", { name: /^View the report of/ })).toHaveCount(3);
  await expect(page.getByText("plan 1 ready")).toBeVisible();
  await expect(page.getByText("Active storage")).toBeVisible();
  // Also a zero and what never happened are information.
  const fact = (name: string) => page.locator(".facts > div").filter({ hasText: name });
  await expect(fact("Pending writes").locator("dd")).toHaveText("0");
  await expect(fact("Last dispatch").locator("dd")).toHaveText("Not yet");
  await expect(page.getByRole("button", { name: /^Refresh .+\(solar\)$/ })).toBeEnabled();
  const before = app.calls.length;
  await page.getByRole("combobox", { name: "Level" }).click();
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
  await page.getByRole("button", { name: /^Refresh .+\(solar\)$/ }).click();
  await expect(page.getByText("Forecasts refreshed")).toBeVisible();
  const reads = () => app.calls.filter((call) => call === "GET admin/database/stats").length;
  const seen = reads();
  await page.route("**/v1/prediction/update/PVForecastImport*", (route) =>
    route.fulfill(problem(503, "Update failed", "One source did not answer")),
  );
  await page.getByRole("button", { name: /^Refresh .+\(solar\)$/ }).click();
  await expect(page.getByText("One source did not answer")).toBeVisible();
  await expect.poll(reads).toBeGreaterThan(seen);
  await expect(page.getByText("One source did not answer")).toBeVisible();
  await page.getByRole("button", { name: "Restart server" }).click();
  expect(app.calls).not.toContain("POST admin/server/restart");
  await page.getByRole("alertdialog").getByRole("button", { name: "Restart server" }).click();
  await expect(page.locator(".message[role=status]")).toContainText("Waiting for the server");
  expect(app.calls).toContain("POST admin/server/restart");
  const original = JSON.parse(answers.health.body);
  await page.route("**/v1/health", (route) =>
    route.fulfill({ json: { ...original, pid: original.pid + 1 } }),
  );
  await page.clock.fastForward(4000);
  await expect(page.locator(".toast")).toHaveText("The server is running again");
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
      await speak(page, "de");
      await page.getByRole("button", { name: "Dunkles Design" }).click();
      await page.reload();
      await expect(page.getByText("Dein Zuhause")).toBeVisible();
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

test("one save writes a single scalar and the file", async ({ page }) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page);
  await page.goto(base + "#/settings/location");
  await enter(await open(page, "general/latitude"), "51.5");
  await expect(page.locator(".settings [data-slot=badge][role=status]")).toHaveText(
    "1 change not saved",
  );
  expect(writes).toEqual([]);
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes).toEqual(["general/latitude 51.5", "file"]);
  // A page that loads later tells what the server knows about the file, and saves only that.
  app.state.settings = { saved: false, pending: false };
  await page.reload();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  config.general.config_save_mode = "MANUAL";
  await page.reload();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  // A server that does not tell leaves it open.
  app.state.settings = null;
  await page.reload();
  await expect(page.getByText("Not known whether saved")).toBeVisible();
  await expect(saveButton(page)).toHaveCount(0);
  app.state.settings = { saved: false, pending: false };
  await page.reload();
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes).toEqual(["general/latitude 51.5", "file", "file"]);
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
  await dialog.getByRole("checkbox").first().click();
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

test("choosing a provider keeps its hidden key, and a refused replacement is never shown", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page);
  await page.goto(base + "#/settings/consumption");
  await chooseSource(page, "load", "Victron VRM");
  const token = "load/vrm/token";
  const key = await open(page, token);
  await expect(key).toHaveValue("");
  await expect(key).toHaveAttribute("type", "password");
  const reveal = row(page, token).getByRole("button", { name: "Show value" });
  await reveal.click();
  await expect(key).toHaveAttribute("type", "text");
  await reveal.click();
  await expect(key).toHaveAttribute("type", "password");
  const save = saveButton(page);
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes).toEqual(['load/provider "LoadVrm"', "file"]);
  await key.fill("unit-test-value");
  // The server answers with the mask, never with the key.
  await page.route(`**/v1/config/${token}`, (route) => {
    if (route.request().method() === "GET") return route.fallback();
    writes.push(token + " " + route.request().postData());
    return route.fulfill({ json: config });
  });
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  await expect(key).toHaveValue("");
  expect(writes.slice(2)).toEqual([token + ' "unit-test-value"', "file"]);
  // A refused replacement stays in its field, and the answer that repeats it is not shown.
  let etag = '"1"';
  let refuse = true;
  const tags: (string | undefined)[] = [];
  await page.route(`**/v1/config/${token}`, (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fulfill({ json: "***", headers: { etag } });
    tags.push(request.headers()["if-match"]);
    if (!refuse) return route.fulfill({ json: config });
    const detail = "Not a token: " + request.postDataJSON();
    return route.fulfill(problem(422, "Refused", detail));
  });
  await key.fill("unit-test-other");
  await save.click();
  await expect(page.getByText(/refused the new value/).first()).toBeVisible();
  await expect(page.getByText(/unit-test-other/)).toHaveCount(0);
  await section(page, "Weather").click();
  await expect(row(page, token)).toHaveCount(0);
  await section(page, "Consumption").click();
  await expect(await open(page, token)).toHaveValue("unit-test-other");
  // The mask looks the same after somebody else replaced the secret: only its tag tells.
  etag = '"2"';
  refuse = false;
  await save.click();
  await expect(page.getByText(/changed on the server after you edited it/)).toBeVisible();
  await page.getByRole("button", { name: "Keep my change" }).click();
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  await expect(key).toHaveValue("");
  expect(tags).toEqual(['"1"', '"2"']);
  expect(writes.slice(4)).toEqual(["file"]);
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
  const unread = page.getByText(/couldn't be read again/);
  await expect(unread).toBeVisible();
  const save = saveButton(page);
  await expect(save).toBeDisabled();
  await expect(page.getByText("Not known whether saved").first()).toBeVisible();
  await expect(page.getByRole("button", { name: "Reset to file" })).toBeDisabled();
  await section(page, "Location").click();
  const latitude = await open(page, "general/latitude");
  await expect(latitude).toBeDisabled();
  // Leaving the page does not end the lock, and neither does another failed read.
  const menu = page.getByRole("navigation", { name: "Pages" });
  await page.getByRole("link", { name: "Server and data sources" }).click();
  await menu.getByRole("link", { name: "Settings" }).click();
  await open(page, "general/latitude");
  const retry = page.locator(".content").getByRole("button", { name: "Try again" });
  await retry.click();
  await expect(retry).toBeEnabled();
  await expect(save).toHaveCount(0);
  // The page also tries by itself.
  readable = true;
  await expect(latitude).toHaveValue("47.5");
  await expect(unread).toHaveCount(0);
  await expect(page.getByText(/isn't known whether all settings were replaced/)).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  expect(saves).toBe(0);
  await save.click();
  await expect(isSaved(page)).toBeVisible();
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
  await section(page, "Location").click();
  const latitude = await open(page, "general/latitude");
  const save = saveButton(page);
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
  await expect(page.getByText(/isn't known whether all settings were replaced/)).toBeVisible();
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
  const latitude = await open(page, "general/latitude");
  const longitude = await open(page, "general/longitude");
  return { app, config, change, between, answers, files, latitude, longitude };
}

test("a restore between two writes or before the save is not saved with them", async ({ page }) => {
  const { app, config, change, between, files, latitude, longitude } = await twoClients(page);
  const changed = page.getByText(/^The settings changed on the server meanwhile/);
  const save = saveButton(page);
  const interval = config.general.config_save_interval_sec;
  const restore = () => {
    // Nothing this page edits, and at the last moment only a secret, which no answer shows.
    config.general.config_save_interval_sec += 60;
    change(config.general.latitude, { saved: false, pending: false });
  };
  const rotate = () => change(config.general.latitude, { saved: false, pending: false });
  for (const [moment, other, left] of [
    ["check", restore, true],
    ["write", restore, false],
    ["write", rotate, false],
    ["file", rotate, false],
  ] as const) {
    const at = String(Number(config.general.latitude) + 1);
    await enter(latitude, at);
    await enter(longitude, at);
    between[moment] = () => {
      between[moment] = () => {};
      other();
    };
    await save.click();
    await expect(changed, moment).toBeVisible();
    await expect(page.getByText("In effect, not saved")).toHaveCount(left ? 0 : 1);
    expect(files).toEqual([]);
    // The edit that was not written stays open.
    await expect(longitude).toHaveValue(at);
    await expect(notSaved(page)).toHaveCount(left ? 1 : 0);
  }
  expect(config.general.config_save_interval_sec).toBe(interval + 120);
  // The other client has the value of the second write already, but another one for the first.
  await enter(latitude, "60");
  await enter(longitude, "61");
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
  await enter(latitude, "48");
  between.lost = true;
  await save.click();
  await expect(page.getByText(/^Wattwerk didn't confirm every change/)).toBeVisible();
  await expect(latitude).toHaveValue("48");
  between.lost = false;
  // A secret that was replaced since the page read the settings.
  await enter(latitude, "49");
  rotate();
  await save.click();
  await expect(changed).toBeVisible();
  expect(files).toEqual([]);
  // A computed value, e.g. after the first plan, is no change of the settings.
  config.optimization.keys = ["computed"];
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  await expect(changed).toHaveCount(0);
  expect(files).toEqual([49]);
  app.check();
});

test("a failed refresh no longer says that the settings are saved", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/location");
  await expect(isSaved(page)).toBeVisible();
  app.state.offline = true;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByText("Not known whether saved")).toBeVisible();
  await expect(page.getByText("Saved", { exact: true })).toHaveCount(0);
  app.state.offline = false;
  await refreshSettings(page);
  await expect(page.getByText("Saved", { exact: true })).toBeVisible();
  app.check();
});

test("a link opens the way to its setting on a page that is open already", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/planning");
  await expect(row(page, "ems/mode")).toBeVisible();
  // It lies in the fold with the expert settings, which is closed.
  const path = "prediction/historic_hours";
  await expect(row(page, path)).toHaveCount(0);
  await expect(await visit(page, path, "planning")).toBeFocused();
  // The way can be closed again, and the next link opens it again.
  await page.getByRole("button", { name: /^For experts/ }).click();
  await expect(row(page, path)).toHaveCount(0);
  await page.goto(base + "#/settings/planning");
  await expect(await visit(page, path, "planning")).toBeFocused();
  // A setting that moved to another page is found there, also inside a device.
  const capacity = "devices/batteries/bat1/profile_adjustment/nominal_capacity_wh";
  await expect(await visit(page, capacity, "devices")).toBeFocused();
  await expect(input(page, capacity)).toBeInViewport();
  await expect(page.getByRole("heading", { name: "Battery", exact: true })).toBeVisible();
  // A link into the list of all settings stays there.
  const token = "adapter/homeassistant/token";
  await page.goto(`${base}#/settings/advanced?part=adapter&path=${token}`);
  await expect(input(page, token)).toBeFocused();
  await expect(page.getByRole("heading", { name: "All settings", exact: true })).toBeVisible();
  app.check();
});

test("a change of another client during a write is shown and not saved with it", async ({
  page,
}) => {
  const { app, change, answers, files, latitude } = await twoClients(page);
  const changed = page.getByText(/^The settings changed on the server meanwhile/);
  const saveDuring = async (meanwhile: () => void) => {
    await enter(latitude, "51");
    answers.close();
    await saveButton(page).click();
    await expect.poll(() => answers.waiting()).toBe(1);
    meanwhile();
    answers.open();
  };
  // A restore that still waits in the server locks the page until it is done.
  await saveDuring(() => change(51, { saved: false, pending: true }));
  await expect(page.getByText(/^Wattwerk is still working on a change/)).toBeVisible();
  await expect(latitude).toBeDisabled();
  change(47, { saved: false, pending: false });
  await expect(latitude).toBeEnabled();
  await expect(latitude).toHaveValue("47");
  await expect(page.getByText(/^The settings were read again/)).toBeVisible();
  // A restore that is done by then is not saved unseen either.
  await saveDuring(() => change(48, { saved: false, pending: false }));
  await expect(latitude).toHaveValue("48");
  await expect(changed).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  // Nor does the late answer hide a reset to the file.
  await saveDuring(() => change(49, { saved: true, pending: false }));
  await expect(latitude).toHaveValue("49");
  await expect(changed).toBeVisible();
  await expect(isSaved(page)).toBeVisible();
  expect(files).toEqual([]);
  // The user has seen the settings of the other client now and decides.
  change(50, { saved: false, pending: false });
  await refreshSettings(page);
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  expect(files).toEqual([50]);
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
  await expect(page.getByText(/hasn't saved the changes automatically yet/)).toBeVisible();
  await expect(page.getByText("In effect, not saved")).toBeVisible();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText(/can't keep one of the values in effect/)).toBeVisible();
  await expect(page.getByText(/hasn't saved the changes automatically yet/)).toBeVisible();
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
  await keepSettings(page);
  let answer: ReturnType<typeof problem> | { status: number; body: string } = problem(
    409,
    "Refused",
    "No reset now",
  );
  await page.route("**/v1/config/reset", (route) => route.fulfill(answer));
  await page.goto(base + "#/settings/location");
  const latitude = await open(page, "general/latitude");
  const before = await latitude.inputValue();
  await enter(latitude, "51.5");
  const reset = async () => {
    await section(page, "Backups").click();
    await page.getByRole("button", { name: "Reset to file" }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Reset to file" }).click();
  };
  await reset();
  await expect(page.getByText("No reset now")).toBeVisible();
  await expect(notSaved(page)).toBeVisible();
  answer = { status: 502, body: "Bad gateway" };
  await reset();
  await expect(notSaved(page)).toHaveCount(0);
  await expect(isSaved(page).first()).toBeVisible();
  await expect(page.getByText(/isn't known whether all settings were replaced/)).toBeVisible();
  await section(page, "Location").click();
  await expect(await open(page, "general/latitude")).toHaveValue(before);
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
  await expect(page.getByRole("button", { name: /^Refresh .+\(solar\)$/ })).toBeEnabled();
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
  await expect(page.getByRole("button", { name: /^Refresh .+\(solar\)$/ })).toBeEnabled();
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
  await expect(page.getByRole("heading", { name: "Living" })).toBeVisible();
  await expect(page.getByText(/Now 21.0 °C/)).toBeVisible();
  await fits(page);
  await page.getByRole("button", { name: "Plan again with changes" }).click();
  const dialog = page.getByRole("dialog");
  for (const name of ["Plug-in time of Car 1", "Block of Heat pump 1", "Absence for this run"]) {
    await dialog.getByRole("checkbox", { name }).click();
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

test("MQTT gets everything, nothing or the chosen results", async ({ page }) => {
  const app = await ingress(page);
  const { config } = await keepSettings(page, (settings) => {
    settings.adapter.mqtt = { ...settings.adapter.mqtt, solution_keys: ["costs_amt"] };
  });
  const keys = "adapter/mqtt/solution_keys";
  await page.goto(`${base}#/settings/advanced?path=${keys}`);
  const results = row(page, keys);
  const save = async () => {
    await saveButton(page).click();
    await expect(isSaved(page)).toBeVisible();
    return config.adapter.mqtt.solution_keys;
  };
  await results.getByRole("option", { name: /^Costs/ }).click();
  await expect(results).toContainText("Nothing is sent for now.");
  expect(await save()).toEqual([]);
  await results
    .getByRole("option", { name: /Charge level/ })
    .first()
    .click();
  expect(await save()).toEqual([expect.stringMatching(/^[a-z0-9]+_soc_factor$/)]);
  await results.getByRole("radio", { name: /^Everything/ }).click();
  expect(await save()).toBeNull();
  app.check();
});

test("a price can be typed that is the one of another period for a moment", async ({ page }) => {
  const app = await ingress(page);
  const fixed = "elecprice/elecpricefixed/elecprice_marketprice_amt_kwh/windows";
  const { writes } = await keepSettings(page, (settings) => {
    settings.elecprice.provider = "ElecPriceFixed";
    settings.elecprice.elecpricefixed = {
      elecprice_marketprice_amt_kwh: {
        windows: [0, 1, 2, 3, 4].map((day) => ({
          start_time: "00:00",
          end_time: "00:00",
          day_of_week: day,
          value: 0.25,
        })),
      },
    };
  });
  await page.goto(`${base}#/settings/advanced?path=${fixed}`);
  const windows = row(page, fixed);
  await windows.getByRole("button", { name: "Add period" }).click();
  await windows.getByRole("button", { name: "Weekend" }).click();
  await windows.getByRole("checkbox", { name: "The whole day" }).click();
  const price = windows.getByRole("textbox", { name: /Price/ }).first();
  // Either separator starts the decimals.
  await price.pressSequentially("25,5");
  await expect(price).toHaveValue("25.5");
  await expect(price).toBeFocused();
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  const [, stored] = writes[0]!.split(fixed + " ");
  const values = JSON.parse(stored!).map((item: any) => [item.day_of_week, item.value]);
  expect(values.slice(-3)).toEqual([
    [4, 0.25],
    [5, 0.255],
    [6, 0.255],
  ]);
  app.check();
});

test("price defaults survive edits, explicit resets and omitted response keys", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config } = await keepSettings(page);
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
  const days = await visit(page, "prediction/price_lookback_days");
  const keep = row(page, "prediction/keep_price_history").getByRole("switch");
  const save = saveButton(page);
  await expect(page.getByRole("heading", { name: "Prices", exact: true })).toBeVisible();
  await expect(days).toHaveValue("35");
  await expect(keep).not.toBeChecked();
  await expect(keep).toHaveAccessibleName("Keep all prices forever");
  const help = page.getByRole("dialog");
  await page.getByRole("button", { name: "What does “Keep all prices forever” mean?" }).click();
  await expect(help).toContainText(/electricity prices and feed-in payments.*kept in a database/);
  await expect(help).toContainText("prediction/keep_price_history");
  await page.keyboard.press("Escape");
  await keep.press("Space");
  await keep.press("Space");
  await expect(save).toHaveCount(0);
  await enter(days, "");
  await expect(save).toBeDisabled();
  await enter(days, "90");
  await keep.press("Space");
  await save.click();
  await expect(save).toHaveCount(0);
  await expect(days).toHaveValue("90");
  await expect(keep).toBeChecked();
  await enter(days, "35");
  await keep.press("Space");
  await save.click();
  await expect(save).toHaveCount(0);
  await expect(days).toHaveValue("35");
  await expect(keep).not.toBeChecked();
  expect(writes).toEqual([
    "PUT price_lookback_days 90",
    "PUT keep_price_history true",
    "PUT price_lookback_days 35",
    "PUT keep_price_history false",
  ]);
  await speak(page, "de");
  await expect(keep).toHaveAccessibleName("Alle Preise dauerhaft aufheben");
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
    .locator(".message")
    .filter({ hasText: "No recent room temperature for the hall." });
  await expect(notice).toContainText("Heating not planned");
  await expect(notice).toContainText("Heat pump 1, hp2");
  await expect(
    page.locator(".message[data-tone=warning]").filter({ hasText: "Heat pump 1" }),
  ).toContainText([
    "Heating not planned",
    "No presence readings for heating",
    "Outdated presence readings for heating",
    "Too little presence history for heating",
    "Heat plan couldn't be computed",
  ]);
  await speak(page, "de");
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

test("the weather preset is only an edit until it is saved", async ({ page }) => {
  const app = await ingress(page);
  const { writes } = await keepSettings(
    page,
    ({ weather }) => (weather.provider = "WeatherImport"),
  );
  const provider = row(page, "weather/provider");
  const fallbacks = row(page, "prediction/weather_fallback_providers");
  await visit(page, "prediction/weather_fallback_providers");
  // Own data has no service that could fail, but the choice of the others stays possible.
  const inactive = page.getByText(/Wattwerk skips fallbacks and forecast reuse/);
  await expect(inactive).toBeVisible();
  await fallbacks.getByRole("button", { name: "Add Open-Meteo" }).click();
  await expect(provider).toContainText("Own data");
  const preset = page.getByRole("button", { name: "Use recommended settings" });
  await expect(preset).toHaveAccessibleDescription(
    /Open-Meteo.*Bright Sky.*Clear Outside.*3 hours/,
  );
  await preset.press("Enter");
  await expect(provider).toContainText("Open-Meteo");
  await expect(inactive).toHaveCount(0);
  await expect(fallbacks.getByRole("listitem")).toHaveText([
    /1\.\s*Bright Sky/,
    /2\.\s*Clear Outside/,
  ]);
  await expect(row(page, "prediction/weather_max_age_hours")).toContainText("3 hours");
  // The chosen service cannot stand in for itself.
  await chooseSource(page, "weather", "Bright Sky");
  await expect(page.getByText("Already selected as primary")).toBeVisible();
  await expect(fallbacks.getByRole("button", { name: "Add Bright Sky" })).toHaveCount(0);
  await chooseSource(page, "weather", "Open-Meteo");
  expect(writes).toEqual([]);
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes.toSorted()).toEqual([
    "file",
    'prediction/weather_fallback_providers ["BrightSky","ClearOutside"]',
    "prediction/weather_max_age_hours 3",
    'weather/provider "OpenMeteo"',
  ]);
  await page.setViewportSize({ width: 320, height: 760 });
  await speak(page, "de");
  await expect(page.getByRole("button", { name: "Empfehlung übernehmen" })).toBeVisible();
  await fits(page);
  app.check();
});

test("weather fallbacks keep their order and reset without changing the primary provider", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config } = await keepSettings(page, ({ weather }) => (weather.provider = "OpenMeteo"));
  const writes: string[] = [];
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
  await visit(page, "prediction/weather_fallback_providers");
  const providers = row(page, "prediction/weather_fallback_providers");
  const button = (name: string) => providers.getByRole("button", { name, exact: true });
  const age = await open(page, "prediction/weather_max_age_hours");
  const save = saveButton(page);
  await expect(age).toHaveValue("0");
  await expect(row(page, "prediction/weather_max_age_hours")).toContainText("0 turns it off");
  await expect(button("Add Own data")).toHaveCount(0);
  await expect(button("Add Open-Meteo")).toHaveCount(0);
  await button("Add Clear Outside").press("Enter");
  await expect(button("Add Clear Outside")).toHaveCount(0);
  await button("Add Bright Sky").click();
  await expect(button("Move Clear Outside up")).toBeDisabled();
  await expect(button("Move Bright Sky down")).toBeDisabled();
  await button("Move Bright Sky up").click();
  await expect(providers.getByRole("listitem")).toHaveText([
    /1\.\s*Bright Sky/,
    /2\.\s*Clear Outside/,
  ]);
  await enter(age, "");
  await expect(save).toBeDisabled();
  await enter(age, "20");
  await save.click();
  await expect(save).toHaveCount(0);
  await expect(age).toHaveValue("20");
  await page.setViewportSize({ width: 320, height: 760 });
  await fits(page);
  await button("Move Bright Sky down").click();
  await expect(providers.getByRole("listitem").first()).toContainText("Clear Outside");
  await button("Remove Clear Outside").click();
  await button("Remove Bright Sky").click();
  await enter(age, "0");
  await save.click();
  await expect(save).toHaveCount(0);
  await expect(age).toHaveValue("0");
  await expect(providers).toContainText("No fallback providers selected.");
  expect(writes).toEqual([
    'PUT weather_fallback_providers ["BrightSky","ClearOutside"]',
    "PUT weather_max_age_hours 20",
    "PUT weather_fallback_providers []",
    "PUT weather_max_age_hours 0",
  ]);
  await speak(page, "de");
  await expect(page.getByRole("button", { name: "Bright Sky hinzufügen" })).toBeVisible();
  await fits(page);
  app.check();
});

test("choices work with the keyboard: one of a few, several, and one of a long list", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/planning");
  await open(page, "ems/mode");
  const modes = row(page, "ems/mode").getByRole("radio");
  await expect(modes.nth(0)).toBeChecked();
  await modes.nth(0).focus();
  await page.keyboard.press("ArrowDown");
  await expect(modes.nth(1)).toBeChecked();
  await page.keyboard.press("ArrowUp");
  await expect(modes.nth(0)).toBeChecked();
  await expect(saveButton(page)).toHaveCount(0);

  const level = "logging/console_level";
  const search = await visit(page, level);
  await search.fill("deb");
  await expect(page.getByRole("option")).toHaveCount(1);
  await search.press("ArrowDown");
  await search.press("Enter");
  await expect(notSaved(page)).toBeVisible();
  await search.press("ArrowDown");
  await expect(page.getByRole("option", { selected: true }).locator("svg")).toBeVisible();
  await search.fill("not set");
  await search.press("ArrowDown");
  await search.press("Enter");
  await expect(search).toHaveValue("Not set");
  await expect(saveButton(page)).toHaveCount(0);

  await section(page, "Connections").click();
  const systems = row(page, "adapter/provider").getByRole("checkbox");
  for (const on of [true, false]) {
    for (const system of [systems.first(), systems.last()]) {
      await system.press("Space");
      await expect(system).toBeChecked({ checked: on });
    }
  }
  await expect(saveButton(page)).toHaveCount(0);

  // What a list shows follows the language.
  await section(page, "All settings").click();
  await expect(page.getByRole("combobox").first()).toHaveText("All topics");
  await speak(page, "de");
  await expect(page.getByRole("combobox").first()).toHaveText("Alle Themen");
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
    if (request.postDataJSON() === 7.5)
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
  const latitude = await open(page, "general/latitude");
  const longitude = await open(page, "general/longitude");
  await enter(latitude, "51.5");
  await enter(longitude, "7.5");
  const save = saveButton(page);
  await save.click();
  await expect(page.getByText(/Check this coordinate/).first()).toBeVisible();
  // Once more after the other one, because the server checks all settings together.
  const refused = ["general/latitude", "general/longitude", "general/longitude"];
  expect(writes).toEqual(refused);
  await expect(latitude).toHaveValue("51.5");
  await expect(longitude).toHaveValue("7.5");
  await enter(longitude, "7.6");
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes.splice(0, 3)).toEqual(refused);
  expect(writes).toEqual(["general/longitude", "file"]);
  writes.unshift("general/latitude", "general/longitude");
  expect(config.general.longitude).toBe(7.6);
  // The browser repeated a write that had taken effect. Nobody knows what happened in between,
  // so the page shows the settings before it writes the file.
  await enter(latitude, "52.5");
  await save.click();
  await expect(page.getByText(/^Wattwerk didn't confirm every change/)).toBeVisible();
  expect(writes.slice(4)).toEqual(["general/latitude"]);
  await save.click();
  await expect.poll(() => writes.slice(4)).toEqual(["general/latitude", "file"]);
  await expect(isSaved(page)).toBeVisible();
  // Without the settings read again nobody knows what the repeated write left behind.
  app.state.settings = null;
  await enter(latitude, "53.5");
  await save.click();
  await expect(page.getByText(/couldn't be read again/)).toBeVisible();
  await expect(isSaved(page)).toHaveCount(0);
  await expect(latitude).toBeDisabled();
  readable = true;
  await page.locator(".content").getByRole("button", { name: "Try again" }).click();
  await expect(latitude).toBeEnabled();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  expect(writes.slice(6)).toEqual(["general/latitude"]);
  // What this page saved last does not count after a change of another client.
  await enter(latitude, "54.5");
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  config.general.latitude = 49;
  await section(page, "Backups").click();
  await expect(save).toHaveCount(0);
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(save).toBeVisible();
  config.general.latitude = 48;
  await save.click();
  await expect(page.getByText(/^The settings changed on the server meanwhile/)).toBeVisible();
  await expect(isSaved(page)).toHaveCount(0);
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
  await panel.getByLabel("Start").fill("2026-10-25T00:00");
  await panel.getByLabel("End (excluded)").fill("2026-10-26T00:00");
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
  await expect(panel.getByRole("status")).toContainText("Exported values: 2");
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
  await expect(panel.getByRole("status")).toContainText("Confirmed pages: 1 / 3");
  await expect(panel.getByRole("status")).toContainText("Unsent pages: 1");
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
  await page.getByRole("option", { name: "No solar panels or own data" }).click();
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
  await expect(panel.getByRole("status")).toContainText("Imported: 1 / 1");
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
  await expect(panel.getByRole("listitem")).toContainText("HallTrip");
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
    ["invalid", "Check values, units, and coverage."],
    ["other", "Check provider settings and logs."],
  ])
    await expect(page.getByText(advice + " " + reason, { exact: true })).toBeVisible();
  app.check();
});

test("fields have at least 16 px on phones, so that iOS does not zoom in", async ({ page }) => {
  const app = await ingress(page);
  await page.setViewportSize({ width: 390, height: 830 });
  await expect(await visit(page, "general/latitude")).toHaveCSS("font-size", "16px");
  await expect(await visit(page, "elecprice/elecpriceimport/import_json")).toHaveCSS(
    "font-size",
    "16px",
  );
  app.check();
});

test.describe("with fingers, in German", () => {
  test.use({ hasTouch: true, locale: "de-DE" });
  test("neighbours stay apart and the header fits beside unsaved settings", async ({ page }) => {
    const app = await ingress(page);
    app.state.settings = { saved: false, pending: false };
    await page.setViewportSize({ width: 1101, height: 820 });
    await page.goto(base + "#/settings/location");
    await expect(page.locator(".main-nav .unsaved")).toBeVisible();
    const ends = await page
      .locator("header button")
      .evaluateAll((all) => all.map((button) => button.getBoundingClientRect().right));
    expect(Math.max(...ends)).toBeLessThanOrEqual(1101);
    await page.setViewportSize({ width: 375, height: 812 });
    await page.goto(base + "#/devices/bat1");
    // The five pages stay at the lower edge, with the dot for unsaved settings.
    const bar = page.getByRole("navigation", { name: "Seiten" });
    await page.mouse.wheel(0, 600);
    const place = (await bar.boundingBox())!;
    expect(place.y + place.height).toBeCloseTo(812, 0);
    for (const entry of await bar.getByRole("link").all())
      expect((await entry.boundingBox())!.height).toBeGreaterThanOrEqual(44);
    await expect(bar.locator(".unsaved")).toBeVisible();
    // Large text of the browser gets another row where it needs one.
    await page.addStyleTag({ content: "html { font-size: 24px !important }" });
    for (const width of [600, 840, 375]) {
      await page.setViewportSize({ width, height: 812 });
      await fits(page);
    }
    await expect(page.locator(".field-link").first()).toBeVisible();
    const links = await page.locator(".field-link").evaluateAll((all) =>
      all.map((link) => {
        const { top, bottom } = link.getBoundingClientRect();
        return { top, bottom };
      }),
    );
    for (const [index, { top }] of links.slice(1).entries())
      expect(top).toBeGreaterThanOrEqual(links[index]!.bottom);
    app.check();
  });
});

test("a refresh in another order keeps the open device and its entry", async ({ page }) => {
  const app = await ingress(page);
  const { config } = await keepSettings(page, () => undefined);
  await page.setViewportSize({ width: 1240, height: 900 });
  await page.goto(base + "#/devices");
  await page.locator('input[name="value"]').fill("67");
  config.devices.batteries = Object.fromEntries(Object.entries(config.devices.batteries).reverse());
  await refreshSettings(page);
  await expect(page.locator(".list a").first()).toHaveAttribute("href", /bat2$/);
  await expect(page.locator('input[name="value"]')).toHaveValue("67");
  app.check();
});

test("a table shows a computed value shortened and saves what was typed", async ({ page }) => {
  const app = await ingress(page);
  const curve = "devices/inverters/inv1/profile_adjustment/dc_to_ac_efficiency_curve";
  const { writes } = await keepSettings(page, ({ devices }) => {
    devices.inverters.inv1.profile_adjustment = {
      ...devices.inverters.inv1.profile_adjustment,
      dc_to_ac_efficiency_curve: [
        [0.1, 0.9212345],
        [1, 0.95],
      ],
    };
  });
  await page.goto(base);
  await visit(page, curve, "inverter");
  const fields = row(page, curve).locator('[data-slot="number-input-control"]');
  await expect(fields.nth(1)).toHaveValue("92.123");
  await fields.nth(3).fill("95.1234");
  await fields.nth(3).press("Backspace");
  await fields.nth(3).press("Tab");
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes[0]).toBe(curve + " [[0.1,0.9212345],[1,0.95123]]");
  app.check();
});

test("the number of panels gives the power of a roof side until somebody replaces the roof", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page, ({ pvforecast }) =>
    Object.assign(pvforecast, {
      provider: "PVForecastAkkudoktor",
      planes: [{ peakpower: 5, surface_azimuth: 180, surface_tilt: 30 }],
    }),
  );
  await page.goto(base + "#/settings/solar");
  const roof = row(page, "pvforecast/planes");
  await roof.getByRole("button", { name: "Edit Roof side facing south" }).click();
  await roof.getByRole("radio", { name: "Number of panels" }).click();
  // The fields fit a phone.
  await page.setViewportSize({ width: 360, height: 800 });
  await fits(page);
  await page.setViewportSize({ width: 1240, height: 900 });
  await enter(roof.getByLabel("How many panels?"), "12");
  const watts = roof.getByLabel(/^Power of one panel/);
  // The label lies in the field.
  const inField = await roof
    .locator("label", { hasText: "Power of one panel" })
    .evaluate((label) => {
      const field = label.parentElement!.querySelector(".control")!.getBoundingClientRect();
      const { top, bottom } = label.getBoundingClientRect();
      return top >= field.top && bottom <= field.bottom;
    });
  expect(inField).toBe(true);
  await enter(watts, "2001");
  await expect(watts).toHaveValue("2001");
  await expect(roof.getByText("At most 2000.")).toBeVisible();
  await expect(saveButton(page)).toHaveCount(0);
  await enter(watts, "440.5");
  await expect(roof).toContainText("Together 5.286 kW");
  await expect(notSaved(page)).toBeVisible();
  config.pvforecast.planes = [{ peakpower: 3, surface_azimuth: 90, surface_tilt: 15 }];
  await refreshSettings(page);
  await expect(saveButton(page)).toBeDisabled();
  await page.getByRole("button", { name: "Use the new value" }).click();
  await expect(roof).toContainText("facing east");
  await expect(roof).toContainText("Together 3 kW");
  await expect(saveButton(page)).toHaveCount(0);
  expect(writes).toEqual([]);
  app.check();
  // The numbers belong to the side they were entered for.
  await expect(watts).toHaveValue("");
});

test("an invalid value blocks the save, survives a refresh and guards leaving until discarded", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/location");
  await enter(await open(page, "general/latitude"), "51.5");
  const path = "optimization/search/time_budget_seconds";
  const field = await visit(page, path);
  const original = await field.inputValue();
  await enter(field, "0");
  const save = saveButton(page);
  const invalid = row(page, path).getByText("More than 0 seconds.");
  await expect(page.locator(".bar-text")).toHaveText(/doesn't fit\. \S/);
  await expect(notSaved(page, 2)).toBeVisible();
  await expect(save).toBeDisabled();
  await refreshSettings(page);
  // It stays on the way through other pages, and so does the way out of the settings closed.
  await section(page, "Set-up").click();
  await expect(save).toBeDisabled();
  await page.getByRole("link", { name: "Forecast", exact: true }).click();
  await expect(page.getByText("Leave the settings?")).toBeVisible();
  await page.keyboard.press("Escape");
  await visit(page, path);
  await expect(field).toHaveValue("0");
  await expect(invalid).toBeVisible();
  // A correction leaves only the other edit.
  await enter(field, original);
  await expect(invalid).toHaveCount(0);
  await expect(notSaved(page)).toBeVisible();
  await expect(save).toBeEnabled();
  await enter(field, "0");
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard" }).click();
  await expect(field).toHaveValue(original);
  await expect(page.locator(".bar-text")).toHaveCount(0);
  expect(app.calls.some((call) => call.startsWith("PUT config/"))).toBe(false);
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
      await dialog.getByRole("checkbox").first().click();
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
  await dialog.getByRole("checkbox").first().click();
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
  const battery = (name: string) =>
    dialog.getByRole("checkbox", { name: "State of charge of " + name });
  await battery("Battery 1").click();
  const input = dialog.locator('input[inputmode="decimal"]');
  await input.fill("67");
  const batteries = config.devices.batteries;
  batteries.bat3 = {
    ...batteries.bat1,
    device_id: "bat3",
    measurement_key_soc_factor: "bat3-soc-factor",
  };
  await refresh();
  await expect(battery("Battery 3")).not.toBeChecked();
  await expect(input).toHaveValue("67");
  await battery("Battery 3").click();
  await input.last().fill("43");
  delete batteries.bat1;
  await refresh();
  await expect(battery("Battery 1")).toHaveCount(0);
  await expect(dialog.getByRole("alert")).toContainText("bat1");
  await expect(input).toHaveValue("43");
  const post = page.waitForRequest("**/v1/energy-management/run");
  await dialog.getByRole("button", { name: "Start planning" }).click();
  expect((await post).postDataJSON()).toEqual({ soc: { bat3: 43 } });
  app.check();
});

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
  // The list of the devices has the form for all rooms. A smaller window keeps what is in it.
  config.thermal = { zones: { hall: {}, study: {}, kitchen: {} } };
  config.eosdash.plan = { device_alias: { hall: "Upstairs", study: "Upstairs" } };
  await page.goto(base + "#/devices");
  const panel = page.getByRole("region", { name: "Absences", exact: true });
  const submit = panel.getByRole("button", { name: "Report absence" });
  const zone = (name: string) => panel.getByRole("checkbox", { name });
  await expect(zone("Upstairs (hall)")).toBeVisible();
  await expect(zone("Kitchen")).toBeVisible();
  await panel.getByLabel("Note").fill("All rooms");
  await page.setViewportSize({ width: 720, height: 820 });
  await expect(page.locator(".equipment")).toHaveCSS("gap", "6px");
  await expect(panel.getByLabel("Note")).toHaveValue("All rooms");
  await page.setViewportSize({ width: 1280, height: 720 });
  await page.goto(base + "#/devices/hp1");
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
  const { config, writes } = await keepSettings(page);
  await page.goto(base + "#/settings/devices");
  const bat2 = row(page, "devices/batteries/bat2");
  await removeEntry(page, "devices/batteries/bat2");
  const { batteries } = config.devices;
  batteries.bat3 = { ...batteries.bat1, device_id: "bat3" };
  await refreshSettings(page);
  await expect(row(page, "devices/batteries/bat3")).toBeVisible();
  await expect(bat2).toHaveCount(0);
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  // The inverter lets go of it too.
  expect(writes.map((write) => write.split(" ")[0]).toSorted()).toEqual([
    "devices/batteries",
    "devices/inverters/inv2/battery_id",
    "file",
  ]);
  expect(Object.keys(config.devices.batteries)).toEqual(["bat1", "bat3"]);
  await refreshSettings(page);
  await expect(bat2).toHaveCount(0);
  await expect(saveButton(page)).toHaveCount(0);
  app.check();
});

test("conflicting removals need a decision and discard restores the server entry", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config } = await keepSettings(page);
  await page.goto(base + "#/settings/devices");
  const bat2 = row(page, "devices/batteries/bat2");
  const save = saveButton(page);
  await removeEntry(page, "devices/batteries/bat2");
  config.devices.batteries.bat2.max_soc_percentage = 83;
  await refreshSettings(page);
  const keep = page.getByRole("button", { name: "Keep Battery 2" });
  await expect(keep).toBeVisible();
  await expect(page.locator("main").getByRole("alert")).toHaveAttribute("data-tone", "error");
  await refreshSettings(page);
  await expect(save).toBeDisabled();
  await keep.click();
  await expect(save).toHaveCount(0);
  await removeEntry(page, "devices/batteries/bat2");
  config.devices.batteries.bat2.max_soc_percentage = 85;
  await refreshSettings(page);
  await page.getByRole("button", { name: "Confirm removal of Battery 2" }).click();
  await expect(save).toBeEnabled();
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard", exact: true }).click();
  await expect(bat2).toBeVisible();
  // A value that is not valid yet needs the decision too.
  const budget = await visit(page, "optimization/search/time_budget_seconds");
  await enter(budget, "0");
  config.optimization.search.time_budget_seconds = 25;
  await refreshSettings(page);
  await expect(page.getByText(/changed on the server after you edited it/)).toBeVisible();
  await enter(budget, "15");
  await expect(save).toBeDisabled();
  await page.getByRole("button", { name: "Use the new value" }).click();
  await expect(page.getByRole("heading", { name: "Planning", exact: true })).toBeFocused();
  await expect(budget).toHaveValue("25");
  await expect(save).toHaveCount(0);
  expect(app.calls.some((c) => c.startsWith("PUT config/"))).toBe(false);
  app.check();
});

test("a value that changes on the server meanwhile is never overwritten without a decision", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page);
  await page.goto(base + "#/settings/location");
  const latitude = await open(page, "general/latitude");
  const save = saveButton(page);
  const conflict = page.getByText(/^Latitude changed on the server/);
  await enter(latitude, "51.5");
  config.general.latitude = 50;
  await refreshSettings(page);
  await expect(latitude).toHaveValue("51.5");
  await expect(save).toBeDisabled();
  await expect(conflict).toBeVisible();
  await page.getByRole("button", { name: "Use the new value" }).click();
  await expect(page.getByRole("heading", { name: "Location", exact: true })).toBeFocused();
  await expect(latitude).toHaveValue("50");
  await expect(save).toHaveCount(0);
  // A change the page has not seen yet stops the write.
  await enter(latitude, "51.5");
  config.general.latitude = 49;
  await save.click();
  await expect(conflict).toBeVisible();
  await page.getByRole("button", { name: "Keep my change" }).click();
  await expect(latitude).toHaveValue("51.5");
  await expect(save).toBeEnabled();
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
  await save.click();
  await expect(page.getByText(/couldn't check the current value/).first()).toBeVisible();
  await expect(latitude).toHaveValue("51.5");
  expect(puts).toBe(0);
  // After a lost answer to a write that took effect the file is not written.
  Object.assign(answer, { status: 200, json: 49 });
  await save.click();
  await expect(page.getByText(/^Wattwerk didn't confirm every change/)).toBeVisible();
  await expect(page.getByText("In effect, saved automatically")).toBeVisible();
  await expect(latitude).toHaveValue("51.5");
  await expect(notSaved(page)).toHaveCount(0);
  expect(puts).toBe(1);
  expect(writes).toEqual([]);
  app.check();
});

test("nothing but the page itself moves while a refused write is checked", async ({ page }) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page, ({ general }) =>
    Object.assign(general, { config_save_mode: "MANUAL", latitude: 51.3 }),
  );
  const reads = gate();
  await page.route("**/v1/config", async (route) => {
    await reads.pass();
    return route.fulfill({ json: config });
  });
  await page.goto(base + "#/settings/setup");
  const steps = page.getByRole("list", { name: "Set-up steps" });
  await steps.getByRole("button", { name: /Location/ }).click();
  // A step warns only after it was left with something missing.
  const warnings = steps.locator("[data-mark=missing]");
  await expect(warnings).toHaveCount(0);
  const latitude = await open(page, "general/latitude");
  await enter(latitude, "51.5");
  config.general.latitude = 48;
  reads.close();
  await saveButton(page).click();
  await expect.poll(() => reads.waiting()).toBeGreaterThan(0);
  const discard = page.getByRole("button", { name: "Discard", exact: true });
  const step = steps.getByRole("button", { name: /Solar/ });
  for (const control of [discard, step, latitude]) await expect(control).toBeDisabled();
  reads.open();
  await expect(page.getByText(/^Latitude changed on the server/)).toBeVisible();
  await expect(latitude).toHaveValue("51.5");
  await discard.click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Discard", exact: true }).click();
  await expect(latitude).toHaveValue("48");
  await step.click();
  await expect(warnings).toHaveText(/Location/);
  expect(writes).toEqual([]);
  app.check();
});

test("keeping a secret that somebody set meanwhile still asks when it changes again", async ({
  page,
}) => {
  const app = await ingress(page);
  const path = "load/vrm/token";
  const { config } = await keepSettings(page, ({ load }) => (load.vrm.token = null));
  let tag = '"none"';
  const written: unknown[] = [];
  await page.route("**/v1/config/" + path, (route) => {
    if (route.request().method() === "GET")
      return route.fulfill({ json: config.load.vrm.token, headers: { etag: tag } });
    written.push(route.request().headers()["if-match"]);
    return route.fulfill({ json: config });
  });
  await page.goto(`${base}#/settings/advanced?part=load&path=${path}`);
  await enter(input(page, path), "mine");
  const rotate = (next: string) => {
    config.load.vrm.token = "***";
    tag = next;
  };
  rotate('"first"');
  await refreshSettings(page);
  const keep = page.getByRole("button", { name: "Keep my change" });
  // Without the read the write below goes through, which is what must not happen.
  const tagRead = () =>
    page.waitForResponse("**/v1/config/" + path, { timeout: 3000 }).catch(() => null);
  const read = tagRead();
  await keep.click();
  await read;
  rotate('"second"');
  await saveButton(page).click();
  await expect(keep).toBeVisible();
  expect(written).toEqual([]);
  const again = tagRead();
  await keep.click();
  await again;
  await saveButton(page).click();
  await expect.poll(() => written).toEqual(['"second"']);
  app.check();
});

test("the set-up keeps edits in view and tells a failed check from nothing missing", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page, ({ elecfee, prediction, weather }) => {
    elecfee.provider = "ElecFeeImport";
    prediction.hours = 12;
    weather.provider = "OpenMeteo";
  });
  await page.goto(base + "#/settings/setup");
  const steps = page.getByRole("list", { name: "Set-up steps" });
  const step = steps.locator("[aria-current=step]");
  const show = (name: RegExp) => steps.getByRole("button", { name }).click();
  // An older server does not check, so the page tells that the forecasts end too early.
  await expect(step).toContainText("Save");
  await expect(page.getByText(/^The forecasts end before the plan does/)).toBeVisible();
  // Clearing the fees keeps their question, and the way through the steps writes nothing.
  await show(/Price/);
  await expect(row(page, "elecfee/provider")).toContainText("Own data");
  await chooseSource(page, "elecfee", null);
  await expect(row(page, "elecfee/provider")).toContainText("Not used");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(step).toContainText("Consumption");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(step).toContainText("Save");
  expect(writes).toEqual([]);
  const save = saveButton(page);
  const done = page.locator(".done");
  await save.click();
  await expect(done).toContainText("All answers are saved.");
  await expect(done).toContainText("There can be no plan yet");
  expect(writes).toEqual(["elecfee/provider null", "file"]);
  const checks = gate();
  let areas: string | null = null;
  await page.route("**/v1/config/readiness", async (route) => {
    await checks.pass();
    return areas ? route.fulfill({ body: areas }) : route.fulfill(problem(503, "Busy", "Busy"));
  });
  const release = async () => {
    await expect.poll(() => checks.waiting()).toBeGreaterThan(0);
    const answered = page.waitForResponse("**/v1/config/readiness");
    checks.open();
    await answered;
  };
  // An edit during the check after the save stays in view, and so does another step.
  const unknown = page.getByText("Wattwerk couldn't check what is still missing.");
  const hours = await open(page, "prediction/hours");
  checks.close();
  await enter(hours, "20");
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  await enter(hours, "30");
  await release();
  await expect(unknown).toBeVisible();
  await expect(hours).toHaveValue("30");
  await expect(done).toHaveCount(0);
  checks.close();
  await save.click();
  await expect(isSaved(page)).toBeVisible();
  await show(/Price/);
  await release();
  await expect(step).toContainText("Price");
  await expect(done).toHaveCount(0);
  await show(/Save/);
  await expect(done).toContainText(
    "couldn't check whether something needed for the plan is missing",
  );
  expect(config.prediction.hours).toBe(30);
  // The answer of the server counts, not the rules of this page.
  const retry = page.locator(".wizard").getByRole("button", { name: "Try again" });
  areas = golden("c/readiness").get("first start")!.body;
  await retry.click();
  await expect(unknown).toHaveCount(0);
  await expect(done).toContainText("There can be no plan yet");
  const ready = JSON.parse(areas);
  for (const area of Object.keys(ready.areas)) ready.areas[area] = [];
  areas = JSON.stringify({ ...ready, ready: true });
  await refreshSettings(page);
  await expect(done).toContainText("makes no plan by itself");
  await expect(done.getByRole("link", { name: "Open overview" })).toBeVisible();
  app.check();
});

test("the set-up lists every open edit with a way back to it and saves them together", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page);
  const token = "load/vrm/token";
  const size = "devices/batteries/bat1/profile_adjustment/nominal_capacity_wh";
  await page.goto(`${base}#/settings/advanced?part=load&path=${token}`);
  await enter(input(page, token), "mine");
  await enter(await visit(page, size), "9");
  const steps = page.getByRole("list", { name: "Set-up steps" });
  const answers = page.locator(".wizard dl");
  const show = async (name: RegExp) => {
    await section(page, "Set-up").click();
    await steps.getByRole("button", { name }).click();
  };
  // The key belongs to a source that is not chosen, so no step shows it.
  await show(/Consumption/);
  await expect(row(page, "load/provider")).toContainText("Own data");
  await expect(row(page, token)).toHaveCount(0);
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(answers.locator("dd")).toHaveText(["9 kWh", "New, not saved yet"]);
  await expect(answers).not.toContainText("mine");
  // Each one is one click away, also inside a device.
  await answers.locator(`a[href$="${size}"]`).click();
  await expect(input(page, size)).toHaveValue("9");
  await expect(input(page, size)).toBeFocused();
  await expect(input(page, size)).toBeInViewport();
  await show(/Save/);
  await answers.getByRole("link", { name: /Victron VRM access key/ }).click();
  await expect(input(page, token)).toHaveValue("mine");
  await expect(input(page, token)).toBeFocused();
  await show(/Save/);
  expect(writes).toEqual([]);
  await saveButton(page).click();
  await expect(page.getByText("All answers are saved.")).toBeVisible();
  expect(writes).toEqual([size + " 9000", token + ' "mine"', "file"]);
  expect(config.devices.batteries.bat1.profile_adjustment.max_charge_power_w).toBe(5000);
  app.check();
});

test("the set-up tells what the server needs, finds the place and saves only at the end", async ({
  page,
}) => {
  const app = await ingress(page);
  const { writes } = await keepSettings(page);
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
  await page.goto(base + "#/settings/setup");
  const steps = page.getByRole("list", { name: "Set-up steps" });
  // What no step completes is named at the end, with links to the page and the setting.
  await steps.getByRole("button", { name: /Save/ }).click();
  const elsewhere = page.locator(".wizard section", { hasText: "Also still open" });
  await expect(elsewhere.getByRole("link", { name: "Meters and sensors" })).toHaveAttribute(
    "href",
    /#\/settings\/sensors$/,
  );
  await expect(elsewhere.getByRole("link", { name: /^No source is known/ })).toHaveAttribute(
    "href",
    /#\/settings\/adapters\?path=adapter\/provider$/,
  );
  await steps.getByRole("button", { name: /Location/ }).click();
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
  await expect(row(page, "general/latitude")).toContainText("51.25");
  const ask = finder.getByRole("button", { name: "Ask Home Assistant" });
  await ask.click();
  await expect(finder.getByRole("alert")).toContainText("no access to Home Assistant");
  await expect(ask).toBeFocused();
  const step = steps.locator("[aria-current=step] button");
  for (const name of ["Solar", "Devices", "Price", "Consumption", "Save"]) {
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(step).toContainText(name);
  }
  await expect(step).toHaveAttribute("type", "button");
  await expect(step).toHaveAttribute("data-slot", "button");
  expect(writes).toEqual([]);
  // The set-up ends also if the file cannot keep a value, but it does not say that all is saved.
  const finished = page.getByText("All answers are saved.");
  app.state.unstorable = true;
  await saveButton(page).click();
  await expect(page.getByText(/can't keep one of the values in effect/)).toBeVisible();
  await expect(page.locator(".done")).toContainText("There can be no plan yet");
  await expect(finished).toHaveCount(0);
  const location = ["general/latitude 51.25", "general/longitude 9.5"];
  expect(writes).toEqual([...location, "file"]);
  app.state.unstorable = false;
  await saveButton(page).click();
  await expect(finished).toBeVisible();
  expect(writes).toEqual([...location, "file", "file"]);
  // What another client changes later is not saved.
  app.state.settings = { saved: false, pending: false };
  await refreshSettings(page);
  await expect(finished).toHaveCount(0);
  app.check();
});

test("suggestions from Home Assistant can be refused and changed, and count only once saved", async ({
  page,
}) => {
  const app = await ingress(page);
  const { config, writes } = await keepSettings(page, (settings) =>
    Object.assign(settings, JSON.parse(answers.configDefault.body)),
  );
  await page.goto(base + "#/settings/setup");
  const found = page.getByRole("listitem");
  const suggestion = (name: string) => found.filter({ hasText: name });
  const tick = (name: string) => suggestion(name).getByRole("checkbox");
  await expect(tick("Meter for electricity you buy")).toBeChecked();
  // A guess waits for the user.
  await expect(tick("Meter for the consumption of the whole home")).not.toBeChecked();
  await tick("Meter for electricity you feed in").click();
  const battery = suggestion("Home battery");
  await expect(battery).toContainText("10 kWh");
  await battery.getByRole("button", { name: "Change: Home battery" }).click();
  await enter(battery.getByLabel("Usable size (kWh)"), "9.5");
  await expect(battery).toContainText("9.5 kWh");
  await expect(battery).toContainText("Battery charge level");
  // Another client sets the payment, and what is set needs no suggestion.
  const payment = tick("Payment for electricity you feed in");
  await expect(payment).toBeChecked();
  const change = page.getByRole("button", { name: /^Change: Payment/ });
  await change.click();
  const amount = suggestion("Payment for electricity you feed in").getByRole("textbox", {
    name: /ct\/kWh/,
  });
  await enter(amount, "");
  await expect(payment).not.toBeChecked();
  await enter(amount, "8");
  await expect(payment).toBeChecked();
  config.feedintariff.provider = "FeedInTariffTibber";
  await refreshSettings(page);
  await expect(payment).toHaveCount(0);
  await expect(battery).toContainText("9.5 kWh");
  await page.getByRole("radiogroup").getByRole("radio", { name: "Two" }).click();
  await page.getByRole("button", { name: /^Use \d+ suggestions and continue$/ }).click();
  const steps = page.getByRole("list", { name: "Set-up steps" });
  await expect(steps.locator("[aria-current=step]")).toContainText("Location");
  await steps.getByRole("button", { name: /Save/ }).click();
  expect(writes).toEqual([]);
  expect(config.devices.batteries).toBeNull();
  // The server refuses panels without a direction, so the way to the first one comes before.
  await expect(saveButton(page)).toBeDisabled();
  await page.getByRole("link", { name: /^Roof side 1: Tilt/ }).click();
  for (const side of [0, 1]) {
    const roof = `pvforecast/planes/${side}`;
    await enter(input(page, `${roof}/surface_tilt`), "30");
    await enter(row(page, `${roof}/surface_azimuth`).getByLabel("Degrees (°)"), "180");
  }
  await saveButton(page).click();
  await expect(isSaved(page)).toBeVisible();
  expect(writes.at(-1)).toBe("file");
  expect(writes.filter((write) => write === "file")).toHaveLength(1);
  const meters = config.adapter.homeassistant;
  expect(config.adapter.provider).toEqual(["HomeAssistant"]);
  expect(meters.grid_import_emr_entity_ids).toEqual(["sensor.meter_import"]);
  expect(meters.grid_export_emr_entity_ids).toBeNull();
  expect(meters.load_emr_entity_ids).toBeNull();
  expect(meters.device_measurement_entity_ids).toEqual({
    "battery1-soc-factor": "sensor.battery_soc",
  });
  expect(config.devices.batteries.battery1.profile_adjustment.nominal_capacity_wh).toBe(9500);
  expect(config.devices.inverters.inverter1.battery_id).toBe("battery1");
  expect(config.pvforecast.planes).toHaveLength(2);
  app.check();
});
