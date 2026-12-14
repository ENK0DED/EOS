/**
 * Public interface of the EOS REST client.
 *
 * Pages and the shared state use {@link api}: every method returns an
 * `Effect.Effect<Result, ApiError>` that needs no services and can be run with
 * `Effect.runPromise`. The types are the decoded wire shapes, without conversion; unknown keys
 * of the configuration and of the solution details are kept.
 *
 * @example
 * ```ts
 * import { Effect } from "effect";
 * import { api, isNotFound } from "@/api";
 *
 * const plan = await Effect.runPromise(
 *   api.plan().pipe(Effect.catchTag("ProblemError", (e) => (isNotFound(e) ? Effect.succeed(null) : Effect.fail(e)))),
 * );
 * ```
 */
import { type EosApiShape, makeEosApi, makeTransport } from "./client";

export {
  type AbsenceInput,
  CAPABILITIES,
  type Capabilities,
  configPath,
  DEFAULT_TIMEOUT_MS,
  EosApi,
  EosApiLive,
  type EosApiShape,
  errorFromAnswer,
  layer,
  type LogOptions,
  makeEosApi,
  makeTransport,
  pathSegment,
  type SeriesOptions,
  Transport,
  type TransportShape,
  type UpdateOptions,
} from "./client";
export {
  type ApiError,
  type ApiErrorTag,
  DecodeError,
  HttpError,
  isApiError,
  isNotFound,
  isUnreachable,
  NetworkError,
  ProblemError,
  RequestError,
  ValidationError,
  type ValidationIssue,
} from "./errors";
export {
  Absence,
  Absences,
  AbsencesEnded,
  AdminReport,
  BatterySettings,
  Config,
  ConfigBackups,
  DataFrame,
  DataFrameRow,
  DateTimeString,
  Health,
  HeatSourceSettings,
  HomeApplianceSettings,
  Instruction,
  InverterSettings,
  Keys,
  LogEntry,
  Logs,
  Model,
  ModelAction,
  Models,
  Ohmrakel42Solution,
  open,
  Plan,
  PlanningWarning,
  PowerValue,
  PvPlaneSettings,
  RestartReport,
  Scalar,
  Series,
  Solution,
  Status,
  TemperatureInterval,
  Thermal,
  ThermalPlan,
  ThermalZoneSettings,
  Workload,
} from "./schemas";

/**
 * The API on the browser's `fetch`, with URLs relative to the page (works under the Home
 * Assistant ingress prefix).
 */
export const api: EosApiShape = makeEosApi(makeTransport());
