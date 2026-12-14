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
    runtime.revision !== previous.runtime?.revision ||
    runtime.started_at !== previous.runtime?.started_at ||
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

/** Discard a crossed publication. Retry once with a fresh configuration. */
export async function loadSnapshot(
  api: EosApiShape,
  previous: Previous,
  force: boolean,
  signal: AbortSignal,
) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const freshness = createReadingFreshness();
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
    const nullable = <A>(effect: Effect.Effect<A, ApiError>) =>
      effect.pipe(Effect.catch((e) => (e.status === 404 ? Effect.succeed(null) : Effect.fail(e))));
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
              if (source !== "status")
                freshness[source][id] = value === null ? "missing" : "current";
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
    const fetch = Effect.gen(function* () {
      // A missing endpoint permits a fresh read without retaining old series.
      // A transient failure cannot establish the publication identity.
      const runtimeRead = () => nullable(api.runtime());
      const before = yield* runtimeRead();
      const [h, p] = yield* Effect.all([api.health(), nullable(api.plan())], { concurrency: 2 });
      if (!force && !needsFullRefresh(previous, before, h, p))
        return {
          h,
          p,
          before,
          after: before,
          partial: false,
          sameConfig: true,
          consistent: true,
          details: null,
        };
      const [cfg, sol, heat, detail, mk, pk, actions] = yield* Effect.all(
        [
          api.config(),
          optional("solution", api.solution(), true),
          optional("thermal", api.thermal(), true),
          p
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
      if (unchanged) {
        if (!mk)
          for (const id of Object.keys(previous.measurements))
            freshness.measurements[id] = "retained";
        if (!pk)
          for (const id of Object.keys(previous.predictions))
            freshness.predictions[id] = "retained";
      }
      const selected = requests(cfg, mk ?? [], pk ?? []);
      const history = cfg.prediction?.historic_hours ?? 24;
      const since = new Date(previous.now - (Math.max(1, history) + 1) * 3600000).toISOString();
      const [status, meters, forecasts] = yield* Effect.all(
        [
          many("status", selected.statuses, (id) => api.status(id)),
          mk === null && unchanged
            ? Effect.succeed(previous.measurements)
            : many(
                "measurements",
                selected.measurements,
                (id) => api.measurement(id, since),
                unchanged ? previous.measurements : undefined,
              ),
          pk === null && unchanged
            ? Effect.succeed(previous.predictions)
            : many(
                "predictions",
                selected.predictions,
                (id) => api.prediction(id),
                unchanged ? previous.predictions : undefined,
              ),
        ],
        { concurrency: 2 },
      );
      const after = before ? yield* runtimeRead() : null;
      const consistent = matchesReport(detail, p, sol);
      return {
        consistent,
        partial: freshness.failures.length > 0,
        sameConfig: unchanged,
        h,
        p,
        before,
        after,
        details: {
          cfg,
          sol: consistent ? sol : null,
          heat: consistent ? heat : null,
          detail: consistent ? detail : null,
          status,
          meters,
          forecasts,
          freshness,
          actions,
        },
      };
    });
    const result = await Effect.runPromise(Effect.result(fetch), { signal });
    if (Result.isFailure(result) || signal.aborted) return result;
    const { before, after } = result.success;
    if (!before || (before.revision === after?.revision && before.started_at === after.started_at))
      return result;
    if (!after) return null;
    force = true;
  }
  return null;
}
