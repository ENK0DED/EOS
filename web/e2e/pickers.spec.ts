import { test, expect } from "@playwright/test";
import { base, fits, ingress } from "./ingress";
import { keepSettings, removeEntry, row } from "./settings";

test("the sensor of a battery is found by its room and chosen with the keyboard", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/settings/battery");
  const links = "adapter/homeassistant/device_measurement_entity_ids";
  const charge = row(page, `${links}/bat1-soc-factor`);
  await charge.getByRole("button", { name: /^Charge level/ }).click();
  await charge.getByRole("searchbox").fill("cellar charge");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(charge.getByRole("button", { name: /Battery charge level \(61 %\)/ })).toBeVisible();
  await expect(page.getByText("1 change not saved yet.")).toBeVisible();
  await expect(charge.getByText("Nothing found")).toHaveCount(0);

  // The page of all sensors shows the same choice, and one list serves both pages.
  await page.getByRole("link", { name: /^Meters and sensors/ }).click();
  await page.getByRole("button", { name: /^Device readings/ }).click();
  await expect(page.getByRole("button", { name: /Battery charge level \(61 %\)/ })).toBeVisible();
  await page.setViewportSize({ width: 360, height: 800 });
  await fits(page);
  expect(app.calls.filter((call) => call === "GET homeassistant/home")).toHaveLength(1);
  app.check();
});

test("the keyboard stays with a new device, and a link finds the setting of another row", async ({
  page,
}) => {
  const app = await ingress(page);
  await keepSettings(page, ({ devices }) => (devices.home_appliances = null));
  await page.goto(base + "#/settings/appliances");
  const add = page.getByRole("button", { name: "Add appliance" });
  await add.click();
  await page.keyboard.type("Washing machine");
  await page.keyboard.press("Enter");
  const card = row(page, "devices/home_appliances/washing_machine");
  await expect(card.locator("input:focus, button:focus")).toHaveCount(1);
  await removeEntry(page, "devices/home_appliances/washing_machine");
  await expect(add).toBeFocused();

  // The control of the meters shows the keys of the readings too.
  await page.goto(`${base}#/settings/sensors?path=measurement/grid_import_emr_keys`);
  const meters = row(page, "adapter/homeassistant/grid_import_emr_entity_ids");
  await expect(meters.locator("input:focus, button:focus")).toHaveCount(1);

  // Two batteries have the same settings, so the list finds and names each by its device.
  await page.goto(`${base}#/settings/advanced`);
  await expect(page.getByRole("searchbox")).toHaveAttribute("placeholder", /^For example/);
  await page.getByRole("searchbox").fill("battery 2 usable");
  const size = page.getByRole("button", { name: /^Usable battery size/ });
  await expect(size).toHaveCount(1);
  await expect(size).toHaveAccessibleName(/^Usable battery size, .*Battery 2/);
  app.check();
});
