import { expect, test } from "@playwright/test";
import { base, fits, ingress, models } from "./ingress";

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
  await expect(prices).toContainText("More price history needed.");
  await expect(prices).toContainText("Base price extrapolation");
  await expect(prices.getByRole("progressbar")).toHaveAccessibleName("Saved monthly models");
  await expect(prices.getByRole("progressbar")).toHaveAttribute(
    "aria-valuetext",
    "12 of 30 fits for 2026-09",
  );
  await expect(prices.getByRole("button")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Presence" }).locator("dd")).toHaveText("0");
  await page.getByRole("button", { name: "Switch to German" }).click();
  await page.setViewportSize({ width: 320, height: 760 });
  await expect(page.getByRole("heading", { name: "Modelle" })).toBeVisible();
  await expect(page.getByRole("cell").first()).toHaveText("102,5 W");
  await expect(page.getByRole("rowheader").first()).toHaveText("Anlagen-MAE · 30 min (25 Paare)");
  await expect(page.getByRole("progressbar")).toHaveAttribute(
    "aria-valuetext",
    "12 von 30 Modellen für 2026-09",
  );
  await page.getByRole("button", { name: "Zurücksetzen" }).click();
  await expect(page.getByRole("dialog")).toContainText("Messdaten und Prognosen bleiben erhalten");
  await fits(page);
  await page.keyboard.press("Escape");
  await page.getByRole("link", { name: "Einstellungen für Preise & Tarife öffnen" }).click();
  await expect(page).toHaveURL(/#\/settings\/prices/);
  await page.getByRole("link", { name: "Modelle", exact: true }).click();
  await page.getByRole("link", { name: "Einstellungen für Anwesenheit öffnen" }).click();
  await expect(page).toHaveURL(/#\/settings\/advanced\?part=presence/);
  await expect(page.getByRole("combobox").first()).toContainText("Anwesenheit");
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
  await page.getByRole("dialog").getByRole("button", { name: "Retrain" }).click();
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
  const dialog = page.getByRole("dialog");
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
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.route(base + "v1/models", (route) =>
    route.fulfill({ json: { models: models.models.map((m) => ({ ...m, actions: [] })) } }),
  );
  await page.clock.fastForward(30_000);
  await expect(page.getByRole("dialog")).toHaveCount(0);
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
  await expect(page.getByText(/does not offer model management/)).toBeVisible();
  unavailable = false;
  await page.getByRole("button", { name: "Try again" }).click();
  const retrain = page
    .getByRole("region", { name: "Adaptive PV" })
    .getByRole("button", { name: "Retrain" });
  await retrain.click();
  await page.getByRole("dialog").getByRole("button", { name: "Retrain" }).click();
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
