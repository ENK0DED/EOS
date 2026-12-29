/** Settings transactions. Each successful path is already live until explicitly saved. */
import { shallowReactive, type InjectionKey } from "vue";
import { Effect, Result } from "effect";
import {
  isMissingValue,
  isRefused,
  isStale,
  isUnreachable,
  type ApiError,
  type Config,
  type EosApiShape,
  type Tagged,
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
import { nodeAt, problemsAt, type Path } from "./schema";
import { isMasked, isSecretKey } from "./secrets";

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

/**
 * The entity tags hidden credentials had when their replacement was begun. The answers show the
 * same mask before and after somebody else changes one, so only the tag tells.
 */
export function createSecretTags(read: (path: string) => Promise<Tagged<unknown>>) {
  const tags = new Map<string, Promise<string | null | undefined>>();
  const below = (path: string) =>
    [...tags.keys()].filter((key) => key === path || key.startsWith(`${path}/`));
  return {
    /** Remember the tag of now, unless the edit began earlier. */
    begin(path: string) {
      if (!tags.has(path))
        tags.set(
          path,
          read(path).then(
            ({ etag }) => etag,
            () => undefined,
          ),
        );
    },
    /** The begun replacements at or below the path. */
    below,
    /** The remembered tag, null from a server without tags, undefined when it is not known. */
    seen: (path: string) => tags.get(path) ?? Promise.resolve(undefined),
    forget: (path: string) => below(path).forEach((key) => tags.delete(key)),
    clear: () => tags.clear(),
  };
}
type SecretTags = Pick<ReturnType<typeof createSecretTags>, "below" | "seen">;

const omitted = [
  "price_lookback_days",
  "keep_price_history",
  "weather_fallback_providers",
  "weather_max_age_hours",
];

/**
 * Restore omitted defaults and replace accepted credentials with the masked reply. With the
 * state shown until now, also name the edits whose value changed on the server, those that are
 * no valid JSON yet included.
 */
export function acceptServer(
  next: Config,
  pending: readonly Change[],
  shown?: { base: Config; draft: Config; invalid?: readonly InvalidJson[] },
) {
  const defaults = Object.fromEntries(
    omitted.map((key) => [key, nodeAt(["prediction", key])?.default]),
  );
  const base = { ...next, prediction: { ...defaults, ...next.prediction } };
  const conflicts: Path[] = [];
  let draft = rebase(base, pending, conflicts) as Config;
  const typed = (shown?.invalid ?? []).map(({ path, text }) => ({ path, value: text }));
  const changed = shown ? overtaken(shown.base, base, [...pending, ...typed]) : [];
  // An edit alone cannot stand for an entry that is gone: keep the entry whole until a decision.
  for (const path of changed)
    if (shown && getAt(base, path) === undefined)
      draft = setAt(draft, path, getAt(shown.draft, path));
  return { base, draft, conflicts, changed };
}

type Write = (path: string, value: unknown, latest?: Config) => Effect.Effect<Config, ApiError>;

/**
 * Write a value only while the server still has the one the page shows, and fail with status 412
 * otherwise. Nothing is written before the server has told its value, or has said itself that
 * there is none. A server without entity tags leaves a short gap between the check and the write.
 *
 * @param settings - Write only while all of these are in effect, and later writes only while those
 *   of the last answer are. Then nobody else has changed a setting between two writes.
 */
export function guardedWrite(
  api: Pick<EosApiShape, "configValue" | "setConfig">,
  shown: Config | null,
  secrets: SecretTags = { below: () => [], seen: () => Promise.resolve(undefined) },
  settings: Config | null = null,
): Write {
  let expected = settings;
  return (text, value, latest) => {
    const path = text.split("/");
    const node = nodeAt(path);
    const before = getAt(latest ?? shown, path);
    // The configuration leaves out settings that have their default. The page fills in some.
    const filledIn = path[0] === "prediction" && path.length === 2 && omitted.includes(path[1]!);
    const isDefault = (value: unknown) =>
      node?.default !== undefined && deepEqual(value, node.default);
    const same = (now: unknown) =>
      before === undefined
        ? isDefault(now)
        : deepEqual(writable(node, now), writable(node, before));
    const sameMissing = before === undefined || (filledIn && isDefault(before));
    const stale = new ProblemError({
      status: 412,
      type: "about:blank",
      title: "Configuration changed meanwhile",
      detail: null,
      instance: null,
      reportId: null,
      fromServer: true,
      method: "PUT",
      url: text,
      message: "Configuration changed meanwhile",
    });
    return Effect.gen(function* () {
      const now = yield* api
        .configValue(text)
        .pipe(
          Effect.catch((error) =>
            isMissingValue(error) ? Effect.succeed(null) : Effect.fail(error),
          ),
        );
      if (now ? !same(now.value) : !sameMissing) return yield* Effect.fail(stale);
      for (const secret of secrets.below(text)) {
        const { etag } = secret === text && now ? now : yield* api.configValue(secret);
        const seen = yield* Effect.promise(() => secrets.seen(secret));
        if (seen !== etag) return yield* Effect.fail(stale);
      }
      const answer = yield* api.setConfig(text, value, now?.etag ?? null, expected);
      if (expected) expected = answer;
      return answer;
    });
  };
}

/** The paths of the hidden credentials at or below the path. They cannot be compared. */
export function hiddenPaths(path: Path, value: unknown): Path[] {
  const key = path.at(-1);
  if (key !== undefined && isSecretKey(key) && isMasked(key, value)) return [path];
  if (value === null || typeof value !== "object") return [];
  return Object.entries(value).flatMap(([name, item]) => hiddenPaths([...path, name], item));
}

/**
 * Why a write was not confirmed: refused as out of date, not sent because the server is away or
 * could not tell its value, or sent without an answer of the server. Null for a refused value.
 */
export function refusal(error: ApiError): "stale" | "unsent" | "unchecked" | "unanswered" | null {
  if (isStale(error)) return "stale";
  if (!("method" in error)) return null;
  if (error.method === "GET") return isUnreachable(error) ? "unsent" : "unchecked";
  return isRefused(error) ? null : "unanswered";
}

/**
 * Validate the selected paths together. Stop on the first unconfirmed write, and before an edit
 * whose value is no longer the one of `shown` in the answer to an earlier write.
 */
export function applyEdits(
  open: readonly Change[],
  paths: readonly Path[],
  write: Write,
  invalid: readonly InvalidJson[] = [],
  shown: Config | null = null,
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
  if (selected.some((change) => problemsAt(change.path, change.value).length)) return null;
  return Effect.gen(function* () {
    let last: Config | null = null;
    const accepted = new Set<string>();
    let failed: { path: string; error: ApiError } | null = null;
    for (const change of selected) {
      const path = pathText(change.path);
      let value = change.value;
      if (last) {
        // An earlier write can return new devices or a change to a value that is edited here.
        const { base, draft, conflicts } = acceptServer(last, [change]);
        if (conflicts.length || (shown && overtaken(shown, base, [change]).length)) break;
        if (change.map) value = writable(nodeAt(change.path), getAt(draft, change.path));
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
    };
  });
}
