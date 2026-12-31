/** Steps through the settings pages, and a server that keeps what they write. */
import { type Locator, type Page, type Request } from "@playwright/test";
import { getAt, setAt } from "../src/settings/draft";
import { base, recording } from "./ingress";

/** The row of a setting, by its path in the configuration. */
export const row = (page: Page, path: string) => page.locator(`[id="field-${path}"]`);

/** The field of an open row. */
export const input = (page: Page, path: string) =>
  row(page, path).locator("input:visible, textarea:visible").first();

/** Open the row of a setting on this page and give its field. */
export async function open(page: Page, path: string) {
  // The help button of the row has no answer in its name.
  const trigger = row(page, path).getByRole("button", { name: /: / }).first();
  if ((await trigger.getAttribute("aria-expanded")) !== "true") await trigger.click();
  return input(page, path);
}

/** Follow a link to a setting, which opens the way to it, without a reload of the app. */
export async function visit(page: Page, path: string, section = "location") {
  await page.goto(`${base}#/settings/${section}?path=${path}`);
  return input(page, path);
}

export async function enter(field: Locator, value: string) {
  await field.fill(value);
  await field.press("Tab");
}

export const saveButton = (page: Page) => page.getByRole("button", { name: "Save", exact: true });
export const notSaved = (page: Page, count = 1) =>
  page.getByText(`${count} change${count === 1 ? "" : "s"} not saved`, { exact: true });
export const isSaved = (page: Page) => page.getByRole("main").getByText("Saved", { exact: true });
export const section = (page: Page, name: string) =>
  page
    .getByRole("navigation", { name: "Settings sections" })
    .getByRole("link", { name: new RegExp("^" + name) });

/** Have the page read the settings again, as after a change of another client. */
export async function refreshSettings(page: Page) {
  const response = page.waitForResponse("**/v1/config");
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await response;
}

/** The setting that a request is for, below `v1/config/`. */
export const settingOf = (request: Request) =>
  decodeURIComponent(request.url().split("/v1/config/")[1] ?? "");

/**
 * Keep the settings like the server: a write changes them, and every answer has all of them. The
 * test may change `config` itself for another client. `writes` has each write with its value.
 */
export async function keepSettings(page: Page, adjust: (config: any) => void = () => {}) {
  const config = JSON.parse(recording("config"));
  adjust(config);
  const writes: string[] = [];
  await page.route("**/v1/config", (route) => route.fulfill({ json: config }));
  await page.route("**/v1/config/**", (route) => {
    const request = route.request();
    const path = settingOf(request);
    if (request.method() === "GET") {
      const value = getAt(config, path.split("/"));
      return value === undefined ? route.fallback() : route.fulfill({ json: value });
    }
    if (request.method() !== "PUT") return route.fallback();
    // As the server: a device, room or channel as a whole comes only with its group.
    if (/^(devices\/[a-z_]+s|(thermal|presence)\/zones|measurement\/channels)\/[^/]+$/.test(path))
      return route.fulfill({
        status: 400,
        contentType: "application/problem+json",
        json: { type: "about:blank", title: "Error on update", status: 400, detail: path },
      });
    writes.push(path === "file" ? path : `${path} ${request.postData()}`);
    if (path !== "file")
      Object.assign(config, setAt(config, path.split("/"), request.postDataJSON()));
    return route.fulfill({ json: config });
  });
  return { config, writes };
}

/** Choose the source of a part, such as `weather`, by its name, or none. */
export async function chooseSource(page: Page, part: string, name: string | null) {
  const source = row(page, part + "/provider");
  await source.getByRole("button", { name: /^(Choose|Show all)/, expanded: false }).click();
  const all = source.getByRole("button", { name: /^More sources/ });
  if (await all.count()) await all.click();
  await source.getByRole("button", { name: name ? `“${name}”` : "Use no source" }).click();
}

/** Remove a device or room, which asks first. */
export async function removeEntry(page: Page, path: string) {
  await row(page, path)
    .getByRole("button", { name: /^Remove / })
    .click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
}
