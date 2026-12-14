/** Track long-running writes across disconnections and page reloads. */
import { useIntervalFn } from "@vueuse/core";
import { Effect } from "effect";
import { shallowRef, type Ref } from "vue";
import { api, type ApiError } from "@/api";
import type { Runtime } from "@/api/runtime";

interface Context {
  readonly busy: Readonly<Ref<string | null>>;
  readonly signal: AbortSignal;
  read<A>(effect: Effect.Effect<A, ApiError>): Promise<A>;
  execute<A>(effect: Effect.Effect<A, ApiError>, action: string): Promise<A | undefined>;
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

  function remember(id: string | null) {
    pending.value = id;
    try {
      if (id) globalThis.sessionStorage?.setItem(storageKey, id);
      else globalThis.sessionStorage?.removeItem(storageKey);
    } catch {
      // A storage error must never cause a second submission.
    }
  }

  function acknowledge() {
    if (!context.busy.value) remember(null);
  }

  async function recover() {
    if (context.signal.aborted) return;
    const id = pending.value;
    try {
      runtime.value = await context.read(api.runtime());
      if (!id || id !== pending.value || context.busy.value) return;
      const receipt = await context.read(api.operation(id));
      // A late response can belong to a receipt the user already acknowledged.
      if (pending.value !== id || receipt.id !== id || context.signal.aborted) return;
      if (receipt.state === "completed" || receipt.state === "failed") {
        remember(null);
        await context.settled(receipt.state);
      }
    } catch {
      // A missing receipt (including after a restart) leaves the outcome unknown.
    }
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
            if (e.status >= 400 && e.status < 500 && e.status !== 409) remember(null);
          }),
        ),
      ),
      action,
    );
    if (pending.value === id) void recover();
    return result;
  }

  return { runtime, pending, submit, recover, acknowledge, pollWhile };
}
