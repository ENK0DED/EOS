/**
 * Effect client of the EOS REST API.
 *
 * {@link Transport} holds how requests go out (the `fetch` function, the base URL, the default
 * timeout); {@link EosApi} is the service with one method per endpoint the pages use, built by
 * {@link makeEosApi} and provided by {@link layer}. Every answer is decoded with a schema of
 * `./schemas`; every failure is an {@link ApiError}.
 *
 * All URLs are relative (`v1/...` without a leading slash), so that the app works under the
 * ingress prefix of Home Assistant: the browser resolves them against the page.
 */
import { Identification, Operation, Runtime } from "./runtime";
import { Context, Effect, Layer, Predicate, Schema } from "effect";
import {
  type ApiError,
  DecodeError,
  HttpError,
  NetworkError,
  ProblemError,
  RequestError,
  ValidationError,
  type ValidationIssue,
} from "./errors";
import {
  Absence,
  Absences,
  AbsencesEnded,
  AdminReport,
  Config,
  ConfigBackups,
  FailureReport,
  FailureReports,
  Health,
  DeviceProfiles,
  HomeAssistantHome,
  HomeLocation,
  Keys,
  Logs,
  type Model,
  ModelAction,
  ModelId,
  Models,
  Ohmrakel42Solution,
  Overview,
  Plan,
  Readiness,
  RestartReport,
  Series,
  Solution,
  Status,
  Thermal,
  Workload,
} from "./schemas";

// ---------------------------------------------------------------------------------------------
// Transport

/** How requests are sent. */
export interface TransportShape {
  /** The fetch function; the browser's by default, a fake one in tests. */
  readonly fetch: (input: string, init: RequestInit) => Promise<Response>;
  /**
   * Prefix of every request URL. Empty (the default) means relative to the page. Any other
   * value must end with `/`, for example `http://localhost:8503/`.
   */
  readonly baseUrl: string;
  /** Default timeout of a read in milliseconds; 0 waits without limit. */
  readonly timeoutMs: number;
}

/** The transport service of the API client. */
class Transport extends Context.Service<Transport, TransportShape>()("wattwerk/api/Transport") {}

/** Default timeout of ordinary reads. */
const DEFAULT_TIMEOUT_MS = 30_000;
const WRITE_TIMEOUT_MS = 600_000;

/**
 * Build a transport.
 *
 * @param options - Overrides of the browser defaults.
 * @returns A transport; throws a `RequestError` when `baseUrl` does not end with `/`.
 */
export function makeTransport(options: Partial<TransportShape> = {}): TransportShape {
  const baseUrl = options.baseUrl ?? "";
  if (baseUrl !== "" && !baseUrl.endsWith("/")) {
    throw new RequestError({
      status: 0,
      argument: "baseUrl",
      message: `The base URL must end with "/": ${baseUrl}`,
    });
  }
  return {
    fetch: options.fetch ?? ((input, init) => globalThis.fetch(input, init)),
    baseUrl,
    timeoutMs: options.timeoutMs ?? DEFAULT_TIMEOUT_MS,
  };
}

// ---------------------------------------------------------------------------------------------
// Arguments

/** Query values; `undefined` and `null` leave the parameter out. */
type Query = Readonly<Record<string, string | number | boolean | null | undefined>>;

function refuse(argument: string, message: string): RequestError {
  return new RequestError({ status: 0, argument, message });
}

/**
 * Encode one path segment, refusing values that would change the path.
 *
 * @param argument - Name of the argument, for the error.
 * @param value - The raw segment.
 * @returns The encoded segment or a `RequestError`.
 */
function pathSegment(argument: string, value: string): Effect.Effect<string, RequestError> {
  if (typeof value !== "string" || value.trim() === "") {
    return Effect.fail(refuse(argument, `${argument} must not be empty`));
  }
  if (value === "." || value === ".." || value.includes("/") || value.includes("\\")) {
    return Effect.fail(refuse(argument, `${argument} is no single path segment: ${value}`));
  }
  return Effect.succeed(encodeURIComponent(value));
}

/**
 * Encode a configuration path such as `devices/batteries/bat1/min_soc_percentage`.
 *
 * Leading and trailing slashes are dropped; every segment is encoded on its own. Empty, `.`
 * and `..` segments are refused.
 *
 * @param path - Path of `/v1/config/{path}`.
 * @returns The encoded path or a `RequestError`.
 */
function configPath(path: string): Effect.Effect<string, RequestError> {
  if (typeof path !== "string") {
    return Effect.fail(refuse("path", "path must be a string"));
  }
  const trimmed = path.replace(/^\/+|\/+$/g, "");
  if (trimmed === "") {
    return Effect.fail(refuse("path", "path must not be empty"));
  }
  const segments = trimmed.split("/");
  if (segments.some((segment) => segment.trim() === "" || segment === "." || segment === "..")) {
    return Effect.fail(refuse("path", `path has an empty or relative segment: ${path}`));
  }
  return Effect.succeed(segments.map((segment) => encodeURIComponent(segment)).join("/"));
}

function nonEmpty(argument: string, value: string): Effect.Effect<string, RequestError> {
  return typeof value === "string" && value.trim() !== ""
    ? Effect.succeed(value)
    : Effect.fail(refuse(argument, `${argument} must not be empty`));
}

function dateTimeArgument(
  argument: string,
  value: string | undefined,
): Effect.Effect<string | undefined, RequestError> {
  if (value === undefined) return Effect.succeed(undefined);
  return typeof value === "string" && !Number.isNaN(Date.parse(value))
    ? Effect.succeed(value)
    : Effect.fail(refuse(argument, `${argument} is no date-time: ${String(value)}`));
}

function queryString(query: Query | undefined): string {
  if (query === undefined) return "";
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(query)) {
    if (value !== undefined && value !== null) params.append(key, String(value));
  }
  const text = params.toString();
  return text === "" ? "" : `?${text}`;
}

// ---------------------------------------------------------------------------------------------
// Answers

type ErrorRequest = Pick<HttpError, "status" | "method" | "url">;
type ErrorFields = Record<string, unknown>;

function errorFields(text: string): ErrorFields | null {
  try {
    const parsed: unknown = JSON.parse(text);
    return Predicate.isObject(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

function textOf(value: unknown): string | null {
  return typeof value === "string" ? value.trim() || null : null;
}

function validationIssues(value: unknown): readonly ValidationIssue[] {
  if (!Array.isArray(value)) return [];
  const issues: ValidationIssue[] = [];
  for (const entry of value) {
    if (!Predicate.isObject(entry)) continue;
    const msg = textOf(entry.msg);
    if (!msg) continue;
    const loc = Array.isArray(entry.loc)
      ? entry.loc
          .map((part: unknown) => (typeof part === "number" ? part : textOf(part)))
          .filter((part) => part !== null)
      : [];
    issues.push({ loc, msg, type: textOf(entry.type) ?? "" });
  }
  return issues;
}

/** Whether the error has the media type and the members of the server's problem documents. */
function isServerDocument(status: number, contentType: string, fields: ErrorFields): boolean {
  return (
    contentType.split(";")[0]!.trim().toLowerCase() === "application/problem+json" &&
    fields.status === status &&
    [fields.type, fields.title, fields.instance].every((member) => textOf(member) !== null)
  );
}

function validationError(request: ErrorRequest, fields: ErrorFields, fromServer: boolean) {
  const native = fields.type === "/problems/validation";
  const listed = native ? validationIssues(fields.errors) : [];
  const issues = listed.length ? listed : validationIssues(fields.detail);
  const first = issues[0];
  if (!native && !first) return null;
  const title = textOf(fields.title);
  const detail = textOf(fields.detail);
  const fieldMessage = first?.loc.length ? first.loc.join(".") + ": " + first.msg : first?.msg;
  return new ValidationError({
    ...request,
    title: title ?? "Validation Error",
    detail,
    issues,
    fromServer,
    message: detail ?? fieldMessage ?? title ?? "Request validation failed.",
  });
}

function problemError(
  request: ErrorRequest,
  fields: ErrorFields,
  reason: string,
  fromServer: boolean,
) {
  const title = textOf(fields.title);
  const detail = textOf(fields.detail);
  const message = detail ?? title;
  if (!message) return null;
  return new ProblemError({
    ...request,
    type: textOf(fields.type) ?? "about:blank",
    title: title ?? (reason || message),
    detail,
    instance: textOf(fields.instance),
    reportId: textOf(fields.report_id),
    fromServer,
    message,
  });
}

/** Keep unexpected response bodies out of the displayed HTTP error. */
function errorFromAnswer(
  status: number,
  statusText: string,
  contentType: string,
  text: string,
  method: string,
  url: string,
): ApiError {
  const request = { status, method, url };
  const reason = statusText.trim();
  const fields = errorFields(text);
  if (fields) {
    const fromServer = isServerDocument(status, contentType, fields);
    const problem =
      validationError(request, fields, fromServer) ??
      problemError(request, fields, reason, fromServer);
    if (problem) return problem;
  }
  return new HttpError({
    ...request,
    body: text.slice(0, 500),
    message: reason ? "HTTP " + status + " " + reason : "HTTP " + status,
  });
}

// ---------------------------------------------------------------------------------------------
// Requests

interface RequestSpec<S extends Schema.Top> {
  readonly method: "GET" | "PUT" | "POST" | "DELETE";
  /** Path relative to the base, without leading slash, already encoded. */
  readonly path: string;
  readonly query?: Query;
  /** JSON body; `undefined` sends none. */
  readonly body?: unknown;
  readonly operationId?: string;
  readonly column?: string;
  /** Entity tag the server must still have for a write to happen, else it answers 412. */
  readonly ifMatch?: string;
  /** Settings that must still be in effect. Without effect for those of a server without tags. */
  readonly ifSettings?: Config | null;
  readonly schema: S;
  readonly cache?: RequestCache;
  /** Optional override of the deadline for the request method. Zero waits without limit. */
  readonly timeoutMs?: number;
}

/** A decoded answer with its entity tag, null when the server sent none. */
export interface Tagged<A> {
  readonly value: A;
  readonly etag: string | null;
}

/** What the server calls the settings of an answer. The tag also changes with a hidden secret. */
const settingsTags = new WeakMap<object, string>();

/**
 * Whether two answers show the same settings, by the tags of the server. Computed values, which
 * the answers also hold, do not count. Null if the tags do not tell: without them, or when the
 * server was started again in between.
 */
export function sameSettings(left: Config | null, right: Config | null): boolean | null {
  const [one, other] = [left, right].map((config) => config && settingsTags.get(config));
  if (!one || !other || one.split("-")[0] !== other.split("-")[0]) return null;
  return one === other;
}

/** An answer with its text as sent. */
interface Answer<A> extends Tagged<A> {
  readonly text: string;
}

function send<S extends Schema.Codec<unknown, unknown, never, never>>(
  transport: TransportShape,
  spec: RequestSpec<S>,
): Effect.Effect<S["Type"], ApiError> {
  return sendTagged(transport, spec).pipe(Effect.map((answer) => answer.value));
}

function sendTagged<S extends Schema.Codec<unknown, unknown, never, never>>(
  transport: TransportShape,
  spec: RequestSpec<S>,
): Effect.Effect<Answer<S["Type"]>, ApiError> {
  const url = `${transport.baseUrl}${spec.path}${queryString(spec.query)}`;
  const method = spec.method;
  // Accepted writes run to completion, even if a scheduled run is ahead of them.
  // Give queued writes the same ten-minute deadline as Home Assistant.
  const timeoutMs = spec.timeoutMs ?? (method === "GET" ? transport.timeoutMs : WRITE_TIMEOUT_MS);
  const headers: Record<string, string> = { Accept: "application/json" };
  if (spec.column) headers["X-Wattwerk-Column"] = spec.column;
  if (spec.operationId) headers["Idempotency-Key"] = spec.operationId;
  if (spec.ifMatch) headers["If-Match"] = spec.ifMatch;
  const seen = spec.ifSettings && settingsTags.get(spec.ifSettings);
  if (seen) headers["X-Wattwerk-Settings"] = seen;
  let body: string | undefined = undefined;
  if (spec.body !== undefined) {
    headers["Content-Type"] = "application/json";
    body = JSON.stringify(spec.body);
  }

  const exchange = Effect.tryPromise({
    try: async (signal) => {
      const controller = new AbortController();
      const abort = (): void => controller.abort();
      signal.addEventListener("abort", abort);
      const timer = timeoutMs > 0 ? setTimeout(abort, timeoutMs) : undefined;
      try {
        const response = await transport.fetch(url, {
          method,
          headers,
          body,
          signal: controller.signal,
          credentials: "same-origin",
          cache: spec.cache,
        });
        const text = await response.text();
        const { status, statusText, ok } = response;
        const contentType = response.headers.get("content-type") ?? "";
        const etag = response.headers.get("etag");
        const settings = response.headers.get("x-wattwerk-settings");
        return { status, statusText, contentType, ok, text, etag, settings };
      } catch (cause) {
        if (controller.signal.aborted && !signal.aborted) {
          throw new NetworkError({
            status: 0,
            message: `No answer within ${timeoutMs} ms`,
            method,
            url,
            cause,
          });
        }
        throw cause;
      } finally {
        if (timer !== undefined) clearTimeout(timer);
        signal.removeEventListener("abort", abort);
      }
    },
    catch: (cause) =>
      cause instanceof NetworkError
        ? cause
        : new NetworkError({
            status: 0,
            message: cause instanceof Error ? cause.message : String(cause),
            method,
            url,
            cause,
          }),
  });

  return exchange.pipe(
    Effect.flatMap((answer): Effect.Effect<Answer<S["Type"]>, ApiError> => {
      if (!answer.ok) {
        return Effect.fail(
          errorFromAnswer(
            answer.status,
            answer.statusText,
            answer.contentType,
            answer.text,
            method,
            url,
          ),
        );
      }
      let json: unknown = null;
      if (answer.text.trim() !== "") {
        try {
          json = JSON.parse(answer.text);
        } catch (cause) {
          return Effect.fail(
            new DecodeError({
              status: answer.status,
              message: `The answer of ${method} ${spec.path} is no JSON`,
              method,
              url,
              cause,
            }),
          );
        }
      }
      return Schema.decodeUnknownEffect(spec.schema)(json, { errors: "all" }).pipe(
        Effect.map((value) => {
          if (answer.settings && value !== null && typeof value === "object")
            settingsTags.set(value, answer.settings);
          return { value, etag: answer.etag, text: answer.text };
        }),
        Effect.mapError(
          (cause) =>
            new DecodeError({
              status: answer.status,
              message: `Unexpected answer of ${method} ${spec.path}: ${cause.message}`,
              method,
              url,
              cause,
            }),
        ),
      );
    }),
  );
}

// ---------------------------------------------------------------------------------------------
// Service

/** Options of a series request (`GET /v1/measurement/series`, `/v1/prediction/series`). */
export interface SeriesOptions {
  /** Interval of the resampled series, such as `1 hour` or `15 minutes`. */
  readonly interval?: string;
  readonly processing?: "raw" | "resampled";
  readonly fillMethod?: "linear" | "time" | "ffill" | "bfill";
  readonly resampleMethod?: "first" | "mean" | "interval_mean";
}

/** Options of `GET /v1/logging/log`. */
export interface LogOptions {
  readonly component?: string;
  readonly level?: string;
  readonly contains?: string;
  /** Most recent entries; true by default. */
  readonly tail?: boolean;
}

/** Options of `POST /v1/prediction/update`. */
export interface UpdateOptions {
  readonly operationId?: string;
  readonly forceUpdate?: boolean;
  readonly forceEnable?: boolean;
}

/**
 * Operations the pages may offer only when the server supports them. The reference server has
 * none of them: there is no endpoint to skip an appliance today or to start it now, and the
 * client never imitates one with a change of the configuration.
 */
export interface Capabilities {
  /** Skip the planned run of a device today. */
  readonly skipToday: boolean;
  /** Start a device now. */
  readonly startNow: boolean;
}

/** Capabilities of the current servers. */
const CAPABILITIES: Capabilities = { skipToday: false, startNow: false };

/** Body of `POST` and `PUT /v1/thermal/absences`. */
export interface AbsenceInput {
  readonly start?: string | null;
  readonly end?: string | null;
  readonly zone_ids?: readonly string[];
  readonly label?: string | null;
}

/** The API: one method per endpoint the pages use. */
export interface EosApiShape {
  /** `GET /v1/health`. */
  readonly identify: (zone: string) => Effect.Effect<typeof Identification.Type, ApiError>;
  readonly runtime: () => Effect.Effect<typeof Runtime.Type, ApiError>;
  readonly operation: (id: string) => Effect.Effect<typeof Operation.Type, ApiError>;
  readonly health: () => Effect.Effect<Health, ApiError>;
  /** `GET /v1/models`. */
  readonly models: () => Effect.Effect<Models, ApiError>;
  /** `POST /v1/models/{id}/{action}`. Call only after explicit user confirmation. */
  readonly modelAction: (id: Model["id"], action: ModelAction) => Effect.Effect<Models, ApiError>;
  /** `GET /v1/config`, secrets masked. */
  readonly config: () => Effect.Effect<Config, ApiError>;
  /** `GET /v1/config/{path}`: one value, raw, with the tag for {@link EosApiShape.setConfig}. */
  readonly configValue: (path: string) => Effect.Effect<Tagged<unknown>, ApiError>;
  /** `GET /v1/config/readiness`; 404 on older servers. */
  readonly readiness: () => Effect.Effect<Readiness, ApiError>;
  /** `GET /v1/homeassistant/location`; 503 without access, 502 when Home Assistant fails. */
  readonly homeLocation: () => Effect.Effect<HomeLocation, ApiError>;
  /**
   * `GET /v1/homeassistant/home`: entities and energy settings; 503 without access, 502 when
   * Home Assistant fails, 404 on older servers. It takes up to 15 seconds.
   */
  readonly homeAssistantHome: () => Effect.Effect<HomeAssistantHome, ApiError>;
  /** `GET /v1/profile/{kind}`: the types of a device, with the files of the user. */
  readonly deviceProfiles: (
    kind: "battery" | "inverter",
  ) => Effect.Effect<typeof DeviceProfiles.Type, ApiError>;
  /** `GET /v1/energy-management/plan`; 404 problem before the first run. */
  readonly plan: () => Effect.Effect<Plan, ApiError>;
  /** GET /v1/energy-management/workload before a manual run. */
  readonly workload: () => Effect.Effect<Workload, ApiError>;
  /** `GET /v1/energy-management/optimization/solution`; 404 problem before the first run. */
  readonly solution: () => Effect.Effect<Solution, ApiError>;
  /** `GET /v1/energy-management/optimization/solution/OHMRAKEL42`, with planning warnings. */
  readonly ohmrakel42: () => Effect.Effect<Ohmrakel42Solution, ApiError>;
  /** `GET /v1/energy-management/thermal-plan`; 404 without a run of OHMRAKEL42. */
  readonly thermal: () => Effect.Effect<Thermal, ApiError>;
  /**
   * `POST /v1/energy-management/run` (`EnergyManagementRunRequest`). Answers when the run has
   * ended, which can take minutes, with the write deadline. 422 "Planning failed".
   */
  readonly run: (
    body: Readonly<Record<string, unknown>>,
    operationId?: string,
  ) => Effect.Effect<Plan, ApiError>;
  /** `GET /v1/energy-management/reports`: failed runs, newest first; 404 on older servers. */
  readonly failureReports: () => Effect.Effect<FailureReports, ApiError>;
  /** `GET /v1/energy-management/reports/{id}`: the text as sent, whose numbers may be long. */
  readonly failureReport: (id: string) => Effect.Effect<string, ApiError>;
  /** `GET /v1/resource/status`; 404 when the resource reported nothing. */
  readonly status: (id: string, actuatorId?: string) => Effect.Effect<Status, ApiError>;
  /** `GET /v1/measurement/keys`. */
  readonly importPage: (
    column: string,
    rows: readonly (readonly [string, number])[],
    provider?: string,
  ) => Effect.Effect<unknown, ApiError>;
  readonly measurementKeys: () => Effect.Effect<Keys, ApiError>;
  /** `GET /v1/measurement/series`. */
  readonly measurement: (
    key: string,
    start?: string,
    end?: string,
    options?: SeriesOptions,
  ) => Effect.Effect<Series, ApiError>;
  /** `GET /v1/prediction/keys`. */
  readonly predictionKeys: () => Effect.Effect<Keys, ApiError>;
  /** `GET /v1/prediction/series`. */
  readonly prediction: (
    key: string,
    start?: string,
    end?: string,
    options?: SeriesOptions,
  ) => Effect.Effect<Series, ApiError>;
  /** `GET /v1/prediction/overview`: forecasts against measurements; 404 on older servers. */
  readonly predictionOverview: () => Effect.Effect<Overview, ApiError>;
  /** `GET /v1/prediction/providers`. */
  readonly providers: (enabled?: boolean) => Effect.Effect<Keys, ApiError>;
  /** `POST /v1/prediction/update[/{provider}]`; uses the write deadline. */
  readonly update: (provider?: string, options?: UpdateOptions) => Effect.Effect<void, ApiError>;
  /**
   * `PUT /v1/config/{path}`: in effect at once, saved only by {@link EosApiShape.saveConfig}.
   * With a tag of `configValue`, 412 when the value changed since. With the settings of an
   * earlier answer, 412 when any setting changed since.
   */
  readonly setConfig: (
    path: string,
    value: unknown,
    etag?: string | null,
    settings?: Config | null,
  ) => Effect.Effect<Config, ApiError>;
  /** `PUT /v1/config/file`; with the settings of an answer, 412 when others are in effect. */
  readonly saveConfig: (settings?: Config | null) => Effect.Effect<Config, ApiError>;
  /** `POST /v1/config/reset`. */
  readonly resetConfig: () => Effect.Effect<Config, ApiError>;
  /** `GET /v1/config/backup`. */
  readonly backups: () => Effect.Effect<ConfigBackups, ApiError>;
  /** `PUT /v1/config/revert?backup_id=`. */
  readonly revertConfig: (backupId: string) => Effect.Effect<Config, ApiError>;
  /** `PUT /v1/measurement/value`: enter a reading by hand. */
  readonly setMeasurement: (
    key: string,
    datetime: string,
    value: number,
  ) => Effect.Effect<Series, ApiError>;
  /** `GET /v1/logging/log`, the most recent entries by default. */
  readonly logs: (limit: number, options?: LogOptions) => Effect.Effect<Logs, ApiError>;
  /** `GET /v1/admin/cache`. */
  readonly cache: () => Effect.Effect<AdminReport, ApiError>;
  /** `GET /v1/admin/database/stats`. */
  readonly database: () => Effect.Effect<AdminReport, ApiError>;
  /** `POST /v1/admin/server/restart`. */
  readonly restart: () => Effect.Effect<RestartReport, ApiError>;
  /** `POST /v1/admin/cache/clear-expired`. */
  readonly clearExpired: () => Effect.Effect<AdminReport, ApiError>;
  /** `POST /v1/admin/database/save`. */
  readonly saveDatabase: () => Effect.Effect<AdminReport, ApiError>;
  /** `GET /v1/thermal/absences`. */
  readonly absences: () => Effect.Effect<Absences, ApiError>;
  /** `POST /v1/thermal/absences`. */
  readonly addAbsence: (body: AbsenceInput) => Effect.Effect<Absence, ApiError>;
  /** `PUT /v1/thermal/absences/{id}`: create or replace. */
  readonly putAbsence: (id: string, body: AbsenceInput) => Effect.Effect<Absence, ApiError>;
  /** `DELETE /v1/thermal/absences/{id}`. */
  readonly deleteAbsence: (id: string) => Effect.Effect<Absence, ApiError>;
  /** `POST /v1/thermal/absences/back`: end every running absence now. */
  readonly back: () => Effect.Effect<AbsencesEnded, ApiError>;
  /** Operations the server offers beyond the reference API; see {@link Capabilities}. */
  readonly capabilities: () => Effect.Effect<Capabilities, ApiError>;
}

/** The API service. */
export class EosApi extends Context.Service<EosApi, EosApiShape>()("wattwerk/api/EosApi") {}

const AnyJson = Schema.Unknown;

function seriesQuery(
  key: string,
  start: string | undefined,
  end: string | undefined,
  options: SeriesOptions | undefined,
): Effect.Effect<Query, RequestError> {
  return Effect.all([
    nonEmpty("key", key),
    dateTimeArgument("start", start),
    dateTimeArgument("end", end),
  ]).pipe(
    Effect.map(([checkedKey, startDatetime, endDatetime]) => ({
      key: checkedKey,
      start_datetime: startDatetime,
      end_datetime: endDatetime,
      interval: options?.interval,
      processing: options?.processing,
      fill_method: options?.fillMethod,
      resample_method: options?.resampleMethod,
    })),
  );
}

/**
 * Build the API on a transport.
 *
 * @param transport - How requests go out.
 * @returns The API methods; their effects need no services.
 */
export function makeEosApi(transport: TransportShape): EosApiShape {
  const get = <S extends Schema.Codec<unknown, unknown, never, never>>(
    path: string,
    schema: S,
    query?: Query,
  ) => send(transport, { method: "GET", path, schema, query });

  return {
    identify: (zone) =>
      pathSegment("zone", zone).pipe(
        Effect.flatMap((segment) => get("v1/thermal/identification/" + segment, Identification)),
      ),
    runtime: () =>
      send(transport, {
        method: "GET",
        path: "v1/runtime",
        schema: Runtime,
        cache: "no-store",
        timeoutMs: 2000,
      }),
    operation: (id) => get("v1/operations/" + encodeURIComponent(id), Operation),
    health: () => get("v1/health", Health),
    models: () => get("v1/models", Models),
    modelAction: (id, action) => {
      if (!Schema.is(ModelId)(id)) return Effect.fail(refuse("id", "Unknown model"));
      if (!Schema.is(ModelAction)(action)) return Effect.fail(refuse("action", "Unknown action"));
      return send(transport, {
        method: "POST",
        path: `v1/models/${id}/${action}`,
        body: action === "reset" ? { confirm: true } : {},
        schema: Models,
      });
    },
    config: () => get("v1/config", Config),
    configValue: (path) =>
      configPath(path).pipe(
        Effect.flatMap((encoded) =>
          sendTagged(transport, {
            method: "GET",
            path: `v1/config/${encoded}`,
            schema: AnyJson,
            cache: "no-store",
          }),
        ),
        // An empty body is no value: JSON writes a value that is not set as null.
        Effect.flatMap(({ value, etag, text }) =>
          text.trim() === ""
            ? Effect.fail(
                new DecodeError({
                  status: 200,
                  message: `The answer of GET v1/config/${path} is empty`,
                  method: "GET",
                  url: `${transport.baseUrl}v1/config/${path}`,
                }),
              )
            : Effect.succeed({ value, etag }),
        ),
      ),
    readiness: () => get("v1/config/readiness", Readiness),
    homeLocation: () => get("v1/homeassistant/location", HomeLocation),
    homeAssistantHome: () => get("v1/homeassistant/home", HomeAssistantHome),
    deviceProfiles: (kind) => get(`v1/profile/${kind}`, DeviceProfiles),
    plan: () => get("v1/energy-management/plan", Plan),
    workload: () =>
      send(transport, {
        method: "GET",
        path: "v1/energy-management/workload",
        schema: Workload,
        cache: "no-store",
        timeoutMs: 2_000,
      }),
    solution: () => get("v1/energy-management/optimization/solution", Solution),
    ohmrakel42: () =>
      get("v1/energy-management/optimization/solution/OHMRAKEL42", Ohmrakel42Solution),
    thermal: () => get("v1/energy-management/thermal-plan", Thermal),
    run: (body, operationId) =>
      typeof body !== "object" || body === null || Array.isArray(body)
        ? Effect.fail(refuse("body", "body must be an object"))
        : send(transport, {
            method: "POST",
            path: "v1/energy-management/run",
            body,
            schema: Plan,
            ...(operationId ? { operationId } : {}),
          }),
    failureReports: () => get("v1/energy-management/reports", FailureReports),
    failureReport: (id) =>
      pathSegment("id", id).pipe(
        Effect.flatMap((segment) =>
          sendTagged(transport, {
            method: "GET",
            path: `v1/energy-management/reports/${segment}`,
            schema: FailureReport,
          }),
        ),
        Effect.map(({ text }) => text),
      ),
    status: (id, actuatorId) =>
      nonEmpty("id", id).pipe(
        Effect.flatMap((resourceId) =>
          get("v1/resource/status", Status, { resource_id: resourceId, actuator_id: actuatorId }),
        ),
      ),
    importPage: (column, rows, provider) =>
      send(transport, {
        method: "PUT",
        column,
        path: provider
          ? "v1/prediction/import/" + encodeURIComponent(provider)
          : "v1/measurement/dataframe",
        schema: AnyJson,
        body: {
          tz: "UTC",
          dtypes: { [column]: "float64" },
          data: Object.fromEntries(rows.map(([at, n]) => [at, { [column]: n }])),
        },
      }),
    measurementKeys: () => get("v1/measurement/keys", Keys),
    measurement: (key, start, end, options) =>
      seriesQuery(key, start, end, options).pipe(
        Effect.flatMap((query) => get("v1/measurement/series", Series, query)),
      ),
    predictionKeys: () => get("v1/prediction/keys", Keys),
    prediction: (key, start, end, options) =>
      seriesQuery(key, start, end, options).pipe(
        Effect.flatMap((query) => get("v1/prediction/series", Series, query)),
      ),
    predictionOverview: () => get("v1/prediction/overview", Overview),
    providers: (enabled) => get("v1/prediction/providers", Keys, { enabled }),
    update: (provider, options) => {
      const query: Query = {
        force_update: options?.forceUpdate,
        force_enable: options?.forceEnable,
      };
      const path =
        provider === undefined
          ? Effect.succeed("v1/prediction/update")
          : pathSegment("provider", provider).pipe(
              Effect.map((segment) => `v1/prediction/update/${segment}`),
            );
      return path.pipe(
        Effect.flatMap((target) =>
          send(transport, {
            method: "POST",
            path: target,
            query,
            schema: AnyJson,
            ...(options?.operationId ? { operationId: options.operationId } : {}),
          }),
        ),
        Effect.asVoid,
      );
    },
    setConfig: (path, value, etag, settings) =>
      value === undefined
        ? Effect.fail(refuse("value", "value must not be undefined; send null to clear"))
        : configPath(path).pipe(
            Effect.flatMap((encoded) =>
              send(transport, {
                method: "PUT",
                path: `v1/config/${encoded}`,
                body: value,
                schema: Config,
                ...(etag ? { ifMatch: etag } : {}),
                ifSettings: settings,
              }),
            ),
          ),
    saveConfig: (settings) =>
      send(transport, {
        method: "PUT",
        path: "v1/config/file",
        schema: Config,
        ifSettings: settings,
      }),
    resetConfig: () => send(transport, { method: "POST", path: "v1/config/reset", schema: Config }),
    backups: () => get("v1/config/backup", ConfigBackups),
    revertConfig: (backupId) =>
      nonEmpty("backupId", backupId).pipe(
        Effect.flatMap((id) =>
          send(transport, {
            method: "PUT",
            path: "v1/config/revert",
            query: { backup_id: id },
            schema: Config,
          }),
        ),
      ),
    setMeasurement: (key, datetime, value) =>
      typeof value !== "number" || !Number.isFinite(value)
        ? Effect.fail(refuse("value", `value must be a finite number: ${String(value)}`))
        : Effect.all([nonEmpty("key", key), dateTimeArgument("datetime", datetime)]).pipe(
            Effect.flatMap(([checkedKey, checkedDatetime]) =>
              send(transport, {
                method: "PUT",
                path: "v1/measurement/value",
                query: { datetime: checkedDatetime, key: checkedKey, value },
                schema: Series,
              }),
            ),
          ),
    logs: (limit, options) =>
      !Number.isInteger(limit) || limit < 1
        ? Effect.fail(refuse("limit", `limit must be a positive integer: ${String(limit)}`))
        : get("v1/logging/log", Logs, {
            limit,
            level: options?.level,
            view: "flat",
            component: options?.component,
            contains: options?.contains,
            tail: options?.tail ?? true,
          }),
    cache: () => get("v1/admin/cache", AdminReport),
    database: () => get("v1/admin/database/stats", AdminReport),
    restart: () =>
      send(transport, { method: "POST", path: "v1/admin/server/restart", schema: RestartReport }),
    clearExpired: () =>
      send(transport, {
        method: "POST",
        path: "v1/admin/cache/clear-expired",
        schema: AdminReport,
      }),
    saveDatabase: () =>
      send(transport, { method: "POST", path: "v1/admin/database/save", schema: AdminReport }),
    absences: () => get("v1/thermal/absences", Absences),
    addAbsence: (body) =>
      send(transport, { method: "POST", path: "v1/thermal/absences", body, schema: Absence }),
    putAbsence: (id, body) =>
      pathSegment("id", id).pipe(
        Effect.flatMap((segment) =>
          send(transport, {
            method: "PUT",
            path: `v1/thermal/absences/${segment}`,
            body,
            schema: Absence,
          }),
        ),
      ),
    deleteAbsence: (id) =>
      pathSegment("id", id).pipe(
        Effect.flatMap((segment) =>
          send(transport, {
            method: "DELETE",
            path: `v1/thermal/absences/${segment}`,
            schema: Absence,
          }),
        ),
      ),
    back: () =>
      send(transport, { method: "POST", path: "v1/thermal/absences/back", schema: AbsencesEnded }),
    capabilities: () => Effect.succeed(CAPABILITIES),
  };
}

/** The API service built on the {@link Transport} service. */
const EosApiLive: Layer.Layer<EosApi, never, Transport> = Layer.effect(
  EosApi,
  Effect.gen(function* () {
    return makeEosApi(yield* Transport);
  }),
);

/**
 * The API service with its transport.
 *
 * @param options - Overrides of the browser defaults, such as a fake `fetch` in tests.
 * @returns A layer without requirements.
 */
export function layer(options: Partial<TransportShape> = {}): Layer.Layer<EosApi> {
  return EosApiLive.pipe(Layer.provide(Layer.succeed(Transport, makeTransport(options))));
}
