/** Track long-running writes across disconnections and page reloads. */
import { useIntervalFn } from "@vueuse/core";
import { Effect } from "effect";
import { shallowRef, type Ref } from "vue";
import { api, isAnswered, type ApiError } from "@/api";
import type { Operation, Runtime } from "@/api/runtime";

interface Context {
  readonly busy: Readonly<Ref<string | null>>;
  readonly signal: AbortSignal;
  /** The state of the server; the store hears it as well. */
  readonly state: Effect.Effect<Runtime, ApiError>;
  read<A>(effect: Effect.Effect<A, ApiError>): Promise<A>;
  execute<A>(effect: Effect.Effect<A, ApiError>, action: string): Promise<A | undefined>;
  unconfirmed(): void;
  settled(state: "completed" | "failed"): Promise<void>;
}

/** One pending receipt per tab and ingress path. Only submit may issue a write. */
export function createOperations(context: Context) {
  const storageKey = "wattwerk-pending-run:" + globalThis.location?.pathname;
  const pending = shallowRef<string | null>(null);
  const runtime = shallowRef<Runtime | null>(null);
  try {
    pending.value = globalThis.sessionStorage?.getItem(storageKey) ?? null;
  } catch {
    // Storage can be disabled. Keep tracking this tab's in-memory receipt.
  }

  type Recovery = (typeof Operation.Type)["state"] | "checking" | "unknown";
  const recovery = shallowRef<Recovery | null>(pending.value ? "checking" : null);

  function remember(id: string | null) {
    recovery.value = null;
    pending.value = id;
    try {
      if (id) globalThis.sessionStorage?.setItem(storageKey, id);
      else globalThis.sessionStorage?.removeItem(storageKey);
    } catch {
      // A storage error must never cause a second submission.
    }
  }

  function acknowledge() {
    if (!context.busy.value && (!pending.value || recovery.value === "unknown")) remember(null);
  }

  // A slow poll can finish after a subsequent poll for the very same receipt.
  let started = 0;
  let applied = 0;
  async function recover() {
    if (context.signal.aborted) return;
    const check = ++started;
    const id = pending.value;
    const next = await context.read(context.state).catch(() => null);
    if (check < applied || context.signal.aborted) return;
    if (next) runtime.value = next;
    if (!id || id !== pending.value || context.busy.value) return;
    const receipt = next ? await context.read(api.operation(id)).catch(() => null) : null;
    if (check < applied || pending.value !== id || context.signal.aborted) return;
    applied = check;
    if (receipt?.id !== id) {
      // A server restart or eviction can leave the outcome unknown.
      recovery.value = "unknown";
      return;
    }
    const state = receipt.state;
    const done = state === "completed" || state === "failed";
    if (done) remember(null);
    recovery.value = state;
    if (done) await context.settled(state);
  }

  function pollWhile(visible: () => boolean) {
    useIntervalFn(() => {
      if (visible() && (context.busy.value || pending.value || runtime.value?.running))
        void recover();
    }, 5000);
  }

  async function submit<A>(
    action: "run" | "forecast",
    work: (id: string) => Effect.Effect<A, ApiError>,
  ) {
    if (context.signal.aborted || context.busy.value || pending.value) return;
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    const id = Array.from(bytes, (n) => n.toString(16).padStart(2, "0")).join("");
    remember(id);
    const result = await context.execute(
      work(id).pipe(
        Effect.tap(() => Effect.sync(() => remember(null))),
        Effect.tapError((e) =>
          Effect.sync(() => {
            // A conflict can mean the server already accepted this ID.
            const ended = isAnswered(e) || (e.status >= 400 && e.status < 500);
            if (ended && e.status !== 409) remember(null);
          }),
        ),
      ),
      action,
    );
    if (pending.value === id) {
      context.unconfirmed();
      recovery.value = "checking";
      void recover();
    }
    return result;
  }

  return { runtime, pending, recovery, submit, recover, acknowledge, pollWhile };
}
