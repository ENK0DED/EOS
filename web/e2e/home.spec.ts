import { test, expect } from "@playwright/test";
import { base, ingress, fits, recording } from "./ingress";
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
  await expect(page.getByRole("columnheader", { name: "Consumption" })).toBeVisible();
  await page.getByRole("button", { name: "Refresh forecasts" }).click();
  await expect(page.getByText("Forecasts refreshed")).toBeVisible();
  expect(app.calls).toContain("POST prediction/update?force_update=true");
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
      body: answers.runFailed.body,
    });
  };
  const start = page.getByRole("button", { name: "Start planning" });
  await expect(page.getByRole("dialog")).toContainText("The plan has 96 intervals");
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
  await expect(page.getByText("Active storage")).toBeVisible();
  await page.getByRole("searchbox", { name: "Message or provider" }).fill("market");
  await page.getByRole("button", { name: "Filter", exact: true }).click();
  await expect.poll(() => app.calls.some((x) => x.includes("contains=market"))).toBe(true);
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
  await expect(page.locator(".plans")).not.toContainText("No plan yet");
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
  const inactive = page.getByText(/EOS skips fallbacks and forecast reuse/);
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

test("a lost planning response is recovered after reload without another POST", async ({
  page,
}) => {
  await page.clock.install();
  const app = await ingress(page);
  let id = "";
  let completed = false;
  app.state.run = async (route) => {
    id = route.request().headers()["idempotency-key"] ?? "";
    await route.abort("connectionreset");
  };
  await page.route("**/v1/operations/*", async (route) => {
    expect(route.request().url()).toBe(base + "v1/operations/" + id);
    await route.fulfill({
      json: {
        id,
        operation: "fastapi_energy_management_run_post",
        state: completed ? "completed" : "running",
        accepted_at: "2026-09-16T08:20:30Z",
        finished_at: completed ? "2026-09-16T08:20:34Z" : null,
      },
    });
  });
  await page.goto(base);
  await page.getByRole("button", { name: "Plan now" }).click();
  const firstLookup = page.waitForResponse("**/v1/operations/*");
  await page.getByRole("button", { name: "Start planning" }).click();
  await firstLookup;
  expect(id).toMatch(/^[a-f0-9]{32}$/);
  await page.reload();
  const receipt = page.locator('[role="status"] code');
  await expect(receipt).toHaveText(id);
  completed = true;
  await page.clock.fastForward(5000);
  await expect(receipt).toHaveCount(0);
  expect(app.calls.filter((c) => c === "POST energy-management/run")).toHaveLength(1);
  app.check();
});
