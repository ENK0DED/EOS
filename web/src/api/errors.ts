/**
 * Tagged errors of the EOS REST client.
 *
 * Every error carries `status` (the HTTP status, 0 when no answer arrived) and a
 * human-readable `message`, so that pages can show and localize any of them the same way.
 * The server answers errors as RFC 7807 problem documents (`EOSProblem` in
 * `src/akkudoktoreos/server/rest/error.py`): `type`, `title`, `status`, `detail`,
 * `instance`. Request validation failures are problem documents with the type
 * `/problems/validation`; FastAPI's own `{"detail": [{loc, msg, type}]}` shape is accepted too.
 */
import { Data } from "effect";

/** One entry of a request validation failure (FastAPI `ValidationError`). */
export interface ValidationIssue {
  readonly loc: readonly (string | number)[];
  readonly msg: string;
  readonly type: string;
}

/** No answer arrived: the server is not reachable, restarting, or the request was aborted. */
export class NetworkError extends Data.TaggedError("NetworkError")<{
  readonly status: 0;
  readonly message: string;
  readonly method: string;
  readonly url: string;
  readonly cause?: unknown;
}> {}

/**
 * An error with a title or a detail. `fromServer` tells whether it is a whole problem document
 * as the server writes them (`EOSProblem`, HTTP errors, 500), not JSON of a proxy before it.
 */
export class ProblemError extends Data.TaggedError("ProblemError")<{
  readonly status: number;
  readonly message: string;
  /** Problem type, `about:blank` for most EOS problems. */
  readonly type: string;
  readonly title: string;
  readonly detail: string | null;
  readonly instance: string | null;
  /** Diagnostic report of a failed run (`GET /v1/energy-management/reports/{id}`). */
  readonly reportId: string | null;
  readonly fromServer: boolean;
  readonly method: string;
  readonly url: string;
}> {}

/** The server rejected the request as invalid (HTTP 422 with a validation body). */
export class ValidationError extends Data.TaggedError("ValidationError")<{
  readonly status: number;
  readonly message: string;
  readonly title: string;
  readonly detail: string | null;
  /** Locations and messages, when the server gave them (the reference server does not). */
  readonly issues: readonly ValidationIssue[];
  readonly fromServer: boolean;
  readonly method: string;
  readonly url: string;
}> {}

/** The server answered with an error that is no problem document (a proxy page, plain text). */
export class HttpError extends Data.TaggedError("HttpError")<{
  readonly status: number;
  readonly message: string;
  /** Start of the body as text, at most 500 characters. */
  readonly body: string;
  readonly method: string;
  readonly url: string;
}> {}

/** A successful answer did not match the expected schema, or its body was no JSON. */
export class DecodeError extends Data.TaggedError("DecodeError")<{
  readonly status: number;
  readonly message: string;
  readonly method: string;
  readonly url: string;
  readonly cause?: unknown;
}> {}

/** A request was refused before it was sent because an argument was invalid. */
export class RequestError extends Data.TaggedError("RequestError")<{
  readonly status: 0;
  readonly message: string;
  /** Name of the invalid argument. */
  readonly argument: string;
}> {}

/** Every error an API method can fail with. */
export type ApiError =
  | NetworkError
  | ProblemError
  | ValidationError
  | HttpError
  | DecodeError
  | RequestError;

/** Tags of {@link ApiError}, for `Effect.catchTag` and switch statements. */
type ApiErrorTag = ApiError["_tag"];

const API_ERROR_TAGS: ReadonlySet<string> = new Set<ApiErrorTag>([
  "NetworkError",
  "ProblemError",
  "ValidationError",
  "HttpError",
  "DecodeError",
  "RequestError",
]);

/**
 * Tell whether a value is one of the API errors.
 *
 * @param value - Any value, for example the rejection of a promise.
 * @returns True for every {@link ApiError}.
 */
export function isApiError(value: unknown): value is ApiError {
  return (
    typeof value === "object" &&
    value !== null &&
    "_tag" in value &&
    typeof value._tag === "string" &&
    API_ERROR_TAGS.has(value._tag)
  );
}

/**
 * Tell whether an error means that the requested thing does not exist yet, such as the plan
 * before the first run (`GET /v1/energy-management/plan` answers 404 with a problem document).
 *
 * @param error - An API error.
 * @returns True for a problem or HTTP error with status 404.
 */
export function isNotFound(error: ApiError): boolean {
  return (error._tag === "ProblemError" || error._tag === "HttpError") && error.status === 404;
}

/** Tell whether the server itself answered with a problem, so that the request is finished. */
export function isAnswered(error: ApiError): boolean {
  return (error._tag === "ProblemError" || error._tag === "ValidationError") && error.fromServer;
}

/**
 * Tell whether the server itself refused a request, so that it changed nothing. Any other
 * failure of a write, also JSON of a gateway, leaves open whether the write is in effect.
 *
 * @param error - An API error.
 * @returns True for a problem document of the server with status 4xx.
 */
export function isRefused(error: ApiError): boolean {
  return isAnswered(error) && error.status >= 400 && error.status < 500;
}

/** Tell whether a conditional write was refused because the value changed meanwhile. */
export function isStale(error: ApiError): boolean {
  return isRefused(error) && error.status === 412;
}

/** Tell whether a write was refused because other settings than its client has seen are in effect. */
export function isOutdated(error: ApiError): boolean {
  return (
    isStale(error) && error._tag === "ProblemError" && error.title === "Settings changed meanwhile"
  );
}

/** How the servers name a missing key; older ones answer some of them with status 400. */
const missingKey =
  /not found in model|Invalid dict key at|list index out of range|object has no attribute/;

/**
 * Tell whether the server says that the configuration has no value at a path. A missing page of
 * a proxy says nothing about the configuration.
 *
 * @param error - The error of `GET /v1/config/{path}`.
 * @returns True only for the problem document the server writes for a missing key.
 */
export function isMissingValue(error: ApiError): boolean {
  return (
    error._tag === "ProblemError" &&
    error.fromServer &&
    error.title === "Error on config value retrieval" &&
    (error.status === 404 || (error.status === 400 && missingKey.test(error.detail ?? "")))
  );
}

/**
 * Tell whether the server could not be reached or answered as an unavailable gateway, such as
 * while it restarts behind the Home Assistant ingress.
 *
 * @param error - An API error.
 * @returns True for network errors and HTTP 502, 503 and 504 without a problem document.
 */
export function isUnreachable(error: ApiError): boolean {
  return (
    error._tag === "NetworkError" ||
    (error._tag === "HttpError" &&
      (error.status === 502 || error.status === 503 || error.status === 504))
  );
}
