import { Effect, Schema } from "effect";
import { it, expect, vi, afterEach } from "vitest";
import { api, Config, Health, Plan, Solution, Ohmrakel42Solution } from "@/api";
import { HttpError, NetworkError } from "@/api/errors";
import { answers } from "@/api/fixtures/recorded.json";
import { createHome } from "./state";

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const runtime = (revision: number) =>
  Effect.succeed({
    started_at: "2026-03-26T00:00:00Z",
    revision,
    draining: false,
    queued: 0,
    storage: {
      active: "SQLite",
      requested: "SQLite",
      pending: 0,
      folder_changed: false,
      restart_required: false,
    },
    operations: [],
    jobs: [],
  });

function setup() {
  const plan = Schema.decodeUnknownSync(Plan)(JSON.parse(answers.plan.body));
  const solution = Schema.decodeUnknownSync(Solution)(JSON.parse(answers.solution.body));
  const detail = Schema.decodeUnknownSync(Ohmrakel42Solution)(JSON.parse(answers.ohmrakel42.body));
  const health = Schema.decodeUnknownSync(Health)(JSON.parse(answers.health.body));
  const config = Schema.decodeUnknownSync(Config)(JSON.parse(answers.configDefault.body));
  vi.spyOn(api, "runtime").mockReturnValue(runtime(1));
  vi.spyOn(api, "health").mockReturnValue(Effect.succeed(health));
  vi.spyOn(api, "config").mockReturnValue(Effect.succeed(config));
  vi.spyOn(api, "solution").mockReturnValue(Effect.succeed(solution));
  vi.spyOn(api, "thermal").mockReturnValue(Effect.succeed([]));
  vi.spyOn(api, "plan").mockReturnValue(
    Effect.succeed({ ...plan, generated_at: "2026-09-16T08:20:30.139Z" }),
  );
  vi.spyOn(api, "ohmrakel42").mockReturnValue(Effect.succeed(detail));
  vi.spyOn(api, "predictionKeys").mockReturnValue(Effect.succeed([]));
  vi.spyOn(api, "measurementKeys").mockReturnValue(Effect.succeed([]));
  return { home: createHome((key) => key), plan, solution, detail };
}
it("joins by report IDs when the server serializes the plan and solution milliseconds apart", async () => {
  const { home, solution, detail } = setup();
  await home.refresh();
  expect(home.solution.value).toBe(solution);
  expect(home.report.value).toBe(detail);
  expect(home.expired.value).toBe(Date.now() >= Date.parse(home.plan.value!.valid_until!));
  await home.refresh(false);
  expect(api.health).toHaveBeenCalledTimes(2);
  expect(api.solution).toHaveBeenCalledTimes(1);
  vi.mocked(api.ohmrakel42).mockReturnValue(
    Effect.succeed({ ...detail, energy_management_plan_id: "another-run" }),
  );
  await home.refresh();
  expect(home.solution.value).toBeNull();
  expect(home.incomplete.value).toBe(true);
  home.dispose();
});
it("refreshes unchanged details exactly at the five-minute boundary", async () => {
  const start = Date.parse("2026-03-26T09:00:00Z");
  const clock = vi.spyOn(Date, "now").mockReturnValue(start);
  const { home } = setup();
  await home.refresh();
  clock.mockReturnValue(start + 299_999);
  await home.refresh(false);
  expect(api.config).toHaveBeenCalledTimes(1);
  clock.mockReturnValue(start + 300_000);
  await home.refresh(false);
  expect(api.config).toHaveBeenCalledTimes(2);
  home.dispose();
});

it("discards mismatched solution details while keeping the plan", async () => {
  const { home, detail, plan } = setup();
  vi.mocked(api.ohmrakel42).mockReturnValue(
    Effect.succeed({ ...detail, optimization_solution_id: "another-solution" }),
  );
  await home.refresh();
  expect(home.plan.value?.id).toBe(plan.id);
  expect(home.incomplete.value).toBe(true);
  expect(home.solution.value).toBeNull();
  expect(home.report.value).toBeNull();
  home.dispose();
});

it("retries a mixed first snapshot once and keeps status polling separate", async () => {
  const { home } = setup();
  const status = vi
    .spyOn(api, "runtime")
    .mockReturnValueOnce(runtime(1))
    .mockReturnValue(runtime(2));
  await home.refresh();
  expect(api.config).toHaveBeenCalledTimes(2);
  expect(home.config.value).not.toBeNull();
  status.mockReturnValue(runtime(3));
  await home.checkRuntime();
  await home.refresh(false);
  expect(api.config).toHaveBeenCalledTimes(3);
  home.dispose();
});
it("refreshes the details when a restarted server repeats its revision", async () => {
  const { home } = setup();
  const status = vi.spyOn(api, "runtime").mockReturnValue(runtime(1));
  await home.refresh();
  status.mockReturnValue(
    runtime(1).pipe(Effect.map((row) => ({ ...row, started_at: "2026-03-27T00:00:00Z" }))),
  );
  await home.refresh(false);
  expect(api.config).toHaveBeenCalledTimes(2);
  home.dispose();
});

it("discards a cancelled chart read when a write changes the configuration", async () => {
  const { home } = setup();
  const prior = Schema.decodeUnknownSync(Config)({ weather: { provider: "WeatherImport" } });
  const next = Schema.decodeUnknownSync(Config)({ weather: { provider: "OpenMeteo" } });
  const entered = Promise.withResolvers<void>();
  const delayed = Promise.withResolvers<void>();
  vi.mocked(api.config)
    .mockReturnValueOnce(Effect.succeed(prior))
    .mockReturnValue(Effect.succeed(next));
  vi.mocked(api.predictionKeys).mockReturnValue(Effect.succeed(["weather_temp_air"]));
  vi.spyOn(api, "prediction")
    .mockReturnValueOnce(
      Effect.promise(() => {
        entered.resolve();
        return delayed.promise;
      }).pipe(Effect.as({ data: { "2026-03-26T10:00:00Z": 7 } })),
    )
    .mockReturnValue(Effect.succeed({ data: { "2026-03-26T10:00:00Z": 12 } }));
  const pending = home.refresh();
  await entered.promise;
  home.applyConfig(next, true);
  await home.refresh();
  delayed.resolve();
  await pending;
  expect(home.config.value?.weather?.provider).toBe("OpenMeteo");
  expect(home.predictions.value.weather_temp_air?.data).toEqual({ "2026-03-26T10:00:00Z": 12 });
  home.dispose();
});

it("requires a known server identity before retaining charts", async () => {
  const { home } = setup();
  const cfg = Schema.decodeUnknownSync(Config)({ weather: { provider: "WeatherImport" } });
  vi.mocked(api.runtime).mockReturnValue(rejected(404));
  vi.mocked(api.config).mockReturnValue(Effect.succeed(cfg));
  vi.mocked(api.predictionKeys).mockReturnValue(Effect.succeed(["weather_temp_air"]));
  vi.spyOn(api, "prediction")
    .mockReturnValueOnce(Effect.succeed({ data: { "2026-03-26T10:00:00Z": 7 } }))
    .mockReturnValue(rejected(503));
  await home.refresh();
  expect(home.predictions.value.weather_temp_air).toBeDefined();
  await home.refresh(false);
  expect(home.predictions.value.weather_temp_air).toBeUndefined();
  vi.mocked(api.runtime).mockReturnValueOnce(runtime(1)).mockReturnValue(rejected(503));
  await home.refresh();
  expect(home.loadError.value).toBeTruthy();
  home.dispose();
});

it("locks writes across pages while planning", async () => {
  const { home, plan } = setup();
  const wait = Promise.withResolvers<void>();
  vi.spyOn(api, "run").mockReturnValue(Effect.promise(() => wait.promise).pipe(Effect.as(plan)));
  const first = home.run({});
  expect(home.busy.value).toBe("run");
  const receipt = home.pendingRun.value;
  home.forgetRun();
  expect(home.pendingRun.value).toBe(receipt);
  expect(await home.run({})).toBe(false);
  const write = vi.fn();
  await home.execute(Effect.sync(write), "save");
  expect(write).not.toHaveBeenCalled();
  wait.resolve();
  expect(await first).toBe(true);
  expect(home.busy.value).toBeNull();
  home.dispose();
});

it("reports missing weather and fee data separately, accepting zero as a reading", async () => {
  vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-09-16T08:20:00Z"));
  const { home } = setup();
  const cfg = Schema.decodeUnknownSync(Config)({
    weather: { provider: "WeatherImport" },
    elecfee: { provider: "ElecFeeFixed" },
  });
  vi.mocked(api.config).mockReturnValue(Effect.succeed(cfg));
  vi.mocked(api.predictionKeys).mockReturnValue(
    Effect.succeed(["weather_temp_air", "elecfee_consumption_amt_wh"]),
  );
  const series = vi.spyOn(api, "prediction").mockImplementation((key) =>
    Effect.succeed({
      data: {
        "2026-09-16T07:00:00Z": 12,
        "2026-09-16T08:00:00Z": key === "weather_temp_air" ? null : 0,
      },
    }),
  );
  await home.refresh();
  expect(series).toHaveBeenCalledWith("weather_temp_air", "2026-09-15T20:20:00.000Z");
  expect(home.missingProviders.value).toEqual(["WeatherImport"]);
  series.mockImplementation((key) =>
    Effect.succeed({
      data: { "2026-09-16T08:00:00": key === "weather_temp_air" ? 0 : null },
    }),
  );
  await home.refresh();
  expect(home.missingProviders.value).toEqual(["ElecFeeFixed"]);
  const last = home.lastCharts.value;
  series.mockReturnValue(
    Effect.fail(new NetworkError({ status: 0, method: "GET", url: "series", message: "Timeout" })),
  );
  await home.refresh();
  expect(home.incomplete.value).toBe(true);
  expect(home.offline.value).toBe(false);
  expect(home.lastCharts.value).toBe(last);
  expect(home.freshness.value.predictions.weather_temp_air).toBe("retained");
  expect(home.freshness.value.failures).toContainEqual({
    source: "predictions",
    key: "weather_temp_air",
    kind: "NetworkError",
    status: 0,
  });
  vi.mocked(api.predictionKeys).mockReturnValueOnce(rejected(503));
  vi.mocked(api.thermal).mockReturnValueOnce(rejected(500));
  await home.refresh();
  expect(home.freshness.value.predictions.weather_temp_air).toBe("retained");
  expect(home.freshness.value.failures).toEqual(
    expect.arrayContaining([
      { source: "predictionKeys", kind: "HttpError", status: 503 },
      { source: "thermal", kind: "HttpError", status: 500 },
    ]),
  );
  expect(home.freshness.value.failures.some((failure) => failure.source === "predictions")).toBe(
    false,
  );
  expect(home.missingProviders.value).toEqual(["ElecFeeFixed"]);
  const changed = Schema.decodeUnknownSync(Config)({ ...cfg, general: { latitude: 42 } });
  const previous = home.freshness.value;
  home.applyConfig(changed, true);
  expect(home.freshness.value).toEqual({ measurements: {}, predictions: {}, failures: [] });
  expect(home.freshness.value.measurements).not.toBe(previous.measurements);
  expect(home.freshness.value.predictions).not.toBe(previous.predictions);
  expect(home.freshness.value.failures).not.toBe(previous.failures);
  series.mockImplementation((key) => rejected(key === "weather_temp_air" ? 503 : 404));
  vi.mocked(api.config).mockReturnValue(Effect.succeed(changed));
  await home.refresh();
  expect(home.lastCharts.value).toBeNull();
  expect(home.freshness.value.predictions.weather_temp_air).toBe("unavailable");
  expect(previous.predictions.weather_temp_air).toBe("retained");
  expect(home.freshness.value.predictions.elecfee_consumption_amt_wh).toBe("missing");
  expect(home.missingProviders.value).toEqual(["WeatherImport", "ElecFeeFixed"]);
  home.dispose();
});
it("checks a disconnected forecast receipt without submitting the work twice", async () => {
  const { home } = setup();
  const send = vi
    .spyOn(api, "update")
    .mockReturnValue(
      Effect.fail(
        new NetworkError({ status: 0, method: "POST", url: "forecast", message: "Timeout" }),
      ),
    );
  const read = vi.spyOn(api, "operation");
  await home.updateForecast();
  const key = home.pendingRun.value!;
  expect(key).toMatch(/^[a-f0-9]{32}$/);
  await home.updateForecast();
  expect(send).toHaveBeenCalledTimes(1);
  vi.spyOn(api, "runtime").mockReturnValue(runtime(1));
  read.mockReturnValue(
    Effect.succeed({
      id: key,
      operation: "forecast",
      state: "completed",
      accepted_at: null,
      finished_at: "2026-03-26T00:00:05Z",
    }),
  );
  await home.checkRuntime();
  expect(read).toHaveBeenCalledWith(key);
  expect(home.pendingRun.value).toBeNull();
  expect(send).toHaveBeenCalledTimes(1);
  home.dispose();
});

function rejected(status: number) {
  return Effect.fail(
    new HttpError({ status, message: "Rejected", method: "POST", url: "forecast", body: "" }),
  );
}

it("releases a rejected write but keeps a conflict until the user checks it", async () => {
  const { home } = setup();
  vi.spyOn(api, "runtime").mockReturnValue(runtime(1));
  vi.spyOn(api, "operation").mockReturnValue(rejected(404));
  const send = vi
    .spyOn(api, "update")
    .mockReturnValueOnce(rejected(422))
    .mockReturnValueOnce(rejected(409))
    .mockReturnValue(Effect.void);
  await home.updateForecast();
  expect(home.pendingRun.value).toBeNull();
  await home.updateForecast();
  await home.checkRuntime();
  expect(home.pendingRun.value).toBeTruthy();
  expect(await home.run({})).toBe(false);
  home.forgetRun();
  expect(await home.updateForecast()).toBe(true);
  expect(home.pendingRun.value).toBeNull();
  expect(send).toHaveBeenCalledTimes(3);
  home.dispose();
});

it("recovers a failed plan after a reload without sending another plan", async () => {
  const storage = new Map<string, string>();
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => storage.get(key),
    setItem: (key: string, value: string) => storage.set(key, value),
    removeItem: (key: string) => storage.delete(key),
  });
  const { home } = setup();
  vi.spyOn(api, "runtime").mockReturnValue(runtime(1));
  const lookup = vi.spyOn(api, "operation").mockReturnValue(rejected(404));
  const send = vi.spyOn(api, "run").mockReturnValue(rejected(503));
  expect(await home.run({})).toBe(false);
  const id = home.pendingRun.value!;
  home.dispose();

  const reloaded = createHome((key) => key);
  expect(reloaded.pendingRun.value).toBe(id);
  expect(await reloaded.run({})).toBe(false);
  lookup.mockReturnValue(
    Effect.succeed({
      id,
      operation: "run",
      state: "failed",
      accepted_at: null,
      finished_at: null,
    }),
  );
  await reloaded.checkRuntime();
  expect(reloaded.recoveryMessage.value).toBe("ui.runFailed");
  expect(reloaded.error.value).toBe("ui.runFailed");
  expect(reloaded.pendingRun.value).toBeNull();
  expect(storage.size).toBe(0);
  expect(send).toHaveBeenCalledTimes(1);
  reloaded.dispose();
});

it("ignores an old receipt after acknowledgement and a new submission", async () => {
  const { home } = setup();
  vi.spyOn(api, "runtime").mockReturnValue(runtime(1));
  const entered = Promise.withResolvers<void>();
  const finish = Promise.withResolvers<void>();
  const lookup = vi.spyOn(api, "operation").mockReturnValue(rejected(404));
  vi.spyOn(api, "update").mockReturnValue(rejected(503));
  await home.updateForecast();
  await home.checkRuntime();
  const id = home.pendingRun.value!;
  lookup.mockReturnValueOnce(
    Effect.promise(() => {
      entered.resolve();
      return finish.promise;
    }).pipe(
      Effect.as({
        id,
        operation: "forecast",
        state: "completed" as const,
        accepted_at: null,
        finished_at: null,
      }),
    ),
  );
  const late = home.checkRuntime();
  await entered.promise;
  home.forgetRun();
  await home.updateForecast();
  const current = home.pendingRun.value;
  expect(current).toBeTruthy();
  expect(current).not.toBe(id);
  finish.resolve();
  await late;
  expect(home.pendingRun.value).toBe(current);
  expect(home.recovery.value).not.toBe("completed");
  expect(api.update).toHaveBeenCalledTimes(2);
  home.dispose();
});

it("keeps the previous snapshot when the runtime disappears halfway through a refresh", async () => {
  const { home, plan } = setup();
  await home.refresh();
  vi.mocked(api.plan).mockReturnValue(Effect.succeed({ ...plan, id: "another-plan" }));
  vi.mocked(api.runtime).mockReturnValueOnce(runtime(1)).mockReturnValueOnce(rejected(404));
  await home.refresh();
  expect(home.incomplete.value).toBe(true);
  expect(home.plan.value?.id).toBe(plan.id);
  await home.refresh(false);
  expect(home.plan.value?.id).toBe("another-plan");
  home.dispose();
});

it("distinguishes an incompatible report from a failed report read", async () => {
  const { home, solution } = setup();
  vi.mocked(api.ohmrakel42).mockReturnValueOnce(rejected(409)).mockReturnValueOnce(rejected(503));
  await home.refresh();
  expect(home.solution.value).toBe(solution);
  expect(home.report.value).toBeNull();
  expect(home.incomplete.value).toBe(false);
  await home.refresh();
  expect(home.incomplete.value).toBe(true);
  expect(home.freshness.value.failures).toContainEqual(
    expect.objectContaining({ source: "report" }),
  );
  home.dispose();
});

it("keeps a running receipt after a lost response and stops polling after disposal", async () => {
  const { home } = setup();
  const send = vi.spyOn(api, "update").mockReturnValue(rejected(503));
  const lookup = vi.spyOn(api, "operation").mockImplementation((id) =>
    Effect.succeed({
      id,
      operation: "forecast",
      state: "running" as const,
      accepted_at: null,
      finished_at: null,
    }),
  );
  await home.updateForecast();
  const id = home.pendingRun.value;
  expect(id).toBeTruthy();
  await home.checkRuntime();
  expect(lookup).toHaveBeenCalledWith(id);
  expect(home.recovery.value).toBe("running");
  home.forgetRun();
  expect(home.pendingRun.value).toBe(id);
  await home.updateForecast();
  expect(send).toHaveBeenCalledTimes(1);
  home.dispose();
  vi.mocked(api.runtime).mockClear();
  await home.checkRuntime();
  expect(api.runtime).not.toHaveBeenCalled();
});

it("requests the full charge age window without extending other meter queries", async () => {
  vi.spyOn(Date, "now").mockReturnValue(Date.parse("2026-09-16T08:20:30Z"));
  const { home } = setup();
  const config = Schema.decodeUnknownSync(Config)({
    optimization: { measurement_max_age_seconds: 14400 },
    prediction: { historic_hours: 1 },
    devices: { batteries: { bat1: { device_id: "bat1", measurement_key_soc_factor: "charge" } } },
  });
  vi.mocked(api.config).mockReturnValue(Effect.succeed(config));
  vi.mocked(api.plan).mockReturnValue(rejected(404));
  vi.mocked(api.solution).mockReturnValue(rejected(404));
  vi.mocked(api.measurementKeys).mockReturnValue(Effect.succeed(["charge", "bat1-charge-power-w"]));
  vi.spyOn(api, "status").mockReturnValue(rejected(404));
  const read = vi.spyOn(api, "measurement").mockImplementation((id, since) => {
    const at = "2026-09-16T05:20:30Z";
    const data: Record<string, number> = {};
    if (id === "charge" && since && Date.parse(since) <= Date.parse(at)) data[at] = 0.79;
    return Effect.succeed({ data });
  });
  await home.refresh();
  expect(read).toHaveBeenCalledWith("charge", "2026-09-16T04:20:30.000Z");
  expect(read).toHaveBeenCalledWith("bat1-charge-power-w", "2026-09-16T06:20:30.000Z");
  expect(home.model.value.current?.soc).toBe(79);
  expect(home.model.value.slots).toEqual([]);
  home.dispose();
});

it("reports device status and meter key failures separately", async () => {
  const { home } = setup();
  const config = Schema.decodeUnknownSync(Config)({
    devices: { batteries: { bat1: { device_id: "bat1" } } },
  });
  vi.mocked(api.config).mockReturnValue(Effect.succeed(config));
  vi.mocked(api.measurementKeys).mockReturnValue(rejected(503));
  vi.spyOn(api, "status").mockReturnValue(rejected(503));
  await home.refresh();
  expect(home.incomplete.value).toBe(true);
  expect(home.freshness.value.measurements).toEqual({});
  expect(home.freshness.value.failures).toEqual(
    expect.arrayContaining([
      expect.objectContaining({ source: "measurementKeys", status: 503 }),
      expect.objectContaining({ source: "status", key: "bat1", status: 503 }),
    ]),
  );
  home.dispose();
});

it("ignores an older timeout after a newer check confirms the same queued request", async () => {
  const { home } = setup();
  const entered = Promise.withResolvers<void>();
  const finish = Promise.withResolvers<void>();
  const lookup = vi.spyOn(api, "operation").mockReturnValue(rejected(404));
  const send = vi.spyOn(api, "run").mockReturnValue(rejected(503));
  await home.run({});
  await home.checkRuntime();
  const id = home.pendingRun.value!;
  lookup.mockReturnValueOnce(
    Effect.promise(() => {
      entered.resolve();
      return finish.promise;
    }).pipe(Effect.flatMap(() => rejected(504))),
  );
  const late = home.checkRuntime();
  await entered.promise;
  lookup.mockReturnValue(
    Effect.succeed({
      id,
      operation: "run",
      state: "queued",
      accepted_at: null,
      finished_at: null,
    }),
  );
  await home.checkRuntime();
  finish.resolve();
  await late;
  expect(home.recovery.value).toBe("queued");
  home.forgetRun();
  expect(await home.run({})).toBe(false);
  expect(home.pendingRun.value).toBe(id);
  expect(send).toHaveBeenCalledTimes(1);
  home.dispose();
});
