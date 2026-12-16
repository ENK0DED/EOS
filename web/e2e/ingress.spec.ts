import { readdirSync, readFileSync } from "node:fs";
import { brotliDecompressSync, gunzipSync } from "node:zlib";
import { expect, test, type Page } from "@playwright/test";
import { answers } from "../src/api/fixtures/recorded.json";
import { base, ingress, recording } from "./ingress";

test("the production dashboard has byte-exact compressed assets and lazy WebGPU chunks", () => {
  const assets = readdirSync("dist/assets");
  const index = readFileSync("dist/index.html", "utf8");
  for (const prefix of ["three-base-", "three-engine-", "render-"]) {
    const scripts = assets.filter((name) => name.startsWith(prefix) && name.endsWith(".js"));
    expect(scripts).toHaveLength(1);
    expect(index).not.toContain(scripts[0]);
    expect(readFileSync("dist/assets/" + scripts[0]).length).toBeLessThan(500_000);
  }
  for (const file of ["index.html", ...assets.map((name) => "assets/" + name)]) {
    if (!/\.(js|css|html|svg)$/.test(file)) continue;
    const source = readFileSync("dist/" + file);
    expect(brotliDecompressSync(readFileSync("dist/" + file + ".br")).equals(source), file).toBe(
      true,
    );
    expect(gunzipSync(readFileSync("dist/" + file + ".gz")).equals(source), file).toBe(true);
  }
});

async function harness(page: Page) {
  const app = await ingress(page);
  // Same origin as the dashboard, without booting its background polls.
  await page.route(base + "test", (route) =>
    route.fulfill({ contentType: "text/html", body: "<title>Ingress</title>" }),
  );
  await page.goto(base + "test");
  const request = (path: string, method = "GET") =>
    page.evaluate(
      async ({ path, method }) => {
        const response = await fetch(path, { method }).catch(() => null);
        return response && { status: response.status, body: await response.text() };
      },
      { path, method },
    );
  return { ...app, request };
}

test("offline failures precede dynamic replies, which precede fresh and recorded replies", async ({
  page,
}) => {
  const app = await harness(page);
  const plan = "v1/energy-management/plan";
  expect((await app.request(plan))?.body).toBe(recording("plan"));
  app.state.fresh = true;
  expect((await app.request(plan))?.status).toBe(answers.planMissing.status);
  expect((await app.request("v1/config"))?.body).toBe(answers.configDefault.body);
  app.state.run = (route) => route.fulfill({ status: 202 });
  app.state.workload = (route) => route.fulfill({ status: 204 });
  const run = "v1/energy-management/run";
  expect((await app.request(run, "POST"))?.status).toBe(202);
  expect((await app.request("v1/energy-management/workload"))?.status).toBe(204);
  app.state.offline = true;
  expect(await app.request(run + "?test=1", "POST")).toBeNull();
  expect(app.calls.at(-1)).toBe("POST energy-management/run?test=1");
  app.check();
});

test("unknown API requests and paths outside ingress fail the browser check", async ({ page }) => {
  const app = await harness(page);
  expect(await app.request("v1/unknown")).toBeNull();
  expect(() => app.check()).toThrow(/GET v1\/unknown/);
  expect(await app.request("/escaped")).toBeNull();
  expect(() => app.check()).toThrow(/escaped/);
  expect(app.calls).toEqual(["GET unknown"]);
});
