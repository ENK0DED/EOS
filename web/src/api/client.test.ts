import plantMetric from "./fixtures/plant-metric.json";
import { diagnosticLabel } from "@/models/messages";
import { Effect, Exit } from "effect";
import { describe, expect, it, vi } from "vitest";
import { forecasts } from "./fixtures/forecasts";
import { golden } from "./fixtures/golden";
import recorded from "./fixtures/recorded.json";
import {
  type ApiError,
  EosApi,
  isNotFound,
  isOutdated,
  isStale,
  isUnreachable,
  layer,
  makeEosApi,
  makeTransport,
  sameSettings,
  type TransportShape,
} from "./index";

type Name = keyof typeof recorded.answers;

interface Sent {
  readonly url: string;
  readonly method: string;
  readonly headers: Record<string, string>;
  readonly body: string | undefined;
  readonly signal: AbortSignal | undefined;
}

const BASE = "http://eos.test/api/hassio_ingress/token/";

function answer(name: Name): Response {
  const recordedAnswer = recorded.answers[name];
  return new Response(recordedAnswer.status === 204 ? null : (recordedAnswer.body ?? ""), {
    status: recordedAnswer.status,
    headers:
      recordedAnswer.contentType === null ? {} : { "content-type": recordedAnswer.contentType },
  });
}

/** A fake server that answers each request with the next of the given answers. */
function fake(...answers: Array<Name | Response | (() => Promise<Response>)>) {
  const sent: Sent[] = [];
  const queue = [...answers];
  const fetch: TransportShape["fetch"] = async (url, init) => {
    sent.push({
      url,
      method: init.method ?? "GET",
      headers: { ...(init.headers as Record<string, string>) },
      body: typeof init.body === "string" ? init.body : undefined,
      signal: init.signal ?? undefined,
    });
    const next = queue.shift();
    if (next === undefined) throw new Error("no answer left");
    if (typeof next === "function") return next();
    return typeof next === "string" ? answer(next) : next;
  };
  const api = makeEosApi(makeTransport({ fetch, baseUrl: BASE, timeoutMs: 1000 }));
  return { api, sent };
}

function failure<A>(effect: Effect.Effect<A, ApiError>): Promise<ApiError> {
  return Effect.runPromise(Effect.flip(effect));
}

describe("requests", () => {
  it("uses the native model action contract under the ingress prefix", async () => {
    const snapshot = {
      ...forecasts,
      models: [
        {
          id: "adaptive-pv",
          state: "learning",
          reason: null,
          fallback: "Uncorrected forecast",
          last_trained_at: null,
          progress: { completed: 0, total: 14, unit: "days" },
          coverage: [],
          metrics: [
            plantMetric,
            {
              code: "mae",
              scope: "plant",
              horizon_minutes: null,
              pairs: null,
              label: "MAE",
              value: 0,
              baseline: null,
              unit: "W",
            },
          ],
          accuracy_history: [
            {
              horizon_minutes: 15,
              n: 1234,
              days: 120,
              adaptive_mae_w: 101.2,
              raw_mae_w: 150.3,
              target_from_ms: 1735732800000,
              target_until_ms: 1746100800000,
            },
          ],
          actions: ["retrain", "reset"],
        },
      ],
    };
    const { api, sent } = fake(
      Response.json(snapshot),
      Response.json(snapshot),
      Response.json(snapshot),
    );
    expect(await Effect.runPromise(api.models())).toEqual(snapshot);
    expect(await Effect.runPromise(api.modelAction("adaptive-pv", "retrain"))).toEqual(snapshot);
    expect(await Effect.runPromise(api.modelAction("adaptive-pv", "reset"))).toEqual(snapshot);
    expect(
      sent.map(({ url, method, body, headers }) => [url, method, body, headers["Content-Type"]]),
    ).toEqual([
      [BASE + "v1/models", "GET", undefined, undefined],
      [BASE + "v1/models/adaptive-pv/retrain", "POST", "{}", "application/json"],
      [BASE + "v1/models/adaptive-pv/reset", "POST", '{"confirm":true}', "application/json"],
    ]);
  });

  it("rejects unexpected model responses and propagates model conflicts", async () => {
    const { api } = fake(
      Response.json({ ...forecasts, models: [{ id: "thermal", actions: ["delete"] }] }),
      Response.json({ detail: "No retained model" }, { status: 409 }),
    );
    expect((await failure(api.models()))._tag).toBe("DecodeError");
    expect(await failure(api.modelAction("thermal", "reset"))).toMatchObject({
      _tag: "ProblemError",
      status: 409,
      message: "No retained model",
    });
  });

  it("sends relative URLs under the base, with JSON headers", async () => {
    const { api, sent } = fake("health");
    const health = await Effect.runPromise(api.health());
    expect(health.status).toBe("alive");
    expect(sent[0]?.url).toBe(`${BASE}v1/health`);
    expect(sent[0]?.method).toBe("GET");
    expect(sent[0]?.headers.Accept).toBe("application/json");
    expect(sent[0]?.headers["Content-Type"]).toBeUndefined();
  });

  it("keeps the default transport relative to the page", async () => {
    const urls: string[] = [];
    const transport = makeTransport({
      fetch: async (url) => {
        urls.push(url);
        return answer("health");
      },
    });
    await Effect.runPromise(makeEosApi(transport).health());
    expect(urls).toEqual(["v1/health"]);
    expect(() => makeTransport({ baseUrl: "http://eos.test" })).toThrow(/must end with/);
  });

  it("encodes configuration paths segment by segment and sends the value as JSON", async () => {
    const { api, sent } = fake("configConfigured", "configConfigured");
    await Effect.runPromise(api.setConfig("/devices/batteries/bat 1/min_soc_percentage/", 15));
    expect(sent[0]?.url).toBe(`${BASE}v1/config/devices/batteries/bat%201/min_soc_percentage`);
    expect(sent[0]?.method).toBe("PUT");
    expect(sent[0]?.body).toBe("15");
    expect(sent[0]?.headers["Content-Type"]).toBe("application/json");
    await Effect.runPromise(api.setConfig("elecprice/provider", null));
    expect(sent[1]?.body).toBe("null");
  });

  it("refuses invalid arguments without sending anything", async () => {
    const { api, sent } = fake();
    const refused = [
      api.setConfig("general/../server", 1),
      api.setConfig("general//latitude", 1),
      api.setConfig("", 1),
      api.setConfig("general/latitude", undefined),
      api.configValue("."),
      api.status(""),
      api.deleteAbsence("../config"),
      api.deleteAbsence("a/b"),
      api.update("x/../y"),
      api.modelAction("../config" as never, "reset"),
      api.modelAction("presence", "clear" as never),
      api.revertConfig(" "),
      api.setMeasurement("load0_mr", "2026-09-16T08:00:00Z", Number.NaN),
      api.setMeasurement("load0_mr", "now-ish", 1),
      api.measurement("load0_mr", "soon"),
      api.logs(0),
      api.logs(2.5),
      api.run([] as unknown as Record<string, unknown>),
    ];
    for (const effect of refused) {
      const error = await failure(effect as Effect.Effect<unknown, ApiError>);
      expect(error._tag).toBe("RequestError");
      expect(error.status).toBe(0);
      expect(error.message).not.toBe("");
    }
    expect(sent).toHaveLength(0);
  });

  it("builds the query of series, values, logs, providers and revert", async () => {
    const { api, sent } = fake(
      "predictionSeries",
      "measurementValue",
      "logs",
      "providers",
      "configDefault",
    );
    await Effect.runPromise(
      api.prediction("pvforecast_ac_power", "2026-09-16T08:00:00Z", undefined, {
        interval: "15 minutes",
      }),
    );
    await Effect.runPromise(api.setMeasurement("load0_emr", "2026-09-16T01:00:00Z", 1e-7));
    await Effect.runPromise(api.logs(50, { level: "WARNING" }));
    await Effect.runPromise(api.providers(true));
    await Effect.runPromise(api.revertConfig("20260916082030"));
    const urls = sent.map((request) => new URL(request.url));
    expect(urls[0]?.pathname).toBe("/api/hassio_ingress/token/v1/prediction/series");
    expect(Object.fromEntries(urls[0]!.searchParams)).toEqual({
      key: "pvforecast_ac_power",
      start_datetime: "2026-09-16T08:00:00Z",
      interval: "15 minutes",
    });
    expect(sent[1]?.method).toBe("PUT");
    expect(Object.fromEntries(urls[1]!.searchParams)).toEqual({
      datetime: "2026-09-16T01:00:00Z",
      key: "load0_emr",
      value: "1e-7",
    });
    expect(Object.fromEntries(urls[2]!.searchParams)).toEqual({
      limit: "50",
      level: "WARNING",
      view: "flat",
      tail: "true",
    });
    expect(urls[3]?.search).toBe("?enabled=true");
    expect(sent[4]?.method).toBe("PUT");
    expect(urls[4]?.search).toBe("?backup_id=20260916082030");
  });

  it("reads uncached workload counts and diagnostics, rejecting malformed previews", async () => {
    const preview = {
      control_slots: 96,
      tail_slots: 0,
      forecast_slots: 192,
      cycle_slots: null,
      warnings: ["Large forecast"],
      errors: ["Check dishwasher.num_cycles"],
    };
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(Response.json(preview))
      .mockResolvedValueOnce(Response.json({ ...preview, errors: "invalid" }))
      .mockResolvedValueOnce(Response.json({ ...preview, control_slots: -1 }));
    const api = makeEosApi(makeTransport({ baseUrl: BASE, fetch }));
    expect(await Effect.runPromise(api.workload())).toEqual(preview);
    expect(fetch).toHaveBeenCalledWith(
      BASE + "v1/energy-management/workload",
      expect.objectContaining({ method: "GET", cache: "no-store" }),
    );
    expect((await failure(api.workload()))._tag).toBe("DecodeError");
    expect((await failure(api.workload()))._tag).toBe("DecodeError");
  });

  it("allows planning beyond the ordinary read deadline", async () => {
    const { api, sent } = fake(
      () => new Promise((resolve) => setTimeout(() => resolve(answer("plan")), 1100)),
    );
    const body = { soc: { bat1: 40 }, changed_devices: ["bat1"] };
    const plan = await Effect.runPromise(api.run(body));
    expect(plan.id).toBe("plan-ohmrakel42@2026-09-16T08:20:30.123456Z");
    expect(sent[0]?.url).toBe(`${BASE}v1/energy-management/run`);
    expect(sent[0]?.method).toBe("POST");
    expect(JSON.parse(sent[0]!.body!)).toEqual(body);
  });

  it("updates the forecasts and accepts the empty answer", async () => {
    const { api, sent } = fake("updateAll", "updateAll");
    await expect(Effect.runPromise(api.update())).resolves.toBeUndefined();
    await Effect.runPromise(api.update("PVForecastAkkudoktor", { forceUpdate: true }));
    expect(sent[0]?.url).toBe(`${BASE}v1/prediction/update`);
    expect(sent[1]?.url).toBe(`${BASE}v1/prediction/update/PVForecastAkkudoktor?force_update=true`);
  });

  it("reaches every documented endpoint with the recorded answers", async () => {
    const { api, sent } = fake(
      "configDefault",
      "solution",
      "ohmrakel42",
      "thermalEmpty",
      "statusPower",
      "measurementKeys",
      "backups",
      "cache",
      "database",
      "restart",
      "cache",
      "database",
      "absences",
      "absenceAdded",
      "absenceDeleted",
      "back",
      "configDefault",
      "configDefault",
    );
    await Effect.runPromise(api.config());
    await Effect.runPromise(api.solution());
    await Effect.runPromise(api.ohmrakel42());
    await Effect.runPromise(api.thermal());
    await Effect.runPromise(api.status("bat1"));
    await Effect.runPromise(api.measurementKeys());
    await Effect.runPromise(api.backups());
    await Effect.runPromise(api.cache());
    await Effect.runPromise(api.database());
    await Effect.runPromise(api.restart());
    await Effect.runPromise(api.clearExpired());
    await Effect.runPromise(api.saveDatabase());
    await Effect.runPromise(api.absences());
    await Effect.runPromise(
      api.addAbsence({ start: "2026-09-16T12:00:00+02:00", end: "2026-09-16T18:00:00+02:00" }),
    );
    await Effect.runPromise(api.deleteAbsence("trip1"));
    await Effect.runPromise(api.back());
    await Effect.runPromise(api.saveConfig());
    await Effect.runPromise(api.resetConfig());
    expect(sent.map((request) => `${request.method} ${request.url.slice(BASE.length)}`)).toEqual([
      "GET v1/config",
      "GET v1/energy-management/optimization/solution",
      "GET v1/energy-management/optimization/solution/OHMRAKEL42",
      "GET v1/energy-management/thermal-plan",
      "GET v1/resource/status?resource_id=bat1",
      "GET v1/measurement/keys",
      "GET v1/config/backup",
      "GET v1/admin/cache",
      "GET v1/admin/database/stats",
      "POST v1/admin/server/restart",
      "POST v1/admin/cache/clear-expired",
      "POST v1/admin/database/save",
      "GET v1/thermal/absences",
      "POST v1/thermal/absences",
      "DELETE v1/thermal/absences/trip1",
      "POST v1/thermal/absences/back",
      "PUT v1/config/file",
      "POST v1/config/reset",
    ]);
  });

  it("reports the future capabilities as missing", async () => {
    const { api, sent } = fake();
    expect(await Effect.runPromise(api.capabilities())).toEqual({
      skipToday: false,
      startNow: false,
    });
    expect(sent).toHaveLength(0);
  });
});

describe("errors", () => {
  it("turns the missing plan into a 404 problem", async () => {
    const { api } = fake("planMissing");
    const error = await failure(api.plan());
    expect(error._tag).toBe("ProblemError");
    expect(error.status).toBe(404);
    expect(isNotFound(error)).toBe(true);
    if (error._tag === "ProblemError") {
      expect(error.title).toBe("Optimization plan retrieval failed");
      expect(error.message).toContain("Can not get the optimization plan.");
      expect(error.instance).toBe("/v1/energy-management/plan");
    }
  });

  it("keeps the reason of a failed run", async () => {
    const { api } = fake("runFailed");
    const error = await failure(api.run({}));
    expect(error._tag).toBe("ProblemError");
    expect(error.status).toBe(422);
    expect(error.message).toMatch(/^Missing or invalid PV within the control horizon/);
  });

  it("turns a validation problem into a ValidationError", async () => {
    const { api } = fake("validation");
    const error = await failure(api.prediction("x"));
    expect(error._tag).toBe("ValidationError");
    expect(error.status).toBe(422);
    expect(error.message).toBe("Request validation failed.");
  });

  it("reads the FastAPI validation list", async () => {
    const { api } = fake(
      new Response(
        JSON.stringify({
          detail: [{ loc: ["query", "key"], msg: "Field required", type: "missing" }],
        }),
        { status: 422, headers: { "content-type": "application/json" } },
      ),
    );
    const error = await failure(api.prediction("x"));
    expect(error._tag).toBe("ValidationError");
    if (error._tag === "ValidationError") {
      expect(error.issues).toEqual([
        { loc: ["query", "key"], msg: "Field required", type: "missing" },
      ]);
      expect(error.message).toBe("query.key: Field required");
    }
  });

  it.each([
    [{ detail: [{}], title: "Bad charge" }, "ProblemError", "Bad charge"],
    [{ detail: [], title: "Try another forecast" }, "ProblemError", "Try another forecast"],
    [{ detail: [{ msg: "Missing rate", type: "missing" }] }, "ValidationError", "Missing rate"],
    [{ detail: " ", title: " Bad interval " }, "ProblemError", "Bad interval"],
    [
      { type: "/problems/validation", errors: [{ msg: "Missing battery" }] },
      "ValidationError",
      "Missing battery",
    ],
    [
      { type: "/problems/validation", errors: [{}] },
      "ValidationError",
      "Request validation failed.",
    ],
    [{ detail: "" }, "HttpError", "HTTP 422"],
    [{ detail: [null, 8, [], { msg: "  " }] }, "HttpError", "HTTP 422"],
  ] as const)("uses a meaningful message for %j", async (body, tag, message) => {
    const { api } = fake(Response.json(body, { status: 422 }));
    expect(await failure(api.plan())).toMatchObject({
      _tag: tag,
      message,
      status: 422,
      method: "GET",
    });
  });

  it("retains useful issues among malformed entries and keeps numeric locations", async () => {
    const { api } = fake(
      Response.json(
        {
          detail: [
            null,
            [],
            { msg: 14 },
            { msg: "" },
            { loc: [" body ", 0, false, " "], msg: "Invalid power" },
            { msg: "Missing rate" },
          ],
        },
        { status: 422 },
      ),
    );
    expect(await failure(api.plan())).toMatchObject({
      _tag: "ValidationError",
      issues: [
        { loc: ["body", 0], msg: "Invalid power" },
        { loc: [], msg: "Missing rate" },
      ],
      message: "body.0: Invalid power",
    });
  });

  it("keeps a native validation problem's detail and usable field errors together", async () => {
    const { api } = fake(
      Response.json(
        {
          type: "/problems/validation",
          title: "Invalid battery",
          detail: "Check the limits",
          errors: [null, { loc: ["soc"], msg: "Too high" }],
        },
        { status: 422 },
      ),
    );
    expect(await failure(api.plan())).toMatchObject({
      _tag: "ValidationError",
      title: "Invalid battery",
      message: "Check the limits",
      issues: [{ loc: ["soc"], msg: "Too high" }],
    });
  });

  it("limits diagnostics for non-JSON answers and shows the HTTP status", async () => {
    const { api } = fake(new Response("x".repeat(800), { status: 500 }));
    expect(await failure(api.plan())).toMatchObject({
      _tag: "HttpError",
      body: "x".repeat(500),
      message: "HTTP 500",
    });
  });

  it("maps the recorded 500, 503 and 404 problems", async () => {
    const { api } = fake("logsFailed", "optimizeUnavailable", "updateUnknown", "absenceUnknown");
    const internal = await failure(api.logs(10));
    expect(internal).toMatchObject({ _tag: "ProblemError", status: 500 });
    const unavailable = await failure(api.run({}));
    expect(unavailable).toMatchObject({ _tag: "ProblemError", status: 503 });
    expect(isUnreachable(unavailable)).toBe(false);
    const provider = await failure(api.update("NoSuchProvider"));
    expect(provider).toMatchObject({
      status: 404,
      message: "Provider 'NoSuchProvider' not found.",
    });
    const absence = await failure(api.deleteAbsence("nothing"));
    expect(absence).toMatchObject({ status: 404, message: "Unknown absence" });
  });

  it("treats a proxy page as an HttpError and as unreachable", async () => {
    const { api } = fake(
      new Response("<html>502 Bad Gateway</html>", {
        status: 502,
        statusText: "Bad Gateway",
        headers: { "content-type": "text/html" },
      }),
    );
    const error = await failure(api.health());
    expect(error._tag).toBe("HttpError");
    expect(error.status).toBe(502);
    expect(error.message).toBe("HTTP 502 Bad Gateway");
    expect(isUnreachable(error)).toBe(true);
  });

  it("reports a failed connection as a NetworkError with status 0", async () => {
    const { api } = fake(() => Promise.reject(new TypeError("Failed to fetch")));
    const error = await failure(api.health());
    expect(error._tag).toBe("NetworkError");
    expect(error.status).toBe(0);
    expect(error.message).toBe("Failed to fetch");
    expect(isUnreachable(error)).toBe(true);
  });

  it("allows a queued write to finish beyond the read timeout", async () => {
    const transport = makeTransport({
      baseUrl: BASE,
      timeoutMs: 1,
      fetch: async (_url, init) => {
        await new Promise((resolve) => setTimeout(resolve, 20));
        expect(init.signal?.aborted).toBe(false);
        return answer("configDefault");
      },
    });
    await Effect.runPromise(makeEosApi(transport).saveConfig());
  });

  it("bounds a stalled save even when the connection stays open", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      const transport = makeTransport({
        fetch: (_url, init) =>
          new Promise((_resolve, reject) => {
            init.signal!.addEventListener("abort", () => reject(new DOMException("aborted")));
          }),
      });
      const result = failure(makeEosApi(transport).saveConfig());
      await vi.advanceTimersByTimeAsync(600_000);
      expect((await result).message).toBe("No answer within 600000 ms");
    } finally {
      vi.useRealTimers();
    }
  });

  it("times out ordinary reads", async () => {
    const sent: AbortSignal[] = [];
    const transport = makeTransport({
      baseUrl: BASE,
      timeoutMs: 20,
      fetch: (_url, init) =>
        new Promise((_resolve, reject) => {
          sent.push(init.signal!);
          init.signal!.addEventListener("abort", () => reject(new DOMException("aborted")));
        }),
    });
    const error = await failure(makeEosApi(transport).health());
    expect(error._tag).toBe("NetworkError");
    expect(error.message).toBe("No answer within 20 ms");
    expect(sent[0]?.aborted).toBe(true);
  });

  it("aborts the request when the effect is interrupted", async () => {
    const signals: AbortSignal[] = [];
    const transport = makeTransport({
      baseUrl: BASE,
      timeoutMs: 0,
      fetch: (_url, init) =>
        new Promise((_resolve, reject) => {
          signals.push(init.signal!);
          init.signal!.addEventListener("abort", () => reject(new DOMException("aborted")));
        }),
    });
    const exit = await Effect.runPromiseExit(
      makeEosApi(transport).health().pipe(Effect.timeout("10 millis")),
    );
    expect(Exit.isFailure(exit)).toBe(true);
    expect(signals[0]?.aborted).toBe(true);
  });

  it("fails with a DecodeError when a successful answer is no JSON", async () => {
    const { api } = fake(
      new Response("<!doctype html><title>docs</title>", {
        status: 200,
        headers: { "content-type": "text/html" },
      }),
    );
    const error = await failure(api.config());
    expect(error._tag).toBe("DecodeError");
    expect(error.status).toBe(200);
    expect(error.message).toContain("no JSON");
  });

  it("fails with a DecodeError when the answer does not match the schema", async () => {
    const { api } = fake(
      new Response(JSON.stringify({ id: "p", generated_at: "x", instructions: [] }), {
        status: 200,
      }),
    );
    const error = await failure(api.plan());
    expect(error._tag).toBe("DecodeError");
    expect(error.message).toContain("Unexpected answer of GET v1/energy-management/plan");
    expect(error.message).toContain("generated_at");
  });
});

describe("service and layer", () => {
  it("provides the API as an Effect service", async () => {
    const program = Effect.gen(function* () {
      const eos = yield* EosApi;
      const health = yield* eos.health();
      const plan = yield* eos
        .plan()
        .pipe(
          Effect.catchTag("ProblemError", (error) =>
            isNotFound(error) ? Effect.succeed(null) : Effect.fail(error),
          ),
        );
      return { version: health.version, plan };
    });
    const queue: Name[] = ["health", "planMissing"];
    const result = await Effect.runPromise(
      program.pipe(
        Effect.provide(
          layer({ baseUrl: BASE, fetch: async () => answer(queue.shift() ?? "health") }),
        ),
      ),
    );
    expect(result).toEqual({ version: "0.4.0rc7.dev2612111285354784", plan: null });
  });
});

it("renders native plant metrics independently of server wording", () => {
  const metric = { ...plantMetric, label: "renamed" };
  expect(diagnosticLabel(metric, "de")).toBe("15 min voraus (10 Paare)");
  expect(diagnosticLabel(metric, "en")).toBe("15 min ahead (10 pairs)");
  expect(diagnosticLabel({ ...metric, code: "new" }, "de")).toBe("renamed");
});

describe("answers of the newer server", () => {
  const json = (body: string, status = 200, headers = {}) =>
    new Response(body, { status, headers: { "content-type": "application/json", ...headers } });
  const read = (file: string, label: string) => {
    const { body, status, contentType } = golden(file).get(label)!;
    return new Response(body, { status, headers: { "content-type": contentType } });
  };

  it("sends the tag of a value it read and tells a value that changed meanwhile", async () => {
    const { api, sent } = fake(
      json("48.1", 200, { etag: '"tag"' }),
      read("c/conditional", "changed meanwhile"),
      json("{}"),
    );
    const { value, etag } = await Effect.runPromise(api.configValue("general/latitude"));
    expect([value, etag]).toEqual([48.1, '"tag"']);
    expect(isStale(await failure(api.setConfig("general/latitude", 48.2, etag)))).toBe(true);
    await Effect.runPromise(api.setConfig("general/latitude", 48.2, null));
    expect(sent.map(({ headers }) => headers["If-Match"])).toEqual([undefined, '"tag"', undefined]);
  });

  it("names the settings it has seen when it writes over them", async () => {
    const answers = ["one-1", "one-2", null, "two-1"].map(
      (tag) => new Response("{}", { headers: tag ? { "x-wattwerk-settings": tag } : {} }),
    );
    const refusal = JSON.stringify({
      type: "about:blank",
      title: "Settings changed meanwhile",
      status: 412,
      detail: "Read them again",
      instance: "/v1/config/file",
    });
    const type = "application/problem+json";
    answers.push(new Response(refusal, { status: 412, headers: { "content-type": type } }));
    const sent: (string | undefined)[] = [];
    const fetch = async (_url: string, { headers }: RequestInit) => {
      sent.push((headers as Record<string, string>)["X-Wattwerk-Settings"]);
      return answers[sent.length - 1]!;
    };
    const api = makeEosApi(makeTransport({ fetch }));
    const shown = await Effect.runPromise(api.config());
    const first = await Effect.runPromise(api.setConfig("general/latitude", 1, null, shown));
    const untold = await Effect.runPromise(api.saveConfig(first));
    const restarted = await Effect.runPromise(api.saveConfig(untold));
    expect(isOutdated(await failure(api.saveConfig(first)))).toBe(true);
    expect(sent).toEqual([undefined, "one-1", "one-2", undefined, "one-2"]);
    expect(sameSettings(shown, shown)).toBe(true);
    expect(sameSettings(shown, first)).toBe(false);
    // Without a tag, or after a restart of the server, nobody knows.
    expect(sameSettings(first, untold)).toBe(null);
    expect(sameSettings(first, restarted)).toBe(null);
  });

  it("reads readiness, overview, reports and the home location", async () => {
    const { api, sent } = fake(
      read("c/readiness", "first start"),
      read("d/overview", "nothing stored"),
      read("d/overview", "measured"),
      read("a/reports", "list"),
      json('{\n  "report_id": "r",  "at": 9007199254740993\n}'),
      read("a/location", "location"),
      read("a/location_no_access", "location"),
      json('{"title":"Failed","status":500,"report_id":"r-1"}', 500),
    );
    const readiness = await Effect.runPromise(api.readiness());
    expect(readiness.ready).toBe(false);
    expect(readiness.areas.location?.length).toBeGreaterThan(0);
    expect((await Effect.runPromise(api.predictionOverview())).days).toEqual([]);
    const overview = await Effect.runPromise(api.predictionOverview());
    expect(overview.days.some(({ pv }) => pv && pv.samples > 0)).toBe(true);
    const [newest] = await Effect.runPromise(api.failureReports());
    // As sent, so that a download has every digit.
    const text = '{\n  "report_id": "r",  "at": 9007199254740993\n}';
    expect(await Effect.runPromise(api.failureReport(newest!.report_id))).toBe(text);
    expect(sent.at(-1)?.url).toBe(`${BASE}v1/energy-management/reports/${newest!.report_id}`);
    expect(await Effect.runPromise(api.homeLocation())).toEqual({
      latitude: 48.137,
      longitude: 11.575,
    });
    expect(await failure(api.homeLocation())).toMatchObject({ status: 503 });
    expect(await failure(api.run({}))).toMatchObject({ reportId: "r-1" });
  });

  it("reads the entities of Home Assistant and tells an older server apart", async () => {
    const entity = {
      entity_id: "sensor.pv",
      name: "Solar",
      area: null,
      device: null,
      integration: null,
      unit: "W",
      device_class: "power",
      state_class: "measurement",
      state: "2140",
      changed: "2026-09-16T10:00:00.5+00:00",
    };
    // Without the WebSocket of Home Assistant.
    const plain = { entities: [entity], energy: null, country: null, currency: null };
    const source = { type: "solar", stat_energy_from: "sensor.pv_energy" };
    const full = {
      entities: [],
      energy: { energy_sources: [source], device_consumption: [] },
      country: "DE",
      currency: "EUR",
    };
    const { api, sent } = fake(
      json(JSON.stringify(plain)),
      json(JSON.stringify(full)),
      json('{"title":"Home Assistant entities unavailable","status":502}', 502),
      json('{"title":"Not Found","status":404}', 404),
      json(JSON.stringify({ ...plain, entities: [{ ...entity, state: 2140 }] })),
    );
    expect(await Effect.runPromise(api.homeAssistantHome())).toEqual(plain);
    expect(await Effect.runPromise(api.homeAssistantHome())).toEqual(full);
    expect(sent[0]?.url).toBe(`${BASE}v1/homeassistant/home`);
    const errors = [];
    for (let i = 0; i < 3; i++) errors.push(await failure(api.homeAssistantHome()));
    expect(errors.map(isNotFound)).toEqual([false, true, false]);
    expect(errors.map(({ _tag }) => _tag)).toEqual(["ProblemError", "ProblemError", "DecodeError"]);
  });
});
