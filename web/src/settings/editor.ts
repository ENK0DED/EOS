/** Settings transactions. Each successful path is already live until explicitly saved. */
import { Effect, Result } from "effect";
import type { Config, EosApiShape } from "@/api";
import { pathText, rebase, touches, type Change } from "./draft";
import { nodeAt, problemsOf, type Path } from "./schema";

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
  return { base, draft: rebase(base, pending) as Config };
}

/** Validate the selected paths together. Stop on the first unconfirmed write. */
export function applyEdits(
  open: readonly Change[],
  paths: readonly Path[],
  write: EosApiShape["setConfig"],
) {
  const selected = open.filter((change) => paths.some((path) => touches(change, path)));
  if (selected.some((change) => problemsOf(nodeAt(change.path), change.value, change.path).length))
    return null;
  return Effect.gen(function* () {
    let last: Config | null = null;
    const accepted = new Set<string>();
    const remaining = () => open.filter((change) => !accepted.has(pathText(change.path)));
    for (const change of selected) {
      const path = pathText(change.path);
      const result = yield* Effect.result(write(path, change.value));
      if (Result.isFailure(result))
        return {
          last,
          persistence: last ? ("pending" as const) : ("unchanged" as const),
          accepted,
          remaining: remaining(),
          failed: { path, message: result.failure.message },
        };
      last = result.success;
      accepted.add(path);
    }
    return {
      last,
      accepted,
      remaining: remaining(),
      failed: null,
      persistence: last ? ("pending" as const) : ("unchanged" as const),
    };
  });
}

/** A failed save leaves the already accepted changes pending for a later retry. */
export function saveEdits(save: EosApiShape["saveConfig"]) {
  return save().pipe(Effect.map((last) => ({ last, persistence: "saved" as const })));
}
