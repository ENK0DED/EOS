/** Settings transactions. Each successful path is already live until explicitly saved. */
import { shallowReactive, type InjectionKey } from "vue";
import { Effect, Result } from "effect";
import {
  isNotFound,
  isStale,
  isUnreachable,
  type ApiError,
  type Config,
  type EosApiShape,
} from "@/api";
import { ProblemError } from "@/api/errors";
import {
  deepEqual,
  getAt,
  overtaken,
  pathText,
  rebase,
  setAt,
  touches,
  writable,
  type Change,
} from "./draft";
import { nodeAt, problemsOf, type Path } from "./schema";

type InvalidJson = { path: Path; text: string };
export const jsonDraftKey: InjectionKey<ReturnType<typeof createJsonDrafts>> = Symbol("jsonDrafts");

/** Keep incomplete text outside the parsed configuration and its server writes. */
export function createJsonDrafts() {
  const fields = shallowReactive(new Map<string, InvalidJson>());
  return {
    entries: () => Array.from(fields.values()),
    text: (path: Path) => fields.get(JSON.stringify(path))?.text,
    change(path: Path, text?: string) {
      const key = JSON.stringify(path);
      if (text === undefined) fields.delete(key);
      else fields.set(key, { path, text });
    },
    discard: () => fields.clear(),
  };
}

const omitted = [
  "price_lookback_days",
  "keep_price_history",
  "weather_fallback_providers",
  "weather_max_age_hours",
];

/**
 * Restore omitted defaults and replace accepted credentials with the masked reply. With the
 * state shown until now, also name the edits whose value changed on the server.
 */
export function acceptServer(
  next: Config,
  pending: readonly Change[],
  shown?: { base: Config; draft: Config },
) {
  const defaults = Object.fromEntries(
    omitted.map((key) => [key, nodeAt(["prediction", key])?.default]),
  );
  const base = { ...next, prediction: { ...defaults, ...next.prediction } };
  const conflicts: Path[] = [];
  let draft = rebase(base, pending, conflicts) as Config;
  const changed = shown ? overtaken(shown.base, base, pending) : [];
  // An edit alone cannot stand for an entry that is gone: keep the entry whole until a decision.
  for (const path of changed)
    if (shown && getAt(base, path) === undefined)
      draft = setAt(draft, path, getAt(shown.draft, path));
  return { base, draft, conflicts, changed };
}

type Write = (path: string, value: unknown, latest?: Config) => Effect.Effect<Config, ApiError>;

/**
 * Write a value only while the server still has the one the page shows, and fail with status 412
 * otherwise. A server without entity tags leaves a short gap between the check and the write.
 */
export function guardedWrite(
  api: Pick<EosApiShape, "configValue" | "setConfig">,
  shown: Config | null,
): Write {
  return (text, value, latest) => {
    const path = text.split("/");
    const node = nodeAt(path);
    const before = getAt(latest ?? shown, path);
    const same = (now: unknown) =>
      deepEqual(writable(node, now ?? null), writable(node, before ?? null)) ||
      // A setting that is left out has its default.
      ((before === undefined || now === undefined) && deepEqual(now ?? before, node?.default));
    const stale = new ProblemError({
      status: 412,
      type: "about:blank",
      title: "Configuration changed meanwhile",
      detail: null,
      instance: null,
      reportId: null,
      method: "PUT",
      url: text,
      message: "Configuration changed meanwhile",
    });
    return api.configValue(text).pipe(
      Effect.catch((error) => {
        if (isUnreachable(error)) return Effect.fail(error);
        // Older servers answer other statuses for a value below an empty setting.
        return isNotFound(error) && !same(undefined)
          ? Effect.fail(stale)
          : Effect.succeed({ value: before, etag: null });
      }),
      Effect.flatMap((now) =>
        same(now.value) ? api.setConfig(text, value, now.etag) : Effect.fail(stale),
      ),
    );
  };
}

/** Why a write was not confirmed: refused as out of date, without an answer, or refused. */
export function refusal(error: ApiError): "stale" | "unsent" | "unanswered" | null {
  if (isStale(error)) return "stale";
  if (!isUnreachable(error)) return null;
  return "method" in error && error.method === "GET" ? "unsent" : "unanswered";
}

/** Validate the selected paths together. Stop on the first unconfirmed write. */
export function applyEdits(
  open: readonly Change[],
  paths: readonly Path[],
  write: Write,
  invalid: readonly InvalidJson[] = [],
) {
  const selected = open.filter((change) => paths.some((path) => touches(change, path)));
  // An atomic parent write could include edits outside this step.
  if (
    selected.some(
      (change) => !paths.some((path) => path.length <= change.path.length && touches(change, path)),
    )
  )
    return null;
  if (
    invalid.some(
      (field) =>
        paths.some((path) => touches(field, path)) ||
        selected.some((write) => touches(field, write.path)),
    )
  )
    return null;
  if (selected.some((change) => problemsOf(nodeAt(change.path), change.value, change.path).length))
    return null;
  return Effect.gen(function* () {
    let last: Config | null = null;
    const accepted = new Set<string>();
    let failed: { path: string; error: ApiError } | null = null;
    for (const change of selected) {
      const path = pathText(change.path);
      let value = change.value;
      if (last && change.map) {
        // An earlier write can return new devices or a change to a pending removal.
        const { draft, conflicts } = acceptServer(last, [change]);
        if (conflicts.length) break;
        value = writable(nodeAt(change.path), getAt(draft, change.path));
      }
      const latest: Config | undefined = change.map ? (last ?? undefined) : undefined;
      const result: Result.Result<Config, ApiError> = yield* Effect.result(
        write(path, value, latest),
      );
      if (Result.isFailure(result)) {
        failed = { path, error: result.failure };
        break;
      }
      last = result.success;
      accepted.add(path);
    }
    return {
      last,
      accepted,
      remaining: open.filter((change) => !accepted.has(pathText(change.path))),
      failed,
      persistence: last ? ("pending" as const) : ("unchanged" as const),
    };
  });
}

/** A failed save leaves the already accepted changes pending for a later retry. */
export function saveEdits(save: EosApiShape["saveConfig"]) {
  return save().pipe(Effect.map((last) => ({ last, persistence: "saved" as const })));
}
