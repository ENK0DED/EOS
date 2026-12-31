/** Shared EOS snapshot, page refresh lifecycle and serialization of writes. */
import { Effect, Result } from "effect";
import { computed, inject, onScopeDispose, provide, shallowRef, type InjectionKey } from "vue";
import { useI18n } from "vue-i18n";
import { useDocumentVisibility, useIntervalFn } from "@vueuse/core";
import {
  api,
  isApiError,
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
import { toast } from "@/components/ui/toast";
import { keepFocus } from "./focus";
import { nameFromId } from "./domain/names";
import { epoch } from "./domain/wire";
import { createOperations } from "./operations";
import type { Runtime } from "@/api/runtime";
import { deriveHome, predictionKeys } from "@/domain";
import {
  createReadingFreshness,
  loadSnapshot,
  readSettings as settingsOf,
  type Snapshot,
} from "./snapshot";

export type HomeStore = ReturnType<typeof createHome>;
const key: InjectionKey<HomeStore> = Symbol("home");

/** Access the home provided by the application root. */
export function useHome() {
  const home = inject(key);
  if (!home) throw new Error("Missing home provider");
  return home;
}

/** Show the components below in another state, for the component gallery. */
export function overrideHome(changes: Partial<HomeStore>) {
  provide(key, { ...useHome(), ...changes });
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
  home.pollOperations(() => visibility.value === "visible");
  let unlocking = false;
  useIntervalFn(async () => {
    if (visibility.value !== "visible" || !home.settingsLock.value || home.busy.value) return;
    if (unlocking) return;
    unlocking = true;
    await home.readSettings();
    unlocking = false;
  }, 3000);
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

/** The kinds of devices by their texts in the settings, which name a device the same way. */
const kindTexts = {
  battery: "battery",
  vehicle: "car",
  appliance: "appliance",
  heat: "heater",
  inverter: "inverter",
} as const;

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
  /** Whether the file holds the settings in effect, null while that is not known. */
  const saved = shallowRef<boolean | null>(null);
  /** Whether the automatic save, if it is on, will write them. Older servers do not tell. */
  const autosaves = shallowRef(true);
  /** For how long the page has seen the settings in effect without the file holding them, in ms. */
  const unsavedFor = shallowRef(0);
  /**
   * Why settings cannot be written now: the server still works on a change (`queued`), or the
   * page could not read them after one (`unread`).
   */
  const settingsLock = shallowRef<"queued" | "unread" | null>(null);
  const error = shallowRef<string | null>(null);
  /** Diagnostic report of the failure above, on servers that keep one. */
  const errorReport = shallowRef<string | null>(null);
  const loadError = shallowRef<string | null>(null);
  const incomplete = shallowRef(false);
  const lastCharts = shallowRef<number | null>(null);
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
      nameOf: ({ id, kind, settings }) => {
        const pump = kind === "heat" && settings["kind"] === "heat_pump";
        return nameFromId(
          id,
          t(`settings.source.kinds.${pump ? "heatPump" : kindTexts[kind]}.one`),
        );
      },
    }),
  );
  // EOS exposes enabled providers and forecast series separately. A plan may
  // still contain an older prediction after a provider stops supplying data.
  const missingForecasts = computed(() => {
    const cfg = config.value;
    if (!cfg) return [];
    const streams = [
      ["pvforecast", cfg.pvforecast, predictionKeys.solar],
      ["load", cfg.load, predictionKeys.load],
      ["elecprice", cfg.elecprice, predictionKeys.price],
      ["feedintariff", cfg.feedintariff, predictionKeys.tariff],
      ["weather", cfg.weather, predictionKeys.weather],
      ["elecfee", cfg.elecfee, predictionKeys.fees],
    ] as const;
    return streams.flatMap(([area, section, keys]) => {
      const provider = section?.provider;
      const available = keys.some((key) =>
        Object.entries(predictions.value[key]?.data ?? {}).some(
          ([stamp, n]) =>
            typeof n === "number" &&
            Number.isFinite(n) &&
            (section !== cfg.weather || (epoch(stamp) ?? -Infinity) > now.value - 3_600_000),
        ),
      );
      return provider && !available ? [{ area, provider }] : [];
    });
  });
  const missingProviders = computed(() => missingForecasts.value.map(({ provider }) => provider));
  const expired = computed(
    () => !!plan.value?.valid_until && Date.parse(plan.value.valid_until) <= now.value,
  );
  let request: AbortController | undefined;
  const freshness = shallowRef(createReadingFreshness());
  let lastFull = 0;
  const lifetime = new AbortController();
  const describe = (e: ApiError) =>
    isUnreachable(e) ? t("ui.offline") : e._tag === "DecodeError" ? t("ui.failed") : e.message;
  async function read<A>(effect: Effect.Effect<A, ApiError>): Promise<A> {
    const result = await Effect.runPromise(Effect.result(effect), { signal: lifetime.signal });
    if (Result.isFailure(result)) throw result.failure;
    return result.success;
  }

  /** The state of the server at the moment of the shown settings, null when that is not known. */
  let applied: Runtime | null = null;
  /** What this page did last to the file. It counts only for a server that does not tell. */
  let ownSave: boolean | null = null;
  let unsavedSince = 0;
  let reads = 0;
  /** Show settings with the state of the same moment. Nothing else says that they are saved. */
  function show(next: Config, state: Runtime | null) {
    const same = JSON.stringify(config.value) === JSON.stringify(next);
    config.value = next;
    applied = state;
    const pending = !!state?.settings_pending;
    saved.value = pending ? null : (state?.settings_saved ?? ownSave);
    autosaves.value = state?.settings_autosave ?? true;
    // A server that does not tell never says either that an automatic save has happened.
    if (state?.settings_saved !== false || !same) unsavedSince = Date.now();
    unsavedFor.value = Date.now() - unsavedSince;
    if (settingsLock.value && !pending && !busy.value) error.value ??= t("settings.readAgain");
    settingsLock.value = pending ? "queued" : null;
  }
  /** Before a write: what the page shows may no longer be in effect until it is read again. */
  function doubtSettings() {
    request?.abort();
    applied = null;
    saved.value = null;
    settingsLock.value = "unread";
    lastFull = 0;
  }
  /**
   * Read the settings and their state again. False, with a lock, while the server works on a
   * change or no answer shows them.
   *
   * @param inFile What an own write did to the file, for a server that does not tell.
   */
  async function readSettings(inFile?: boolean): Promise<boolean> {
    if (inFile !== undefined) ownSave = inFile;
    request?.abort();
    const turn = ++reads;
    const now = await read(settingsOf(api)).catch(() => null);
    if (turn !== reads || lifetime.signal.aborted) return false;
    if (!now) doubtSettings();
    else {
      if (JSON.stringify(config.value) !== JSON.stringify(now.config)) {
        measurements.value = {};
        predictions.value = {};
        statuses.value = {};
        freshness.value = createReadingFreshness();
        lastCharts.value = null;
        // Somebody else may have changed them since the page saved them.
        if (inFile === undefined && ownSave) ownSave = null;
      }
      show(now.config, now.state);
      lastFull = 0;
    }
    return settingsLock.value === null;
  }
  /** Keep edits, refreshes and other writes out until the work and its rereads are done. */
  async function hold<A>(action: string, work: () => Promise<A>): Promise<A | undefined> {
    if (busy.value || lifetime.signal.aborted) return;
    const refocus = keepFocus();
    // The result of the last action would look like that of this one.
    toast.dismiss();
    busy.value = action;
    error.value = null;
    errorReport.value = null;
    request?.abort();
    try {
      return await work();
    } catch (failure) {
      if (lifetime.signal.aborted) return;
      error.value = isApiError(failure) ? describe(failure) : t("ui.failed");
      if (isApiError(failure) && failure._tag === "ProblemError")
        errorReport.value = failure.reportId;
    } finally {
      busy.value = null;
      refocus();
    }
  }
  const execute = <A>(effect: Effect.Effect<A, ApiError>, action: string) =>
    hold(action, () => read(effect));
  const operations = createOperations({
    busy,
    signal: lifetime.signal,
    read,
    execute,
    unconfirmed() {
      error.value = null;
    },
    async settled(state) {
      error.value = state === "failed" ? t("ui.runFailed") : null;
      await refresh();
    },
  });
  async function updateForecast(provider?: string) {
    return operations.submit("forecast", (operationId) =>
      api.update(provider, { forceUpdate: true, operationId }).pipe(Effect.as(true)),
    );
  }
  /** From the request for a plan until the page shows its result. */
  const planning = shallowRef(false);
  async function run(body: Record<string, unknown>) {
    planning.value = true;
    try {
      const next = await operations.submit("run", (key) => api.run(body, key));
      if (!next) return false;
      plan.value = next;
      solution.value = null;
      thermal.value = null;
      report.value = null;
      await refresh();
      toast(t("ui.planReady"));
      return true;
    } finally {
      planning.value = false;
    }
  }

  // A refresh publishes one snapshot. A write invalidates any older read in flight.
  function publish(snapshot: Snapshot) {
    const { health: nextHealth, plan: nextPlan, details, after } = snapshot;
    operations.runtime.value = after;
    if (!details && config.value) show(config.value, after);
    if (details) {
      const partial = details.freshness.failures.length > 0;
      const { sameConfig, consistent, cfg, sol, heat, detail, status, meters, forecasts, actions } =
        details;
      // Somebody else may have changed them since the page saved them.
      if (config.value && JSON.stringify(cfg) !== JSON.stringify(config.value) && ownSave)
        ownSave = null;
      show(cfg, after);
      solution.value = sol;
      thermal.value = heat;
      report.value = detail;
      capabilities.value = actions;
      statuses.value = status;
      freshness.value = details.freshness;
      measurements.value = meters;
      predictions.value = forecasts;
      if (!partial) lastCharts.value = now.value;
      else if (!sameConfig) lastCharts.value = null;
      incomplete.value = partial || !consistent;
      lastFull = consistent && !partial ? now.value : 0;
    }
    health.value = nextHealth;
    plan.value = nextPlan;
    offline.value = false;
    loadError.value = null;
  }

  async function refresh(force = true): Promise<void> {
    if (lifetime.signal.aborted || busy.value || (!force && request)) return;
    request?.abort();
    const active = new AbortController();
    request = active;
    reads += 1;
    now.value = Date.now();
    try {
      const result = await loadSnapshot(
        api,
        {
          config: config.value,
          health: health.value,
          plan: plan.value,
          runtime: applied,
          predictions: predictions.value,
          measurements: measurements.value,
          now: now.value,
          lastFull,
          offline: offline.value,
          loadError: loadError.value,
        },
        force,
        active.signal,
      );
      if (active.signal.aborted) return;
      // Another client may have changed them since the last answer.
      if (!result || Result.isFailure(result)) saved.value = null;
      if (!result) {
        incomplete.value = true;
        lastFull = 0;
        return;
      }
      if (Result.isFailure(result)) {
        offline.value = isUnreachable(result.failure);
        loadError.value = describe(result.failure);
        return;
      }
      publish(result.success);
    } catch {
      if (active.signal.aborted) return;
      saved.value = null;
      loadError.value = t("ui.failed");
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
    missingForecasts,
    missingProviders,
    busy,
    saved,
    autosaves,
    unsavedFor,
    settingsLock,
    error,
    errorReport,
    loading,
    offline,
    loadError,
    incomplete,
    lastCharts,
    freshness,
    planning,
    runtime: operations.runtime,
    pendingRun: operations.pending,
    recovery: operations.recovery,
    recoveryMessage: computed(() => {
      const state = operations.recovery.value;
      if (!state) return null;
      return t(state === "failed" ? "ui.runFailed" : `ui.receipt_${state}`);
    }),
    updateForecast,
    checkRuntime: operations.recover,
    forgetRun: operations.acknowledge,
    pollOperations: operations.pollWhile,
    refresh,
    execute,
    hold,
    read,
    run,
    doubtSettings,
    readSettings,
    dispose,
  };
}
