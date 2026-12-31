import { test, expect } from "@playwright/test";
import { base, fits, ingress, speak } from "./ingress";

test("the gallery opens from the About dialog and shows every sample without the server", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base);
  await expect(page.getByRole("navigation").getByRole("link", { name: /gallery/i })).toHaveCount(0);
  // An icon shows its name on focus. A closed dialog gives the focus back.
  const about = page.getByRole("button", { name: "About Wattwerk" });
  await page.getByRole("button", { name: "Use dark theme" }).focus();
  await page.keyboard.press("Tab");
  await expect(page.locator(".name-tip", { hasText: "About Wattwerk" })).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(about).toBeFocused();
  await about.click();
  app.calls.length = 0;
  await page.getByRole("link", { name: "Component gallery" }).click();
  await expect(page.getByRole("heading", { name: "Component gallery" })).toBeVisible();
  await expect(page).toHaveTitle("Component gallery | Wattwerk");

  // A one-off that disappeared from its page is reported in place of its copy.
  const copies = page.locator("[data-oneoff]");
  expect(await copies.count()).toBeGreaterThan(65);
  await expect(page.getByText("The page changed, update the gallery.")).toHaveCount(0);
  await expect(page.locator("[data-excerpt]:empty")).toHaveCount(0);
  await expect(page.locator("main > .message")).toHaveCount(0);
  await expect(page.locator('[data-specimen="DeviceDetail"]')).toHaveCount(7);
  await expect(page.locator('[data-source="heating"]')).toContainText("K/kWh");

  // States that samples only reach after some input.
  for (const text of [
    "Enter a start, and an end after it.",
    "Enter a number.",
    "These zones are no longer available.",
    "The home time zone changed. Check the times",
    "Couldn't read the zone.",
    "Musterstadt, Hessen, Germany",
  ])
    await expect(page.locator("[data-specimen]").getByText(text).first()).toBeVisible();

  // What a field names as its explanation is there.
  const missing = await page
    .locator("[aria-describedby], label[for]")
    .evaluateAll((fields) =>
      fields
        .flatMap((field) =>
          (field.getAttribute("aria-describedby") ?? field.getAttribute("for")!).split(/\s+/),
        )
        .filter((id) => document.querySelectorAll(`[id="${CSS.escape(id)}"]`).length !== 1),
    );
  expect(missing).toEqual([]);

  // Samples stay on the page and keep their writes to themselves.
  await page.locator("[data-excerpt] a:visible").first().click();
  await page.locator("[data-excerpt]").getByRole("button", { name: "Filter" }).click();
  await page.getByRole("button", { name: "Values by interval" }).click();
  await expect(page.getByText("The page changed, update the gallery.")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/gallery$/);
  expect(app.calls).toEqual([]);

  await page.getByRole("link", { name: "Devices", exact: true }).first().click();
  await expect(page.getByRole("heading", { name: "Devices" })).toBeVisible();
  expect(app.calls).toContain("GET config");
  app.check();
});

test("the gallery fits phones and wide screens in both languages", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/gallery");
  const heading = page.getByRole("heading", { level: 1 });
  for (const [language, title] of [
    ["EN", "Component gallery"],
    ["DE", "Komponentengalerie"],
  ]) {
    if (language === "DE") await speak(page, "de");
    await expect(heading.filter({ hasText: title })).toBeVisible();
    for (const width of [320, 900, 1240]) {
      await page.setViewportSize({ width, height: 720 });
      await expect.poll(() => page.evaluate(() => innerWidth)).toBe(width);
      await fits(page);
      // Every number can be read in its field, and every column name in its column, also in the
      // large text of a browser.
      for (const size of ["", "24px"]) {
        const cut = await page.evaluate((text) => {
          document.documentElement.style.setProperty("font-size", text, "important");
          return [...document.querySelectorAll('[data-slot="number-input-control"], .points .name')]
            .filter((part) => part.clientWidth && part.scrollWidth > part.clientWidth)
            .map((part) => part.getAttribute("aria-label") ?? part.textContent);
        }, size);
        expect(cut, `${language} ${width} ${size}`).toEqual([]);
      }
      await page.evaluate(() => document.documentElement.style.removeProperty("font-size"));
    }
  }
  app.check();
});

test("shared looks stay the same on every page", async ({ page }) => {
  const app = await ingress(page);
  await page.goto(base + "#/gallery");
  await expect(page.locator(".track .band-auto").first()).toBeAttached();

  // A device mode has one color outside the green device card, and one on it.
  const seen: string[][] = [];
  for (const mode of ["charge", "discharge", "auto", "run", "off"]) {
    const colors = await page.locator(`.band-${mode}`).evaluateAll((parts) => {
      const of = (card: boolean) =>
        parts
          // The copies refresh while the page settles.
          .filter((part) => part.isConnected && !!part.closest(".feature") === card)
          .map((part) => getComputedStyle(part).backgroundColor);
      return [[...new Set(of(false))], [...new Set(of(true))]];
    });
    expect(colors, mode).toEqual([[expect.any(String)], [expect.any(String)]]);
    seen.push(colors.flat());
  }
  // No two modes share one, and an invalid color would be transparent.
  for (const place of [0, 1]) expect(new Set(seen.map((colors) => colors[place])).size).toBe(5);
  expect(seen.flat()).not.toContain("rgba(0, 0, 0, 0)");

  // Each kind of message has a color and an icon of its own, for the page and inside a panel.
  for (const place of [".page", ":not(.page)"]) {
    const kinds = await page
      .locator(`[data-specimen="Message"] .message${place}:not(:has(.animate-spin))`)
      .evaluateAll((all) =>
        all.map((one) => [
          getComputedStyle(one).backgroundColor,
          one.querySelector("svg")!.innerHTML,
        ]),
      );
    expect(kinds).toHaveLength(4);
    for (const part of [0, 1]) expect(new Set(kinds.map((kind) => kind[part])).size).toBe(4);
  }

  // An icon in a button has the color of its text, also inside a message or a list. The numbers of
  // the set-up steps have their own.
  const strayIcons = await page
    .locator('[data-slot="button"]:not(:has(.number)) svg')
    .evaluateAll((icons) =>
      icons
        .filter((icon) => {
          const button = icon.closest('[data-slot="button"]');
          return button && getComputedStyle(icon).color !== getComputedStyle(button).color;
        })
        .map((icon) => icon.closest('[data-slot="button"]')?.textContent),
    );
  expect(strayIcons).toEqual([]);

  // A hint or an error below one control does not stretch its neighbor.
  for (const source of ["period", "form"]) {
    const heights = await page
      .locator(`[data-source="${source}"] input`)
      .evaluateAll((inputs) =>
        inputs.map((input) => (input.closest(".control") ?? input).getBoundingClientRect().height),
      );
    expect(new Set(heights.filter((height) => height > 30)), source).toEqual(new Set([56]));
  }

  const look = (name: string) =>
    page
      .locator('[data-source="form"] [data-slot="field"]')
      .filter({ hasText: name })
      .locator("input")
      .evaluate((input) => {
        const { backgroundColor, color } = getComputedStyle(input);
        return { backgroundColor, color };
      });
  const [active, disabled] = [await look("Value"), await look("Disabled")];
  expect(disabled.backgroundColor).not.toBe(active.backgroundColor);
  expect(disabled.color).not.toBe(active.color);
  app.check();
});
