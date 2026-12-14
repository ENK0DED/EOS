/** Shared EOS snapshot, page refresh lifecycle and serialization of writes. */
import { Effect, Result } from "effect";
import { computed, inject, onScopeDispose, provide, shallowRef, type InjectionKey } from "vue";
import { useI18n } from "vue-i18n";
import { useDocumentVisibility, useIntervalFn } from "@vueuse/core";
import {
  api,
  isUnreachable,
  type ApiError,
  type Capabilities,
  type Config,
  type Health,
  type Ohmrakel42Solution,
  type Plan,
  type Solution,
  type Thermal,
  type Series,
  type Status,
} from "@/api";
import type { Runtime } from "@/api/runtime";
import { deriveHome, predictionKeys, requests } from "@/domain";

const key: InjectionKey<ReturnType<typeof createHome>> = Symbol("home");

/** Access the home provided by the application root. */
export function useHome() {
  const home = inject(key);
  if (!home) throw new Error("Missing home provider");
  return home;
}

/** Provide a snapshot and refresh while this tab is visible. */
export function provideHome() {
  const { t } = useI18n();
  const home = createHome(t);
  provide(key, home);
  const visibility = useDocumentVisibility();
  const poll = () => {
    if (visibility.value === "visible" && !home.busy.value) void home.refresh(false);
  };
  useIntervalFn(poll, 30000);
  useIntervalFn(() => {
    if (
      visibility.value === "visible" &&
      (home.busy.value || home.pendingRun.value || home.runtime.value?.running)
    )
      void home.checkRuntime();
  }, 5000);
  const shown = () => {
    if (visibility.value === "visible" && !home.busy.value) void home.refresh();
  };
  document.addEventListener("visibilitychange", shown);
  onScopeDispose(() => {
    document.removeEventListener("visibilitychange", shown);
    home.dispose();
  });
  void home.refresh();
  return home;
}

/** Create a home store independent of the Vue lifecycle. Dispose it to cancel pending reads. */
export function createHome(t: (key: string) => string) {
  const capabilities = shallowRef<Capabilities | null>(null);
  const config = shallowRef<Config | null>(null);
  const health = shallowRef<Health | null>(null);
  const plan = shallowRef<Plan | null>(null);
  const solution = shallowRef<Solution | null>(null);
  const thermal = shallowRef<Thermal | null>(null);
  const report = shallowRef<Ohmrakel42Solution | null>(null);
  const statuses = shallowRef<Record<string, Status>>({});
  const measurements = shallowRef<Record<string, Series>>({});
  const predictions = shallowRef<Record<string, Series>>({});
  const now = shallowRef(Date.now());
  const loading = shallowRef(true);
  const offline = shallowRef(false);
  const busy = shallowRef<string | null>(null);
  const unsaved = shallowRef(false);
  const error = shallowRef<string | null>(null);
  const loadError = shallowRef<string | null>(null);
  const incomplete = shallowRef(false);
  const lastCharts = shallowRef<number | null>(null);
  const runtime = shallowRef<Runtime | null>(null);
  const storageKey = "wattwerk-pending-run:" + globalThis.location?.pathname;
  const pendingRun = shallowRef<string | null>(null);
  try {
    pendingRun.value = globalThis.sessionStorage?.getItem(storageKey) ?? null;
  } catch {
    /* Storage can be disabled. */
  }
  function remember(id: string | null) {
    pendingRun.value = id;
    try {
      if (id) globalThis.sessionStorage?.setItem(storageKey, id);
      else globalThis.sessionStorage?.removeItem(storageKey);
    } catch {
      /* Keep the in-memory receipt. */
    }
  }
  async function checkRuntime() {
    try {
      runtime.value = await read(api.runtime());
      const key = pendingRun.value;
      if (key && !busy.value) {
        const receipt = await read(api.operation(key));
        if (
          pendingRun.value === key &&
          (receipt.state === "completed" || receipt.state === "failed")
        ) {
          remember(null);
          error.value = receipt.state === "failed" ? t("ui.runFailed") : null;
          await refresh();
        }
      }
    } catch {
      /* An uncertain write must not be automatically repeated. */
    }
  }
  const timezone = computed(() => config.value?.general?.timezone || "UTC");
  const model = computed(() =>
    deriveHome({
      config: config.value,
      plan: plan.value,
      solution: solution.value,
      thermal: thermal.value,
      report: report.value,
      now: now.value,
      statuses: statuses.value,
      measurements: measurements.value,
      predictions: predictions.value,
    }),
  );
  // EOS exposes enabled providers and forecast series separately. A plan may
  // still contain an older prediction after a provider stops supplying data.
  const missingProviders = computed(() => {
    const cfg = config.value;
    if (!cfg) return [];
    const streams = [
      [cfg.pvforecast, predictionKeys.solar],
      [cfg.load, predictionKeys.load],
      [cfg.elecprice, predictionKeys.price],
      [cfg.feedintariff, predictionKeys.tariff],
      [cfg.weather, predictionKeys.weather],
      [cfg.elecfee, predictionKeys.fees],
    ] as const;
    return streams.flatMap(([section, keys]) => {
      const provider = section?.provider;
      const available = keys.some((key) =>
        Object.values(predictions.value[key]?.data ?? {}).some(
          (n) => typeof n === "number" && Number.isFinite(n),
        ),
      );
      return provider && !available ? [provider] : [];
    });
  });
  const expired = computed(
    () => !!plan.value?.valid_until && Date.parse(plan.value.valid_until) <= now.value,
  );
  let request: AbortController | undefined;
  let lastFull = 0;
  const lifetime = new AbortController();
  const describe = (e: ApiError) =>
    isUnreachable(e) ? t("ui.offline") : e._tag === "DecodeError" ? t("ui.failed") : e.message;
  async function read<A>(effect: Effect.Effect<A, ApiError>): Promise<A> {
    const result = await Effect.runPromise(Effect.result(effect), { signal: lifetime.signal });
    if (Result.isFailure(result)) throw result.failure;
    return result.success;
  }

  function applyConfig(next: Config, dirty: boolean) {
    config.value = next;
    unsaved.value = dirty;
    lastFull = 0;
  }
  async function execute<A>(
    effect: Effect.Effect<A, ApiError>,
    action: string,
  ): Promise<A | undefined> {
    if (busy.value || lifetime.signal.aborted) return;
    busy.value = action;
    error.value = null;
    request?.abort();
    try {
      const result = await Effect.runPromise(Effect.result(effect), { signal: lifetime.signal });
      if (Result.isSuccess(result)) return result.success;
      error.value = describe(result.failure);
    } catch {
      if (!lifetime.signal.aborted) error.value = t("ui.failed");
    } finally {
      busy.value = null;
    }
  }
  async function tracked<A>(
    action: "run" | "forecast",
    work: (id: string) => Effect.Effect<A, ApiError>,
  ) {
    if (busy.value || pendingRun.value) return;
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    const key = Array.from(bytes, (n) => n.toString(16).padStart(2, "0")).join("");
    remember(key);
    const next = await execute(
      work(key).pipe(
        Effect.tapError((e) =>
          Effect.sync(() => {
            if (e.status >= 400 && e.status < 500 && e.status !== 409) remember(null);
          }),
        ),
      ),
      action,
    );
    if (next !== undefined) remember(null);
    else if (pendingRun.value) void checkRuntime();
    return next;
  }
  async function updateForecast(provider?: string) {
    return tracked("forecast", (operationId) =>
      api.update(provider, { forceUpdate: true, operationId }).pipe(Effect.as(true)),
    );
  }
  async function run(body: Record<string, unknown>) {
    const next = await tracked("run", (key) => api.run(body, key));
    if (!next) return false;
    plan.value = next;
    solution.value = null;
    thermal.value = null;
    report.value = null;
    await refresh();
    return true;
  }

  // A refresh publishes one snapshot. A write invalidates any older read in flight.
  let applied: Runtime | null = null;
  async function refresh(force = true, retryPublication = true): Promise<void> {
    if (lifetime.signal.aborted || busy.value || (!force && request)) return;
    request?.abort();
    const active = new AbortController();
    request = active;
    now.value = Date.now();
    let partial = false;
    const optional = <A>(effect: Effect.Effect<A, ApiError>, missing = false) =>
      effect.pipe(
        Effect.catch((e) => {
          if (!missing || e.status !== 404) partial = true;
          return Effect.succeed(null);
        }),
      );
    const nullable = <A>(effect: Effect.Effect<A, ApiError>) =>
      effect.pipe(Effect.catch((e) => (e.status === 404 ? Effect.succeed(null) : Effect.fail(e))));
    const many = <A>(
      keys: readonly string[],
      make: (id: string) => Effect.Effect<A, ApiError>,
      prior?: Readonly<Record<string, A>>,
    ) =>
      Effect.forEach(
        keys,
        (id) =>
          nullable(make(id)).pipe(
            Effect.catch(() => {
              partial = true;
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
      const runtimeRead = () => api.runtime().pipe(Effect.catch(() => Effect.succeed(null)));
      const before = yield* runtimeRead();
      const [h, p] = yield* Effect.all([api.health(), nullable(api.plan())], { concurrency: 2 });
      const full =
        force ||
        before?.revision !== applied?.revision ||
        before?.started_at !== applied?.started_at ||
        !config.value ||
        offline.value ||
        !!loadError.value ||
        now.value - lastFull >= 300000 ||
        h["energy-management"]?.last_run_datetime !==
          health.value?.["energy-management"]?.last_run_datetime ||
        p?.id !== plan.value?.id ||
        p?.generated_at !== plan.value?.generated_at;
      if (!full) return { h, p, before, after: before, details: null };
      const [cfg, sol, heat, detail, mk, pk, actions] = yield* Effect.all(
        [
          api.config(),
          optional(api.solution(), true),
          optional(api.thermal(), true),
          p
            ? optional(
                api
                  .ohmrakel42()
                  .pipe(
                    Effect.catch((e) => (e.status === 409 ? Effect.succeed(null) : Effect.fail(e))),
                  ),
                true,
              )
            : Effect.succeed(null),
          optional(api.measurementKeys()),
          optional(api.predictionKeys()),
          optional(api.capabilities()),
        ],
        { concurrency: 3 },
      );
      const unchanged = JSON.stringify(cfg) === JSON.stringify(config.value);
      const selected = requests(cfg, mk ?? [], pk ?? []);
      const history = cfg.prediction?.historic_hours ?? 24;
      const since = new Date(now.value - (Math.max(1, history) + 1) * 3600000).toISOString();
      const [status, meters, forecasts] = yield* Effect.all(
        [
          many(selected.statuses, (id) => api.status(id)),
          mk === null && unchanged
            ? Effect.succeed(measurements.value)
            : many(
                selected.measurements,
                (id) => api.measurement(id, since),
                unchanged ? measurements.value : undefined,
              ),
          pk === null && unchanged
            ? Effect.succeed(predictions.value)
            : many(
                selected.predictions,
                (id) => api.prediction(id),
                unchanged ? predictions.value : undefined,
              ),
        ],
        { concurrency: 2 },
      );
      const after = before ? yield* runtimeRead() : null;
      return {
        h,
        p,
        before,
        after,
        details: { cfg, sol, heat, detail, status, meters, forecasts, actions },
      };
    });
    try {
      const result = await Effect.runPromise(Effect.result(fetch), { signal: active.signal });
      if (active.signal.aborted) return;
      if (Result.isFailure(result)) {
        offline.value = isUnreachable(result.failure);
        loadError.value = describe(result.failure);
        return;
      }
      const { h, p, details, before, after } = result.success;
      if (
        before &&
        (before.revision !== after?.revision || before.started_at !== after.started_at)
      ) {
        // A first read can initialize the EMS slot. Retry once immediately instead of
        // leaving a new tab empty until the next polling interval.
        if (after && retryPublication) return refresh(true, false);
        incomplete.value = true;
        lastFull = 0;
        return;
      }
      runtime.value = after;
      applied = after;
      if (details) {
        const { cfg, sol, heat, detail, status, meters, forecasts, actions } = details;
        const sameConfig = JSON.stringify(config.value) === JSON.stringify(cfg);
        if (force || !sameConfig) config.value = cfg;
        // Each object has its own generation timestamp. The report links the run by ID.
        const consistent =
          !detail ||
          ((!detail.energy_management_plan_id || detail.energy_management_plan_id === p?.id) &&
            (!sol ||
              !detail.optimization_solution_id ||
              detail.optimization_solution_id === sol.id));
        solution.value = consistent ? sol : null;
        thermal.value = consistent ? heat : null;
        report.value = consistent ? detail : null;
        capabilities.value = actions;
        statuses.value = status;
        measurements.value = meters;
        predictions.value = forecasts;
        if (!partial) lastCharts.value = now.value;
        else if (!sameConfig) lastCharts.value = null;
        incomplete.value = partial || !consistent;
        lastFull = consistent && !partial ? now.value : 0;
      }
      health.value = h;
      plan.value = p;
      offline.value = false;
      loadError.value = null;
    } catch {
      if (!active.signal.aborted) loadError.value = t("ui.failed");
    } finally {
      if (request === active) {
        request = undefined;
        loading.value = false;
      }
    }
  }
  function dispose() {
    request?.abort();
    lifetime.abort();
  }
  return {
    capabilities,
    config,
    health,
    plan,
    solution,
    thermal,
    report,
    now,
    model,
    timezone,
    expired,
    measurements,
    predictions,
    missingProviders,
    busy,
    unsaved,
    error,
    loading,
    offline,
    loadError,
    incomplete,
    lastCharts,
    runtime,
    pendingRun,
    updateForecast,
    checkRuntime,
    forgetRun: () => remember(null),
    refresh,
    execute,
    read,
    run,
    applyConfig,
    dispose,
  };
}
