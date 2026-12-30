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
  type Capabilities,
  EosApi,
  type EosApiShape,
  layer,
  makeEosApi,
  makeTransport,
  sameSettings,
  type Tagged,
  type TransportShape,
} from "./client";
export {
  type ApiError,
  isAnswered,
  isApiError,
  isMissingValue,
  isNotFound,
  isRefused,
  isOutdated,
  isStale,
  isUnreachable,
} from "./errors";
export {
  Config,
  ConfigBackups,
  FailureReports,
  Health,
  HomeAssistantEntity,
  type DeviceProfile,
  HomeAssistantHome,
  HomeLocation,
  Model,
  ModelAction,
  Models,
  Ohmrakel42Solution,
  Overview,
  Plan,
  Readiness,
  Series,
  Solution,
  Status,
  Thermal,
  Workload,
} from "./schemas";

/**
 * The API on the browser's `fetch`, with URLs relative to the page (works under the Home
 * Assistant ingress prefix).
 */
export const api: EosApiShape = makeEosApi(makeTransport());
