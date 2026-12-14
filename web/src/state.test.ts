import { Effect, Schema } from "effect";
import { it, expect, vi, afterEach } from "vitest";
import { api, Config, Health, Plan, Solution, Ohmrakel42Solution } from "@/api";
import { NetworkError } from "@/api/errors";
import { answers } from "@/api/fixtures/recorded.json";
import { createHome } from "./state";

afterEach(() => vi.restoreAllMocks());

function setup() {
  const plan = Schema.decodeUnknownSync(Plan)(JSON.parse(answers.plan.body));
  const solution = Schema.decodeUnknownSync(Solution)(JSON.parse(answers.solution.body));
  const detail = Schema.decodeUnknownSync(Ohmrakel42Solution)(JSON.parse(answers.ohmrakel42.body));
  const health = Schema.decodeUnknownSync(Health)(JSON.parse(answers.health.body));
  const config = Schema.decodeUnknownSync(Config)(JSON.parse(answers.configDefault.body));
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
it("retries a mixed first snapshot once and keeps status polling separate", async () => {
  const { home } = setup();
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
it("locks writes across pages while planning", async () => {
  const { home, plan } = setup();
  const wait = Promise.withResolvers<void>();
  vi.spyOn(api, "run").mockReturnValue(Effect.promise(() => wait.promise).pipe(Effect.as(plan)));
  const first = home.run({});
  expect(home.busy.value).toBe("run");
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
      data: { "2026-09-16T08:00:00Z": key === "weather_temp_air" ? null : 0 },
    }),
  );
  await home.refresh();
  expect(home.missingProviders.value).toEqual(["WeatherImport"]);
  series.mockImplementation((key) =>
    Effect.succeed({
      data: { "2026-09-16T08:00:00Z": key === "weather_temp_air" ? 0 : null },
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
  expect(home.missingProviders.value).toEqual(["ElecFeeFixed"]);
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
  vi.spyOn(api, "runtime").mockReturnValue(
    Effect.succeed({
      started_at: "2026-03-26T00:00:00Z",
      revision: 1,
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
    }),
  );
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
