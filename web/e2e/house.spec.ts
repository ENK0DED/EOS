import { test, expect, type Locator } from "@playwright/test";
import { base, fits, ingress, recording, speak } from "./ingress";

const renderTimeout = { timeout: 15_000 };

async function expectNewFrame(image: Locator, previous: string | null) {
  await expect
    .poll(async () => {
      const current = await image.getAttribute("src");
      return !!current && current !== previous;
    }, renderTimeout)
    .toBe(true);
}

// Use Chromium's software WebGPU adapter on headless Linux only for the house tests.
test.use({
  launchOptions: {
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
    args:
      process.platform === "linux"
        ? [
            "--enable-unsafe-webgpu",
            "--use-angle=swiftshader",
            "--enable-features=Vulkan",
            "--use-vulkan=swiftshader",
            "--disable-vulkan-surface",
          ]
        : [],
  },
});

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const canvas = HTMLCanvasElement.prototype;
    canvas.getContext = new Proxy(canvas.getContext, {
      apply(target, element, args) {
        if (args[0] === "webgpu") document.documentElement.dataset.webgpu = "requested";
        if (args[0].includes("webgl")) document.documentElement.dataset.webgl = "requested";
        return Reflect.apply(target, element, args);
      },
    });
    const destroy = GPUDevice.prototype.destroy;
    GPUDevice.prototype.destroy = function () {
      destroy.call(this);
      document.documentElement.dataset.device = "released";
    };
  });
});

test.afterEach(async ({ page }) => {
  await expect(page.locator("html")).not.toHaveAttribute("data-webgl", "requested");
});

test("the house keeps the flow visible around the building and the header shares its mark with the tab", async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem("wattwerk-render-mode", "static"));
  const app = await ingress(page);
  await page.goto(base);
  const mark = page.locator(".brand img");
  await expect(mark).toBeVisible();
  await expect(page.locator('link[rel="icon"]')).toHaveAttribute(
    "href",
    (await mark.getAttribute("src"))!,
  );
  const house = page.locator('.scene .villa[aria-hidden="true"] img');
  await expect(house).toBeVisible(renderTimeout);
  await expect(page.locator("html")).toHaveAttribute("data-webgpu", "requested");
  await expect(page.locator("html")).toHaveAttribute("data-device", "released");
  const opacity = await house.evaluate(async (image: HTMLImageElement) => {
    await image.decode();
    const canvas = document.createElement("canvas");
    const ctx = canvas.getContext("2d")!;
    ctx.drawImage(image, 0, 0, 10, 10);
    const pixels = ctx.getImageData(0, 0, 10, 10).data;
    return [pixels[3], pixels[55 * 4 + 3], pixels[99 * 4 + 3]];
  });
  expect(opacity).toEqual([0, 255, 0]);
  for (const width of [930, 396, 320]) {
    await page.setViewportSize({ width, height: 800 });
    await fits(page);
    await expect(house).toBeVisible();
  }
  app.check();
});

test("readings and the configured house remain visible without a WebGPU adapter", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "gpu", {
      value: {
        async requestAdapter() {
          document.documentElement.dataset.adapter = "unavailable";
          return null;
        },
      },
    });
  });
  await page.goto(base);
  await expect(page.locator("html")).toHaveAttribute("data-adapter", "unavailable");
  await expect(page.locator(".villa svg")).toBeVisible();
  await expect(page.locator('.villa [data-part="roof-solar"]')).toBeVisible();
  await expect(page.locator(".reading")).toHaveCount(5);
  app.check();
});

test("an empty WebGPU frame leaves the SVG visible", async ({ page }) => {
  const app = await ingress(page);
  await page.addInitScript(() => {
    // Drop the submitted draws to simulate a device returning a transparent frame.
    GPUQueue.prototype.submit = () => {};
  });
  await page.goto(base);
  await expect(page.locator("html")).toHaveAttribute("data-device", "released", renderTimeout);
  await expect(page.locator(".villa svg")).toBeVisible();
  await expect(page.locator(".villa img")).toHaveCount(0);
  app.check();
});

test("the solar array, charger and night lighting each change the rendered house", async ({
  page,
}) => {
  // Multiple stills share a software WebGPU device in this test.
  test.setTimeout(60_000);
  // Keep the next row of Flow samples offscreen while the day and night views render.
  await page.setViewportSize({ width: 1240, height: 480 });
  const app = await ingress(page);
  await page.goto(base + "#/gallery");
  const flows = page.locator('[data-specimen="Flow"]');
  await flows.first().scrollIntoViewIfNeeded();
  const day = flows.first().locator(".villa img");
  const night = flows.nth(1).locator(".villa img");
  await expect(day).toBeVisible(renderTimeout);
  await expect(night).toBeVisible(renderTimeout);
  const daylight = await day.getAttribute("src");
  expect((await night.getAttribute("src")) === daylight).toBe(false);
  const copy = page.locator("[data-excerpt] .villa img");
  await expect(copy).toHaveAttribute("src", daylight!);

  const houses = page
    .locator('[data-specimen="SolarHome"]')
    .filter({ hasNot: page.locator('[data-source="house weather"]') });
  await houses.first().scrollIntoViewIfNeeded();
  const views = houses.locator("img");
  await expect(views).toHaveCount(4, renderTimeout);
  expect(
    await views.evaluateAll(
      (images) => new Set(images.map((image) => image.getAttribute("src"))).size,
    ),
  ).toBe(4);
  app.check();
});

test("the gallery previews weather, lighting and local seasons in 3D and SVG", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const app = await ingress(page);
  await page.goto(base + "#/gallery");
  const sample = page.locator('[data-source="house weather"]');
  await sample.scrollIntoViewIfNeeded();
  const image = sample.locator(".villa img");
  await expect(image).toBeVisible(renderTimeout);
  const before = await image.getAttribute("src");
  await expect(
    page.locator('[data-specimen="HomeDrawing"] [data-part=radiator]').first(),
  ).toBeAttached();
  const season = sample.getByRole("combobox", { name: "House season" });
  await season.press("Enter");
  await page.getByRole("option", { name: "Winter", exact: true }).click();
  await expect(page.locator('[data-specimen="HomeDrawing"] svg')).toHaveAttribute(
    "data-season",
    "winter",
  );
  await expectNewFrame(image, before);
  const initial = await image.getAttribute("src");
  const choice = sample.getByRole("combobox", { name: "House weather" });
  await choice.press("Enter");
  await page.getByRole("option", { name: "Heavy snow", exact: true }).click();
  await expect(choice).toBeFocused();
  await expectNewFrame(image, initial);
  const day = await image.getAttribute("src");
  const night = sample.getByRole("switch", { name: "Night lighting" });
  await night.press("Space");
  await expect(night).toBeChecked();
  await expectNewFrame(image, day);
  expect(app.calls).toEqual([]);
  app.check();
});

test("the forecast hour drives the overview's house even when the solar reading is zero", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.emulateMedia({ reducedMotion: "reduce" });
  const config = JSON.parse(recording("config"));
  config.weather.provider = "OpenMeteo";
  const rows: Record<string, string | number> = { weather_condition: "wmo:75", weather_ghi: 125 };
  await page.route("**/v1/config", (r) => r.fulfill({ json: config }));
  await page.route("**/v1/prediction/keys", (r) => r.fulfill({ json: Object.keys(rows) }));
  await page.route("**/v1/prediction/series?*", (r) => {
    const key = new URL(r.request().url()).searchParams.get("key")!;
    return r.fulfill({ json: { data: { "2026-09-16T08:00:00Z": rows[key] } } });
  });
  await page.goto(base);
  const image = page.locator(".scene .villa img");
  await expect(image).toBeVisible(renderTimeout);
  // A clear, unlit lawn is green. Accumulated snow is brighter and nearly neutral.
  const { rgb, flakes } = await image.evaluate(async (img: HTMLImageElement) => {
    await img.decode();
    const ctx = document.createElement("canvas").getContext("2d")!;
    ctx.canvas.width = img.naturalWidth;
    ctx.canvas.height = img.naturalHeight;
    ctx.drawImage(img, 0, 0);
    // The top 6% is above even the chimney. Flakes should already be visible.
    const band = ctx.getImageData(0, 0, ctx.canvas.width, Math.floor(ctx.canvas.height * 0.06));
    let flakes = 0;
    for (let i = 3; i < band.data.length; i += 4) if (band.data[i] > 80) flakes++;
    ctx.clearRect(0, 0, 100, 80);
    ctx.drawImage(img, 0, 0, 100, 80);
    return { rgb: Array.from(ctx.getImageData(48, 72, 1, 1).data), flakes };
  });
  expect(flakes).toBeGreaterThan(16);
  expect(rgb[2]).toBeGreaterThan(145);
  expect(rgb[2]).toBeGreaterThanOrEqual(rgb[1] - 10);
  await expect(page.locator(".reading")).toHaveCount(5);
  app.check();
});

test("the default scene draws new frames, stops offscreen and follows reduced motion", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const app = await ingress(page);
  await page.addInitScript(() => {
    const submit = GPUQueue.prototype.submit;
    GPUQueue.prototype.submit = function (commands) {
      const state = document.documentElement.dataset;
      state.submits = String(Number(state.submits ?? 0) + 1);
      return submit.call(this, commands);
    };
  });
  await page.goto(base);
  const house = page.locator(".scene .villa");
  const live = house.locator("canvas");
  await expect(live).toBeVisible(renderTimeout);
  const count = () => page.evaluate(() => Number(document.documentElement.dataset.submits));
  const initial = await count();
  await expect.poll(count, { timeout: 10_000 }).toBeGreaterThan(initial);
  await house.evaluate((el) => {
    el.style.display = "none";
  });
  await expect(live).toHaveCount(0);
  await expect(page.locator("html")).toHaveAttribute("data-device", "released");
  await page.emulateMedia({ reducedMotion: "reduce" });
  await house.evaluate((el) => {
    el.style.removeProperty("display");
  });
  await expect(house.locator("img")).toBeVisible(renderTimeout);
  await expect(live).toHaveCount(0);
  await expect(page.locator(".reading")).toHaveCount(5);
  app.check();
});

test("SVG previews every style and only configured accessories without loading Three.js", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.addInitScript(() => localStorage.setItem("wattwerk-render-mode", "svg"));
  const rendered: string[] = [];
  page.on("request", (r) => {
    if (/\/assets\/(?:render|three-base|three-engine)-/.test(r.url())) rendered.push(r.url());
  });
  await page.goto(base + "#/settings/appearance");
  const panel = page.locator(".appearance");
  const scene = panel.locator(".villa");
  const styles = panel.getByRole("radiogroup", { name: "House style" }).getByRole("radio");
  await expect(styles).toHaveCount(7);
  // Each is a card with a picture of the house, not a dot before a text.
  for (const drawing of await styles.locator("svg[data-shape]").all())
    expect((await drawing.boundingBox())!.width).toBeGreaterThan(90);
  const pill = panel.getByRole("radio", { name: "Simple image" });
  expect(await pill.evaluate((radio) => radio.scrollHeight - radio.clientHeight)).toBe(0);
  for (const style of await styles.all()) {
    await style.click();
    await expect(style).toBeChecked();
    await expect(scene.locator("svg")).toHaveAttribute(
      "data-shape",
      (await style.locator("[data-shape]").getAttribute("data-shape"))!,
    );
    await expect(scene.locator("[data-part=garage]")).toHaveCount(1);
    await expect(scene.locator("[data-part=driveway]")).toHaveCount(1);
    const shape = await scene.locator("svg").getAttribute("data-shape");
    if (shape === "row" || shape === "apartment") {
      const entries = scene.locator("[data-part=entry]");
      await expect(entries).toHaveCount(shape === "row" ? 3 : 1);
      // Transform the bottom of the unit door back to the 400 × 320 artboard.
      // Even the furthest doorstep projects below y=180. Upper floors do not.
      for (const entry of await entries.all()) {
        const threshold = await entry.evaluate((door: SVGUseElement) => {
          const art = door.ownerSVGElement!.getScreenCTM()!;
          const ground = new DOMPoint(0.5, 1).matrixTransform(door.getScreenCTM()!);
          return ground.matrixTransform(art.inverse()).y;
        });
        expect(threshold).toBeGreaterThan(180);
      }
    }
  }
  await panel.getByRole("checkbox", { name: "Garage" }).click();
  await expect(scene.locator("[data-part=garage]")).toHaveCount(0);
  await expect(scene.locator("[data-part=rack]")).toHaveCount(1);
  await expect(scene.locator("[data-part=garden]")).toHaveAttribute("data-season", "autumn");
  await panel.getByRole("combobox", { name: "Panel placement" }).click();
  await page.getByRole("option", { name: "Balcony solar", exact: true }).click();
  await expect(panel.getByRole("checkbox", { name: "Inverter" })).toBeDisabled();
  await expect(scene.locator("[data-part=inverter]")).toHaveCount(0);
  await expect(scene.locator("[data-part=battery]")).toHaveCount(1);
  await panel.getByRole("combobox", { name: "Panel placement" }).click();
  await page.getByRole("option", { name: "Roof and balcony" }).click();
  await panel.getByRole("radio", { name: "4", exact: true }).click();
  await expect(scene.locator("[data-part=roof-solar]")).toHaveCount(1);
  await expect(scene.locator("[data-part=balcony-panel]")).toHaveCount(4);
  await panel.getByRole("combobox", { name: /Body style/ }).click();
  await page.getByRole("option", { name: "SUV" }).click();
  await panel.locator(".swatch").nth(1).click();
  await expect(scene.locator("[data-body=suv] [fill]").first()).toBeAttached();
  await expect(panel.locator(".hex")).toHaveValue(/#d7403c/i);
  await panel.getByRole("checkbox", { name: "Cars and chargers" }).click();
  await expect(scene.locator("[data-part=car]")).toHaveCount(0);
  await page.setViewportSize({ width: 320, height: 730 });
  await fits(page);
  await page.getByRole("combobox", { name: "Language" }).click();
  await page.getByRole("option", { name: "Deutsch" }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "de");
  await fits(page);
  await expect(page.locator("html")).not.toHaveAttribute("data-webgpu", "requested");
  expect(rendered).toEqual([]);
  app.check();
});

test("the enlarged SVG uses keyboard zoom, measured equipment labels and a focus return on phones", async ({
  page,
}) => {
  await page.setViewportSize({ width: 360, height: 720 });
  await page.addInitScript(() => localStorage.setItem("wattwerk-render-mode", "svg"));
  const app = await ingress(page);
  await page.goto(base);
  const trigger = page.getByRole("button", { name: "Explore the house" });
  await trigger.press("Enter");
  const dialog = page.getByRole("dialog", { name: "House" });
  const stage = dialog.getByRole("group", { name: "Explore the house" });
  await expect(stage).toBeFocused();
  const drawing = stage.locator("svg[data-shape]");
  await expect(drawing).toHaveAttribute("viewBox", "0 0 400 320");
  await stage.press("+");
  await expect(drawing).toHaveAttribute("viewBox", "40 32 320 256");
  await stage.press("ArrowRight");
  await expect(drawing).not.toHaveAttribute("viewBox", "40 32 320 256");
  await stage.press("Home");
  await expect(drawing).toHaveAttribute("viewBox", "0 0 400 320");
  const labels = dialog.getByRole("button", { name: "Equipment" });
  await labels.click();
  await expect(labels).toHaveAttribute("aria-pressed", "true");
  await expect(dialog.locator("dt").filter({ hasText: "Solar panels" })).toHaveCount(1);
  await expect(dialog.locator("dt").filter({ hasText: "Home battery" })).toHaveCount(1);
  await expect(dialog.locator("dd").filter({ hasText: "0.00 kW" })).toHaveCount(0);
  await fits(page);
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused();
  await expect(page.locator("html")).not.toHaveAttribute("data-webgpu", "requested");
  app.check();
});

test("the inspection uses each car's own measurement, including zero and export", async ({
  page,
}) => {
  const app = await ingress(page);
  await page.goto(base + "#/gallery");
  const sample = page.locator('[data-specimen="HomeInspector"]');
  const pack = sample.locator("[data-part=battery]");
  await expect(pack).toHaveAttribute("data-state", "charging");
  await sample.getByRole("combobox", { name: "Battery status" }).click();
  await page.getByRole("option", { name: "Discharging", exact: true }).click();
  await expect(pack).toHaveAttribute("data-state", "discharging");
  await sample.locator(".home-art").click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Equipment" }).click();
  const rows = dialog.locator("dl > div");
  await expect(rows.filter({ hasText: "Home battery" }).locator("dd")).toHaveText(
    "Discharging, 64 %",
  );
  await expect(rows.nth(-2).locator("dd")).toHaveText("0.00 kW");
  await expect(rows.last().locator("dd")).toHaveText("-3.20 kW");
  await page.keyboard.press("Escape");
  await speak(page, "de");
  await expect(sample.getByRole("combobox", { name: "Batteriestatus" })).toContainText("Entlädt");
  app.check();
});

test("still 3D responds to an explicit camera change without starting a frame loop", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 480, height: 780 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.addInitScript(() => {
    const submit = GPUQueue.prototype.submit;
    GPUQueue.prototype.submit = function (commandBuffers) {
      document.documentElement.dataset.lastSubmit = String(
        Number(document.documentElement.dataset.lastSubmit ?? 0) + 1,
      );
      return submit.call(this, commandBuffers);
    };
  });
  const app = await ingress(page);
  await page.goto(base);
  await expect(page.locator(".scene .villa img")).toBeVisible({ timeout: 15000 });
  await page.getByRole("button", { name: "Explore the house" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.locator("canvas")).toBeVisible({ timeout: 20000 });
  const count = () => page.evaluate(() => Number(document.documentElement.dataset.lastSubmit));
  // A DOM-only change must leave the still frame alone. Moving the camera
  // then requires a new submission, even with reduced motion.
  const initial = await count();
  await dialog.getByRole("button", { name: "Equipment" }).click();
  await expect(dialog.locator(".marker").first()).toBeVisible();
  expect(await count()).toBe(initial);
  await dialog.getByRole("button", { name: "Rotate left" }).click();
  await expect.poll(count, { timeout: 10_000 }).toBeGreaterThan(initial);
  // A panned view can have empty sky at its centre when the tab is restored.
  await dialog.locator(".inspection").evaluate((stage) => {
    for (const [key, count] of [
      ["+", 7],
      ["ArrowLeft", 26],
      ["ArrowUp", 26],
    ] as const) {
      for (let i = 0; i < count; i++)
        stage.dispatchEvent(new KeyboardEvent("keydown", { key, shiftKey: true }));
    }
  });
  const visibility = (value: DocumentVisibilityState) =>
    page.evaluate((state) => {
      Object.defineProperty(document, "visibilityState", { configurable: true, value: state });
      document.dispatchEvent(new Event("visibilitychange"));
    }, value);
  await visibility("hidden");
  await expect(dialog.locator("canvas")).toHaveCount(0);
  await visibility("visible");
  await expect(dialog.locator("canvas")).toBeVisible({ timeout: 20000 });
  await dialog.getByRole("button", { name: "Reset view" }).click();
  await page.keyboard.press("Escape");
  await expect(page.locator(".scene .villa img")).toBeVisible();
  await expect(page.locator(".villa canvas")).toHaveCount(0);
  app.check();
});

test("mist fills the transparent air and fades to a clear perimeter", async ({ page }) => {
  const app = await ingress(page);
  await page.emulateMedia({ reducedMotion: "reduce" });
  const config = JSON.parse(recording("config"));
  config.weather.provider = "OpenMeteo";
  await page.route("**/v1/config", (r) => r.fulfill({ json: config }));
  await page.route("**/v1/prediction/keys", (r) => r.fulfill({ json: ["weather_condition"] }));
  await page.route("**/v1/prediction/series?*", (r) =>
    r.fulfill({ json: { data: { "2026-09-16T08:00:00Z": "wmo:45" } } }),
  );
  await page.goto(base);
  const image = page.locator(".scene .villa img");
  await expect(image).toBeVisible({ timeout: 15000 });
  const [left, right, corner, center] = await image.evaluate(async (img: HTMLImageElement) => {
    await img.decode();
    const ctx = document.createElement("canvas").getContext("2d")!;
    ctx.drawImage(img, 0, 0, 100, 80);
    return [
      [20, 12],
      [80, 12],
      [0, 0],
      [50, 40],
    ].map(([x, y]) => ctx.getImageData(x, y, 1, 1).data[3]);
  });
  expect(Math.min(left, right)).toBeGreaterThan(10);
  expect(Math.max(left, right)).toBeLessThan(160);
  expect(corner).toBe(0);
  expect(center).toBe(255);
  // Narrow layouts place the upper readings above the drawing. Moving the
  // canvas into another wrapper must not change its alignment to the scene.
  await page.setViewportSize({ width: 375, height: 780 });
  await page.locator(".scene .villa").evaluate((villa) => {
    const wrapper = document.createElement("div");
    wrapper.style.cssText = "position:relative;width:100%;height:100%";
    villa.before(wrapper);
    wrapper.append(villa);
  });
  await page.emulateMedia({ reducedMotion: "no-preference" });
  const weather = page.locator(".scene canvas");
  await expect(weather).toBeVisible({ timeout: 15000 });
  const inset = await weather.evaluate(
    (canvas) =>
      canvas.getBoundingClientRect().top - canvas.closest(".scene")!.getBoundingClientRect().top,
  );
  expect(Math.abs(inset)).toBeLessThan(2);
  app.check();
});
