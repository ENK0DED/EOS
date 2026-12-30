import { test, expect } from "@playwright/test";
import { base, fits, ingress } from "./ingress";

test("the sensor of a battery is found by its room and chosen with the keyboard", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/battery");
  const links = "adapter/homeassistant/device_measurement_entity_ids";
  const row = page.locator(`[id="field-${links}/bat1-soc-factor"]`);
  await row.getByRole("button", { name: /^Charge level/ }).click();
  await row.getByRole("searchbox").fill("cellar charge");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(row.getByRole("button", { name: /Battery charge level \(61 %\)/ })).toBeVisible();
  await expect(page.getByText("1 change not applied yet.")).toBeVisible();

  // The page of all sensors shows the same choice, and one list serves both pages.
  await page.getByRole("link", { name: /^Meters and sensors/ }).click();
  await page.getByRole("button", { name: /^Device readings/ }).click();
  await expect(page.getByRole("button", { name: /Battery charge level \(61 %\)/ })).toBeVisible();
  await page.setViewportSize({ width: 360, height: 800 });
  await fits(page);
  expect(app.calls.filter((call) => call === "GET homeassistant/home")).toHaveLength(1);
  app.check();
});
