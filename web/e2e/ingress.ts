/** Playwright harness for the production bundle under a Home Assistant ingress prefix. */
import { expect, type Page, type Route } from "@playwright/test";
import { readFileSync } from "node:fs";
import { answers } from "../src/api/fixtures/recorded.json";
import { golden } from "../src/api/fixtures/golden";
import { forecasts } from "../src/api/fixtures/forecasts";
import { homeAssistant } from "../src/gallery/sample";
import type { Model, Models } from "../src/api";

// Model management is native-only, so the Python recordings have no model snapshots.
const disabled: Model = {
  id: "thermal",
  state: "disabled",
  reason: "No heating zones configured.",
  fallback: null,
  last_trained_at: null,
  progress: null,
  coverage: [],
  metrics: [],
  actions: [],
};
export const models: Models = {
  ...forecasts,
  models: [
    {
      ...disabled,
      id: "adaptive-pv",
      state: "ready",
      reason: null,
      last_trained_at: "2026-09-16T08:12:34Z",
      coverage: [
        { code: "archived_readings", label: "Archived readings", value: 8064, unit: "samples" },
        {
          code: "eligible_training_history",
          label: "Eligible training history",
          value: 84,
          unit: "days",
        },
      ],
      metrics: [
        {
          code: "plant_mae",
          scope: "plant",
          horizon_minutes: 30,
          pairs: 25,
          label: "Plant MAE · 30 min (25 pairs)",
          value: 102.5,
          baseline: 124.3,
          unit: "W",
        },
        {
          code: "plant_mae",
          scope: "plant",
          horizon_minutes: 60,
          pairs: 4,
          label: "Plant MAE · 60 min (4 pairs)",
          value: 0,
          baseline: null,
          unit: "W",
        },
      ],
      actions: ["retrain", "reset"],
    },
    {
      ...disabled,
      id: "residual-load",
      state: "learning",
      reason: "The monthly model is incomplete. Each fit needs at least 1,500 eligible hours.",
      fallback: "Base price extrapolation",
      progress: { completed: 12, total: 30, unit: "fits for 2026-09" },
      coverage: [{ code: "market_history", label: "Market history", value: 288, unit: "hours" }],
    },
    {
      ...disabled,
      id: "presence",
      state: "learning",
      reason: "Historical occupancy estimates need more observed quarter hours.",
      coverage: [
        { code: "least_supported_area", label: "Least supported area", value: 0, unit: "days" },
      ],
    },
    disabled,
  ],
};

export const base = "https://ha.test/api/hassio_ingress/eos-test/";
const folder = "src/domain/fixtures/configured/";
/** Read a response body from the configured reference household. */
export const recording = (name: string) => readFileSync(folder + name + ".json", "utf8");
const recorded = new Map(Object.values(answers).map((a) => [a.method + " " + a.target, a]));
const files: Record<string, string> = {
  "energy-management/plan": "plan",
  "energy-management/thermal-plan": "thermal",
  "energy-management/optimization/solution": "solution",
  "energy-management/optimization/solution/OHMRAKEL42": "report",
};

const newer =
  /^(config\/readiness|homeassistant\/location|prediction\/overview|energy-management\/reports)/;

function initialState() {
  return {
    /** The configuration the page has, from the last answer that carried all of it. */
    config: Promise.resolve<unknown>(null),
    fresh: false,
    importProviders: [] as string[],
    failures: [] as string[],
    offline: false,
    /** Counts what the server published, as the real one does before a change ends. */
    revision: 1,
    /** What the server tells about its settings; null for a server that does not. */
    settings: { saved: true, pending: false } as {
      saved: boolean;
      pending: boolean;
      autosave?: boolean;
    } | null,
    /** The test itself keeps `revision` and `settings`, for changes of several clients. */
    scripted: false,
    /** The settings have an empty value that the file cannot hold. */
    unstorable: false,
    workload: async (route: Route) => route.fulfill({ status: 404 }),
    run: async (route: Route) => route.fulfill({ json: JSON.parse(recording("plan")) }),
  };
}
type State = ReturnType<typeof initialState>;
type Call = { name: string; method: string; url: URL };
type Answer = (typeof answers)[keyof typeof answers];
function reply(route: Route, a: Answer) {
  return route.fulfill({
    status: a.status,
    body: a.body,
    contentType: a.contentType ?? "application/json",
  });
}

function override(route: Route, { name, method }: Call, state: State) {
  if (name === "runtime")
    return route.fulfill({
      json: {
        started_at: "2026-09-16T08:20:30Z",
        revision: state.revision,
        queued: 0,
        draining: false,
        ...(state.settings && {
          settings_saved: state.settings.saved,
          settings_pending: state.settings.pending,
          settings_autosave: state.settings.autosave,
        }),
        storage: {
          active: "SQLite",
          requested: "SQLite",
          pending: 0,
          folder_changed: false,
          restart_required: false,
        },
        operations: [],
        providers: state.failures.map((failure, i) => ({
          id: "provider-" + i,
          failure,
          updated_at: null,
        })),
        provider_capabilities: state.importProviders.map((id) => ({
          id,
          enabled: true,
          import: true,
          price_history: false,
        })),
        jobs: [],
      },
    });
  if (name === "models" && method === "GET") return route.fulfill({ json: models });
  if (name === "homeassistant/home") return route.fulfill({ json: homeAssistant });

  if (name.startsWith("profile/")) return route.fulfill({ json: [] });

  // The recordings are of a server before these routes.
  if (newer.test(name)) return reply(route, answers.statusMissing);
  if (name === "energy-management/workload" && method === "GET") return state.workload(route);
  if (name === "energy-management/run" && method === "POST") return state.run(route);
  if (state.fresh && name === "config") return reply(route, answers.configDefault);
  if (state.fresh && name.startsWith("energy-management/"))
    return reply(route, answers.planMissing);
}

/** A refusal by the server itself, unlike JSON or a page of a proxy. */
export const problem = (status: number, title: string, detail: string) => ({
  status,
  contentType: "application/problem+json",
  body: JSON.stringify({ type: "about:blank", title, status, detail, instance: "/v1/config/x" }),
});

/** One value of the configuration, as the page checks it before a write. */
async function configValue(route: Route, path: string[], state: State) {
  let value = await state.config;
  for (const key of path) value = (value as Record<string, unknown> | null)?.[key];
  return value === undefined
    ? route.fulfill(problem(404, "Error on config value retrieval", path.join("/") + ": missing"))
    : route.fulfill({ json: value });
}

/** The settings of the last write, before one those of the recording. */
async function currentConfig(route: Route, state: State) {
  const json = (await state.config) ?? JSON.parse(recording("config"));
  return route.fulfill({ json });
}

function recordedReply(route: Route, { name, method, url }: Call, state: State) {
  const [area, ...path] = name.split("/").map(decodeURIComponent);
  if (area === "config" && path.length && method === "GET" && path[0] !== "backup")
    return configValue(route, path, state);
  if (name === "config" && method === "GET") return currentConfig(route, state);
  if (files[name] && method === "GET")
    return route.fulfill({ contentType: "application/json", body: recording(files[name]) });
  if (name === "resource/status") return reply(route, answers.statusMissing);
  if (name === "prediction/keys") return route.fulfill({ json: [] });
  if (name === "measurement/series") return reply(route, answers.statusMissing);
  if (name === "measurement/value" && method === "PUT")
    return reply(route, answers.measurementValue);
  if (name === "prediction/providers" && url.searchParams.has("enabled"))
    return route.fulfill({ json: ["PVForecastImport"] });
  if (name === "prediction/update/PVForecastImport") return reply(route, answers.updateAll);
  if (name === "admin/database/save" || name === "admin/cache/clear-expired")
    return reply(route, answers.cache);
  if (name === "logging/log") return reply(route, answers.logs);
  const response = recorded.get(method + " /v1/" + name);
  if (response) return reply(route, response);
}

function asset(route: Route, path: string) {
  return route.fulfill({ path: "dist/" + (path || "index.html") });
}

/** Serve the bundle and EOS responses within the prefix and collect unexpected requests. */
export async function ingress(page: Page) {
  const errors: string[] = [];
  const calls: string[] = [];
  const state = initialState();
  page.on("pageerror", (error) => errors.push(String(error)));
  page.on("response", (response) => {
    const method = response.request().method();
    const [, path] = response.url().split("/v1/config");
    if (!response.ok() || !(path === "" ? method === "GET" : path && method !== "GET")) return;
    // Only a save and a reset leave the settings as the file has them.
    if (method !== "GET" && !state.scripted) {
      state.revision += 1;
      if (state.settings)
        state.settings.saved = !state.unstorable && (path === "/file" || path === "/reset");
    }
    const known = state.config;
    state.config = response.json().catch(() => known);
  });
  await page.clock.setFixedTime(new Date("2026-09-16T08:20:30.123Z"));

  await page.route("**/*", async (route) => {
    const request = route.request();
    if (!request.url().startsWith(base)) {
      errors.push(request.url());
      return route.abort();
    }
    const url = new URL(request.url());
    const path = url.pathname.slice(new URL(base).pathname.length);
    if (!path.startsWith("v1/")) return asset(route, path);
    const name = path.slice(3);
    const method = request.method();
    calls.push(method + " " + name + url.search);

    if (state.offline) return route.abort("connectionfailed");
    const call = { name, method, url };
    const handled = override(route, call, state) ?? recordedReply(route, call, state);
    if (handled) return handled;
    errors.push(method + " " + path);
    return route.abort();
  });
  return { calls, state, check: () => expect(errors).toEqual([]) };
}

/** Answer the routes of the newer reference server from its recordings. */
export async function newerServer(page: Page) {
  const serve = (target: string, body: string) =>
    page.route("**" + target, (route) => route.fulfill({ contentType: "application/json", body }));
  const overview = JSON.parse(golden("d/overview").get("measured")!.body);
  // The recordings have no price range, which needs the trained price model.
  const estimated = overview.price.price.slice(-24) as [number, number][];
  overview.price.estimated_from = estimated[0]![0];
  overview.price.band = estimated.map(([time, n]) => ({
    time,
    p10: n - 9,
    p25: n - 4,
    p50: n,
    p75: n + 5,
    p90: n + 12,
  }));
  await serve("/v1/prediction/overview", JSON.stringify(overview));
  await serve("/v1/config/readiness", golden("c/readiness").get("missing settings")!.body);
  await serve("/v1/homeassistant/location", golden("a/location").get("location")!.body);
  for (const label of ["list", "report"]) {
    const { target, body } = golden("a/reports").get(label)!;
    await serve(target, body);
  }
}

/** Hold answers back while it is closed, to see a page that waits. */
export function gate() {
  let open = true;
  let held: (() => void)[] = [];
  return {
    pass: () => (open ? Promise.resolve() : new Promise<void>((resolve) => held.push(resolve))),
    waiting: () => held.length,
    close: () => {
      open = false;
    },
    open: () => {
      open = true;
      held.forEach((release) => release());
      held = [];
    },
  };
}

/** Check document width after local fonts have loaded. */
export async function fits(page: Page) {
  await page.evaluate(() => document.fonts.ready);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    page.url(),
  ).toBeLessThanOrEqual(0);
}

/** Change the language as another tab would, without leaving the open page. */
export async function speak(page: Page, language: "de" | "en") {
  await page.evaluate((newValue) => {
    const key = "wattwerk-language";
    localStorage.setItem(key, newValue);
    window.dispatchEvent(new StorageEvent("storage", { key, newValue, storageArea: localStorage }));
  }, language);
  await page.locator(`html[lang="${language}"]`).waitFor({ state: "attached" });
}
