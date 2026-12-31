import { expect, test } from "@playwright/test";
import { base, fits, ingress, models, speak } from "./ingress";

test("models use home time, distinguish missing baselines from zero and localize the controls", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base);
  await page.getByRole("link", { name: "Models", exact: true }).click();
  const solar = page.getByRole("region", { name: "Adaptive PV" });
  await expect(solar.locator("time")).toContainText("2026");
  await expect(solar.locator("time")).toContainText("10:12");
  await expect(solar.getByRole("cell")).toHaveText(["102.5 W", "124.3 W", "0 W", "Unavailable"]);
  await expect(solar.getByRole("table")).toContainText(
    "The baseline is the uncorrected PV forecast.",
  );
  const prices = page.getByRole("region", { name: "Residual-load prices" });
  await expect(prices).toContainText("The monthly model is incomplete.");
  await expect(prices).toContainText("Base price extrapolation");
  await expect(prices.getByRole("progressbar")).toHaveAccessibleName("Saved monthly models");
  await expect(prices.getByRole("progressbar")).toHaveAttribute(
    "aria-valuetext",
    "12 of 30 fits for 2026-09",
  );
  await expect(prices.getByRole("button")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Presence" }).locator("dd")).toHaveText("0 days");
  await speak(page, "de");
  await page.setViewportSize({ width: 320, height: 760 });
  await expect(page.getByRole("heading", { name: "Modelle" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Anwesenheit" })).toContainText(
    "Für eine Schätzung sind noch zu wenige Viertelstunden beobachtet.",
  );
  await expect(page.getByRole("cell").first()).toHaveText("102,5 W");
  // With large text a unit may go below its number, but no number or word is split.
  const large = await page.addStyleTag({ content: "html { font-size: 150% }" });
  const split = await page.locator("table .num").evaluateAll((cells) =>
    cells.flatMap((cell) => {
      const text = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT).nextNode()!;
      return [...text.textContent!.matchAll(/\S+/g)].flatMap((word) => {
        const range = document.createRange();
        range.setStart(text, word.index);
        range.setEnd(text, word.index + word[0].length);
        return range.getClientRects().length > 1 ? word[0] : [];
      });
    }),
  );
  expect(split).toEqual([]);
  await large.evaluate((style) => (style as Element).remove());
  await expect(page.getByRole("rowheader").first()).toHaveText("30 min voraus (25 Paare)");
  await expect(page.getByRole("progressbar")).toHaveAttribute(
    "aria-valuetext",
    "12 von 30 Modellen für 2026-09",
  );
  await page.getByRole("button", { name: "Zurücksetzen" }).click();
  await expect(page.getByRole("alertdialog")).toContainText(
    "Messdaten und Prognosen bleiben erhalten",
  );
  await fits(page);
  await page.keyboard.press("Escape");
  await page
    .getByRole("region", { name: "Strompreise nach Residuallast" })
    .getByRole("link", { name: "Einstellungen für Preise öffnen" })
    .click();
  await expect(page).toHaveURL(/#\/settings\/prices/);
  await page.getByRole("link", { name: "Modelle", exact: true }).click();
  await page.getByRole("link", { name: "Einstellungen für Anwesenheit öffnen" }).click();
  await expect(page).toHaveURL(/#\/settings\/presence/);
  app.check();
});

test("adaptive PV separates retained error changes and archive size from recent accuracy", async ({
  page,
}) => {
  const app = await ingress(page);
  const pv = models.models[0];
  const sample = {
    n: 1234,
    days: 120,
    target_from_ms: 1735732800000,
    target_until_ms: 1746100800000,
  };
  const history = [
    { ...sample, horizon_minutes: 15, adaptive_mae_w: 101.2, raw_mae_w: 150.3 },
    { ...sample, horizon_minutes: 30, adaptive_mae_w: 125, raw_mae_w: 100 },
    { ...sample, horizon_minutes: 45, adaptive_mae_w: 0, raw_mae_w: 0 },
    { ...sample, horizon_minutes: 60, adaptive_mae_w: 5, raw_mae_w: 0 },
    { ...sample, horizon_minutes: 75, adaptive_mae_w: 0, raw_mae_w: 10 },
    { ...sample, horizon_minutes: 90, adaptive_mae_w: 10, raw_mae_w: null },
    { ...sample, horizon_minutes: 105, adaptive_mae_w: 99.99, raw_mae_w: 100 },
    { ...sample, horizon_minutes: 120, adaptive_mae_w: 10, raw_mae_w: 10 },
  ];
  const coverage = [
    ...pv.coverage,
    {
      code: "archived_long_forecasts",
      label: "Archived long forecasts",
      value: 1234567,
      unit: "records",
    },
    { code: "archived_forecasts", label: "Archived forecasts", value: 32000, unit: "records" },
    { code: "issued_baselines", label: "Issued baselines", value: 1, unit: "records" },
    { code: "archive_allocation", label: "Archive allocation", value: 12.5, unit: "MiB" },
  ];
  await page.route(base + "v1/models", (route) =>
    route.fulfill({
      json: { ...models, models: [{ ...pv, coverage, accuracy_history: history }] },
    }),
  );
  await page.goto(base + "#/models");
  const solar = page.getByRole("region", { name: "Adaptive PV" });
  const recent = solar.getByRole("table", { name: "Recent accuracy" });
  await expect(recent.getByRole("cell")).toHaveText(["102.5 W", "124.3 W", "0 W", "Unavailable"]);
  await expect(solar.locator("dd")).toHaveText([
    "8,064 samples",
    "84 days",
    "1,234,567 records",
    "32,000 records",
    "1 record",
    "12.5 MiB",
  ]);
  const retained = solar.getByRole("table", { name: "Retained accuracy" });
  await expect(retained).toContainText("730 UTC calendar days");
  const rows = retained.locator("tbody tr");
  await expect(rows.first()).toContainText("15 min");
  await expect(rows.first()).toContainText("1,234 pairs");
  await expect(rows.first()).toContainText("120 days");
  await expect(rows.first().getByRole("cell")).toHaveText(["101.2 W", "150.3 W", "32.7% lower"], {
    useInnerText: true,
  });
  await expect(rows.locator("td:last-child")).toHaveText([
    "32.7% lower",
    "25% higher",
    "No change",
    "5 W higher",
    "100% lower",
    "Unavailable",
    "<0.1% lower",
    "No change",
  ]);
  await fits(page);
  await page.setViewportSize({ width: 320, height: 760 });
  await speak(page, "de");
  await expect(solar).toContainText("Nutzbare Trainingsdaten");
  await expect(solar).toContainText("1.234.567 Datensätze");
  await expect(solar).toContainText("1 Datensatz");
  await expect(solar).toContainText("12,5 MiB");
  const german = solar.getByRole("table", { name: "Langzeitgenauigkeit" });
  await expect(german).toContainText("32,7 % niedriger");
  await expect(german).toContainText("1.234 Paare");
  await expect(german).toContainText("25 % höher");
  await fits(page);
  history.length = 0;
  await page.clock.fastForward(30_000);
  await expect(german).toHaveCount(0);
  await expect(solar.getByRole("table")).toHaveCount(1);
  app.check();
});

test("background retraining reports acceptance and polls until the server supplies a result", async ({
  page,
}) => {
  const app = await ingress(page);
  let state = "ready";
  await page.route(base + "v1/models**", (route) => {
    if (route.request().method() === "POST") state = "training";
    return route.fulfill({
      json: {
        ...models,
        models: models.models.map((m) =>
          m.id === "residual-load"
            ? { ...m, state, actions: state === "training" ? [] : ["retrain"], reason: null }
            : m,
        ),
      },
    });
  });
  await page.goto(base + "#/models");
  const prices = page.getByRole("region", { name: "Residual-load prices" });
  await prices.getByRole("button", { name: "Retrain" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Retrain" }).click();
  await expect(prices.getByRole("status")).toContainText("Training started");
  await expect(prices.getByRole("button")).toHaveCount(0);
  state = "ready";
  await page.clock.fastForward(5000);
  await expect(prices.getByText("Ready")).toBeVisible();
  await expect(prices.getByRole("button", { name: "Retrain" })).toBeEnabled();
  app.check();
});

test("actions require confirmation, serialize writes and replace the whole snapshot", async ({
  page,
}) => {
  const app = await ingress(page);
  const sent: string[] = [];
  const hold = Promise.withResolvers<void>();
  await page.route(base + "v1/models/adaptive-pv/*", async (route) => {
    const req = route.request();
    sent.push(req.method() + " " + req.url().slice(base.length) + " " + req.postData());
    await hold.promise;
    const reset = req.url().endsWith("/reset");
    return route.fulfill({
      json: {
        ...models,
        models: models.models.map((m) =>
          m.id === "adaptive-pv" && reset
            ? { ...m, actions: [], metrics: [], last_trained_at: null, state: "learning" }
            : m.id === "presence"
              ? { ...m, state: "training", reason: null }
              : m,
        ),
      },
    });
  });
  await page.goto(base + "#/models");
  const solar = page.getByRole("region", { name: "Adaptive PV" });
  const reset = solar.getByRole("button", { name: "Reset" });
  const dialog = page.getByRole("alertdialog");
  await reset.click();
  await expect(dialog).toContainText("Reset Adaptive PV?");
  await expect(dialog).toContainText("The next update can train the model again.");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(reset).toBeFocused();
  await solar.getByRole("button", { name: "Retrain" }).click();
  await expect(dialog).toContainText("Retrain Adaptive PV?");
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Retrain" }).click();
  await expect(solar.getByRole("status")).toContainText("Retraining…");
  await expect(reset).toBeDisabled();
  await expect(page.getByRole("button", { name: "Refresh" })).toBeDisabled();
  hold.resolve();
  await expect(page.getByRole("region", { name: "Presence" })).toContainText("Training");
  await reset.click();
  await dialog.getByRole("button", { name: "Reset" }).click();
  await expect(solar.getByRole("status")).toContainText("Model reset");
  await expect(solar.locator("time, table, button")).toHaveCount(0);
  expect(sent).toEqual([
    "POST v1/models/adaptive-pv/retrain {}",
    'POST v1/models/adaptive-pv/reset {"confirm":true}',
  ]);
  app.check();
});

test("a server refresh can revoke reset while the confirmation is open", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/models");
  await page.getByRole("button", { name: "Reset" }).click();
  await expect(page.getByRole("alertdialog")).toBeVisible();
  await page.route(base + "v1/models", (route) =>
    route.fulfill({
      json: { ...models, models: models.models.map((m) => ({ ...m, actions: [] })) },
    }),
  );
  await page.clock.fastForward(30_000);
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Reset" })).toHaveCount(0);
  expect(app.calls.filter((call) => call.startsWith("POST"))).toEqual([]);
  app.check();
});

test("model failures leave the rest of the app usable and stale actions disabled", async ({
  page,
}) => {
  const app = await ingress(page);
  let unavailable = true;
  await page.route(base + "v1/models", (route) =>
    unavailable ? route.fulfill({ status: 404, json: { detail: "Not found" } }) : route.fallback(),
  );
  await page.route(base + "v1/models/adaptive-pv/retrain", (route) => {
    unavailable = true;
    return route.fulfill({ status: 409, json: { detail: "Training already in progress" } });
  });
  await page.goto(base + "#/models");
  await expect(page.getByText(/doesn't offer model management/)).toBeVisible();
  unavailable = false;
  await page.getByRole("button", { name: "Try again" }).click();
  const retrain = page
    .getByRole("region", { name: "Adaptive PV" })
    .getByRole("button", { name: "Retrain" });
  await retrain.click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Retrain" }).click();
  await expect(page.getByText("Training already in progress")).toBeVisible();
  await expect(page.getByText("Last available data")).toBeVisible();
  await expect(retrain).toBeDisabled();
  unavailable = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(retrain).toBeEnabled();
  await page.getByRole("link", { name: "Overview" }).click();
  await expect(page.getByRole("heading", { name: "Home overview" })).toBeVisible();
  app.check();
});

test("price windows compare offline errors and presence names each data gap", async ({ page }) => {
  const app = await ingress(page);
  const forecast = {
    ...models.price_forecast,
    provider: "ElecPriceEnergyCharts",
    uses_price_history: true,
    lookback_days: 56,
    last_fit: { samples: 840, interval_seconds: 60 * 60, forecast_slots: 24 },
    keep_history: true,
    benchmark: [
      { days: 35, mae_eur_mwh: 12.35 },
      { days: 56, mae_eur_mwh: 11.12 },
      { days: 90, mae_eur_mwh: 0 },
    ],
  };
  const diagnostics = {
    missing_areas: ["Study", "Hall"],
    insufficient_areas: ["Kitchen"],
    stale_areas: ["Bedroom"],
  };
  await page.route(base + "v1/models", (route) =>
    route.fulfill({
      json: {
        ...models,
        price_forecast: forecast,
        models: models.models.map((row) => (row.id === "presence" ? { ...row, diagnostics } : row)),
      },
    }),
  );
  await page.goto(base + "#/models");
  const price = page.getByRole("region", { name: "Price forecast", exact: true });
  await expect(price.locator("dd")).toHaveText([
    "Energy-Charts Uses this lookback for ETS extrapolation when needed. Only available price history is used.",
    "56 days",
    "840 observations at 60 min intervals for 24 forecast intervals",
    "Indefinitely",
  ]);
  const table = price.getByRole("table", { name: "Offline price forecast comparison" });
  await expect(table).toContainText("Average error (€/MWh)");
  await expect(table).toContainText("Hourly wholesale prices for Germany and Luxembourg");
  await expect(table).toContainText("48-hour windows covering 2024");
  await expect(table).toContainText("don't measure live performance at your home");
  await expect(table.getByRole("rowheader")).toHaveText(["35 days", "56 days", "90 days"]);
  await expect(table.getByRole("cell")).toHaveText(["12.35", "11.12", "0"]);
  const presence = page.getByRole("region", { name: "Presence" });
  await expect(presence.getByRole("listitem")).toHaveText([
    "No presence readings Study, Hall",
    "Too few presence readings Kitchen",
    "Outdated presence readings Bedroom",
  ]);
  await page.setViewportSize({ width: 320, height: 760 });
  await speak(page, "de");
  const german = page.getByRole("region", { name: "Preisprognose", exact: true });
  await expect(german.getByRole("cell")).toHaveText(["12,35", "11,12", "0"]);
  await expect(german).toContainText("48-Stunden-Fenstern");
  await expect(page.getByText("Veraltete Anwesenheitsdaten")).toBeVisible();
  await fits(page);
  await german.getByRole("link").click();
  await expect(page).toHaveURL(/#\/settings\/prices/);
  app.check();
});

test("a forecast with no active provider or benchmark still shows its settings", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.route(base + "v1/models", (route) =>
    route.fulfill({
      json: {
        ...models,
        models: [],
        price_forecast: { ...models.price_forecast, lookback_days: 1 },
      },
    }),
  );
  await page.goto(base + "#/models");
  const price = page.getByRole("region", { name: "Price forecast" });
  await expect(price.locator("dd")).toHaveText([
    "No provider selected",
    "1 day",
    "Standard cleanup",
  ]);
  await expect(price.getByRole("table")).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: /loading/i })).toHaveCount(0);
  await page.route(base + "v1/models", (route) =>
    route.fulfill({
      json: {
        ...models,
        models: [],
        price_forecast: {
          ...models.price_forecast,
          provider: "ElecPriceFixed",
          lookback_days: 35,
          keep_history: false,
          benchmark: [],
        },
      },
    }),
  );
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(price).toContainText("Fixed price");
  await expect(price).toContainText("This provider doesn't use the ETS lookback.");
  app.check();
});

test("weather reports the active fallback, local coverage and failure reason even without models", async ({
  page,
}) => {
  const app = await ingress(page);
  const weather = {
    state: "fallback",
    provider: "OpenMeteo",
    active_provider: "BrightSky",
    last_success_at: "2026-09-16T08:12:34Z",
    coverage_end: "2026-09-16T17:50:30Z",
    remaining_hours: 9.5,
    reason: "OpenMeteo returned incomplete data.",
  };
  await page.route(base + "v1/models", (route) =>
    route.fulfill({ json: { ...models, models: [], weather } }),
  );
  await page.goto(base + "#/models");
  const panel = page.getByRole("region", { name: "Weather forecast" });
  await expect(page.getByRole("status").filter({ hasText: /loading/i })).toHaveCount(0);
  await expect(panel).toContainText("Fallback active");
  await expect(panel).toContainText(weather.reason);
  await expect(panel.locator("dd")).toHaveText([
    "Bright Sky",
    "Open-Meteo",
    /10:12/,
    "9.5 hours",
    /19:50/,
  ]);
  await page.setViewportSize({ width: 320, height: 760 });
  await speak(page, "de");
  const german = page.getByRole("region", { name: "Wetterprognose" });
  await expect(german).toContainText("Ersatzanbieter aktiv");
  await expect(german).toContainText("9,5 Stunden");
  await fits(page);
  Object.assign(weather, {
    state: "error",
    active_provider: null,
    remaining_hours: 0,
    reason: "No usable forecasts.",
  });
  await page.clock.fastForward(30_000);
  await expect(german).toContainText("Fehler");
  await expect(german).toContainText(weather.reason);
  await expect(german).toContainText("0 Stunden");
  await expect(german).not.toContainText("Bright Sky");
  await german.getByRole("link", { name: "Einstellungen für Wetter öffnen" }).click();
  await expect(page).toHaveURL(/#\/settings\/weather/);
  app.check();
});

test("heating estimates are opt-in and read-only", async ({ page }) => {
  const app = await ingress(page);
  await page.route(base + "v1/models", (r) =>
    r.fulfill({
      json: {
        ...models,
        models: models.models.map((m) =>
          m.id === "thermal" ? { ...m, zones: ["hall"], state: "ready" } : m,
        ),
      },
    }),
  );
  let reads = 0;
  await page.route(base + "v1/thermal/identification/hall", (r) => {
    reads++;
    expect(r.request().method()).toBe("GET");
    return r.fulfill({
      json: {
        zone: "hall",
        state: "observed",
        observation_only: true,
        basis: "delivered_heat",
        candidate: 0.125,
        configured: null,
        persistence: 0.4,
        training: 35,
        validation: 15,
      },
    });
  });
  await page.goto(base + "#/models");
  const check = page.getByRole("button", { name: "Evaluate history" });
  await expect(check).toBeDisabled();
  expect(reads).toBe(0);
  await page.getByRole("checkbox", { name: /meter measures/ }).check();
  await check.click();
  await expect(page.getByText("0.125 K")).toBeVisible();
  expect(reads).toBe(1);
  expect(app.calls.every((x) => x.startsWith("GET "))).toBe(true);
  app.check();
});
