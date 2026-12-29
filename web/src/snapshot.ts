/** Assemble one dashboard view without publishing intermediate requests. */
import { Effect, Result } from "effect";
import type {
  ApiError,
  Config,
  EosApiShape,
  Health,
  Ohmrakel42Solution,
  Plan,
  Series,
  Solution,
} from "@/api";
import type { Runtime } from "@/api/runtime";
import { requests } from "@/domain";
import { surfaceKeys, surfaceHours } from "@/domain/weather";
import { measurementAgeSeconds } from "@/domain/measured";
import { chartHistorySeconds } from "@/domain/requests";

/** Whether the server published nothing between the two answers. */
const sameMoment = (before: Runtime | null, after: Runtime | null) =>
  before?.revision === after?.revision && before?.started_at === after?.started_at;

/** Missing means a confirmed 404. Unavailable means the read failed. */
type ReadingState = "current" | "missing" | "retained" | "unavailable";
type Source =
  | "solution"
  | "thermal"
  | "report"
  | "measurementKeys"
  | "predictionKeys"
  | "capabilities"
  | "status"
  | "measurements"
  | "predictions";
interface ReadingFreshness {
  failures: { source: Source; key?: string; kind: ApiError["_tag"]; status: number }[];
  measurements: Record<string, ReadingState>;
  predictions: Record<string, ReadingState>;
}

/** Each refresh attempt and configuration starts with independent reading state. */
export function createReadingFreshness(): ReadingFreshness {
  return { measurements: {}, predictions: {}, failures: [] };
}

interface Previous {
  config: Config | null;
  plan: Plan | null;
  health: Health | null;
  predictions: Record<string, Series>;
  measurements: Record<string, Series>;
  runtime: Runtime | null;
  offline: boolean;
  loadError: string | null;
  lastFull: number;
  now: number;
}

function needsFullRefresh(
  previous: Previous,
  runtime: Runtime | null,
  health: Health,
  plan: Plan | null,
) {
  if (!runtime || !previous.config || previous.offline || previous.loadError) return true;
  return (
    !sameMoment(runtime, previous.runtime) ||
    previous.now - previous.lastFull >= 5 * 60_000 ||
    health["energy-management"]?.last_run_datetime !==
      previous.health?.["energy-management"]?.last_run_datetime ||
    plan?.id !== previous.plan?.id ||
    plan?.generated_at !== previous.plan?.generated_at
  );
}

// Each object has its own generation timestamp. The report links the run by ID.
function matchesReport(
  report: Ohmrakel42Solution | null,
  plan: Plan | null,
  solution: Solution | null,
) {
  if (!report) return true;
  if (report.energy_management_plan_id && report.energy_management_plan_id !== plan?.id)
    return false;
  return (
    !solution || !report.optimization_solution_id || report.optimization_solution_id === solution.id
  );
}

const nullable = <A>(effect: Effect.Effect<A, ApiError>) =>
  effect.pipe(Effect.catch((e) => (e.status === 404 ? Effect.succeed(null) : Effect.fail(e))));

function readingRequests(freshness: ReadingFreshness) {
  // Record the failed input without keeping response bodies or request URLs.
  const failed = (source: Source, error: ApiError, key?: string) => {
    freshness.failures.push({
      source,
      kind: error._tag,
      status: error.status,
      ...(key !== undefined ? { key } : {}),
    });
  };
  const optional = <A>(source: Source, effect: Effect.Effect<A, ApiError>, missing = false) =>
    effect.pipe(
      Effect.catch((e) => {
        if (!missing || e.status !== 404) failed(source, e);
        return Effect.succeed(null);
      }),
    );
  const many = <A>(
    source: "status" | "measurements" | "predictions",
    keys: readonly string[],
    make: (id: string) => Effect.Effect<A, ApiError>,
    prior?: Readonly<Record<string, A>>,
  ) =>
    Effect.forEach(
      keys,
      (id) =>
        nullable(make(id)).pipe(
          Effect.map((value) => {
            if (source !== "status") freshness[source][id] = value === null ? "missing" : "current";
            return value;
          }),
          Effect.catch((error) => {
            failed(source, error, id);
            if (source !== "status")
              freshness[source][id] = prior?.[id] === undefined ? "unavailable" : "retained";
            return Effect.succeed(prior?.[id] ?? null);
          }),
          Effect.map((value) => [id, value] as const),
        ),
      { concurrency: 3 },
    ).pipe(
      Effect.map(
        (pairs) =>
          Object.fromEntries(pairs.filter((pair) => pair[1] !== null)) as Record<string, A>,
      ),
    );

  return { optional, many };
}

function readDetails(
  api: EosApiShape,
  previous: Previous,
  before: Runtime | null,
  plan: Plan | null,
) {
  return Effect.gen(function* () {
    const freshness = createReadingFreshness();
    const { optional, many } = readingRequests(freshness);
    const [cfg, sol, heat, detail, mk, pk, actions] = yield* Effect.all(
      [
        api.config(),
        optional("solution", api.solution(), true),
        optional("thermal", api.thermal(), true),
        plan
          ? optional(
              "report",
              api
                .ohmrakel42()
                .pipe(
                  Effect.catch((e) => (e.status === 409 ? Effect.succeed(null) : Effect.fail(e))),
                ),
              true,
            )
          : Effect.succeed(null),
        optional("measurementKeys", api.measurementKeys()),
        optional("predictionKeys", api.predictionKeys()),
        optional("capabilities", api.capabilities()),
      ],
      { concurrency: 3 },
    );
    const unchanged =
      before !== null &&
      before.started_at === previous.runtime?.started_at &&
      JSON.stringify(cfg) === JSON.stringify(previous.config);
    function readSeries(
      source: "measurements" | "predictions",
      keys: readonly string[] | null,
      ids: readonly string[],
      read: (id: string) => Effect.Effect<Series, ApiError>,
    ) {
      const prior = unchanged ? previous[source] : undefined;
      if (keys === null && prior) {
        for (const id of Object.keys(prior)) freshness[source][id] = "retained";
        return Effect.succeed(prior);
      }
      return many(source, ids, read, prior);
    }
    const selected = requests(cfg, mk ?? [], pk ?? []);
    const chartSeconds = chartHistorySeconds(cfg.prediction?.historic_hours);
    const age = measurementAgeSeconds(cfg);
    const since = (seconds: number) =>
      new Date(
        Math.max(Date.parse("0001-01-01T00:00:00Z"), previous.now - seconds * 1000),
      ).toISOString();
    // Without an explicit lower bound the native service starts at the planning slot.
    const weatherStart = since(surfaceHours * 3600);
    const chartStart = since(chartSeconds);
    const chargeStart = since(Math.max(chartSeconds, age));
    const [status, meters, forecasts] = yield* Effect.all(
      [
        many("status", selected.statuses, (id) => api.status(id)),
        readSeries("measurements", mk, selected.measurements, (id) =>
          api.measurement(id, selected.chargeKeys.has(id) ? chargeStart : chartStart),
        ),
        readSeries("predictions", pk, selected.predictions, (id) =>
          surfaceKeys.includes(id) ? api.prediction(id, weatherStart) : api.prediction(id),
        ),
      ],
      { concurrency: 2 },
    );

    const consistent = matchesReport(detail, plan, sol);
    return {
      sameConfig: unchanged,
      consistent,
      cfg,
      sol: consistent ? sol : null,
      heat: consistent ? heat : null,
      detail: consistent ? detail : null,
      status,
      meters,
      forecasts,
      freshness,
      actions,
    };
  });
}

function readSnapshot(api: EosApiShape, previous: Previous, force: boolean) {
  return Effect.gen(function* () {
    // Only a missing runtime endpoint permits an unversioned read.
    const before = yield* nullable(api.runtime());
    const [health, plan] = yield* Effect.all([api.health(), nullable(api.plan())], {
      concurrency: 2,
    });
    const full = force || needsFullRefresh(previous, before, health, plan);
    const details = full ? yield* readDetails(api, previous, before, plan) : null;
    const after = full && before ? yield* nullable(api.runtime()) : before;
    return { health, plan, before, after, details };
  });
}

/**
 * Read the settings together with what the server says about them, both of one moment. The state
 * is null for a server without `GET /v1/runtime`. Null if the server published something during
 * every attempt; the last answer may still name a change that waits.
 */
export function readSettings(api: Pick<EosApiShape, "runtime" | "config">) {
  return Effect.gen(function* () {
    let latest: { config: Config; state: Runtime | null } | null = null;
    for (let attempt = 0; attempt < 3; attempt++) {
      const before = yield* nullable(api.runtime());
      const config = yield* api.config();
      const state = before && (yield* nullable(api.runtime()));
      latest = sameMoment(before, state) ? { config, state } : null;
      if (latest && !state?.settings_pending) break;
    }
    return latest;
  });
}
export type Snapshot = Effect.Success<ReturnType<typeof readSnapshot>>;

/** Discard a crossed publication. Retry once with a fresh configuration. */
export async function loadSnapshot(
  api: EosApiShape,
  previous: Previous,
  force: boolean,
  signal: AbortSignal,
) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const result = await Effect.runPromise(Effect.result(readSnapshot(api, previous, force)), {
      signal,
    });
    if (Result.isFailure(result) || signal.aborted) return result;
    const { before, after } = result.success;
    if (sameMoment(before, after)) return result;
    if (!after) return null;
    force = true;
  }
  return null;
}
