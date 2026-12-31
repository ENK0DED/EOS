/** Looks for the states of models and the weather forecast. */
import type { Model, Models } from "@/api";
import type { BadgeVariants } from "@/components/ui/badge";
import type { MessageTone } from "@/components/ui/message";

export const stateVariants: Record<
  Model["state"] | Models["weather"]["state"],
  NonNullable<BadgeVariants["variant"]>
> = {
  ready: "success",
  learning: "info",
  training: "info",
  fallback: "warning",
  stale: "warning",
  error: "error",
  disabled: "neutral",
  unavailable: "neutral",
  import: "neutral",
  waiting: "neutral",
};

/** The kind of message that the reason for a state is, or none where the state is no trouble. */
export function reasonTone(state: keyof typeof stateVariants): MessageTone | undefined {
  if (state === "error") return "error";
  return state === "fallback" || state === "stale" ? "warning" : undefined;
}
