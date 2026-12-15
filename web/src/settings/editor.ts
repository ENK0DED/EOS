/** Settings transactions. Each successful path is already live until explicitly saved. */
import { shallowReactive, type InjectionKey } from "vue";
import { Effect, Result } from "effect";
import type { Config, EosApiShape } from "@/api";
import { getAt, pathText, rebase, touches, writable, type Change } from "./draft";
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

/** Restore omitted defaults and replace accepted credentials with the masked reply. */
export function acceptServer(next: Config, pending: readonly Change[]) {
  const defaults = Object.fromEntries(
    omitted.map((key) => [key, nodeAt(["prediction", key])?.default]),
  );
  const base = { ...next, prediction: { ...defaults, ...next.prediction } };
  const conflicts: Path[] = [];
  return { base, draft: rebase(base, pending, conflicts) as Config, conflicts };
}

/** Validate the selected paths together. Stop on the first unconfirmed write. */
export function applyEdits(
  open: readonly Change[],
  paths: readonly Path[],
  write: EosApiShape["setConfig"],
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
    let failed: { path: string; message: string } | null = null;
    for (const change of selected) {
      const path = pathText(change.path);
      let value = change.value;
      if (last && change.map) {
        // An earlier write can return new devices or a change to a pending removal.
        const { draft, conflicts } = acceptServer(last, [change]);
        if (conflicts.length) break;
        value = writable(nodeAt(change.path), getAt(draft, change.path));
      }
      const result = yield* Effect.result(write(path, value));
      if (Result.isFailure(result)) {
        failed = { path, message: result.failure.message };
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
