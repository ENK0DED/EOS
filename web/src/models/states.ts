/** Looks for the states of models and the weather forecast. */
import type { Model, Models } from "@/api";
import type { BadgeVariants } from "@/components/ui/badge";

export const stateVariants: Record<
  Model["state"] | Models["weather"]["state"],
  NonNullable<BadgeVariants["variant"]>
> = {
  ready: "success",
  learning: "info",
  training: "info",
  fallback: "warning",
  stale: "warning",
  error: "destructive",
  disabled: "secondary",
  unavailable: "secondary",
  import: "secondary",
  waiting: "secondary",
};

/** The look of the reason a model or the weather forecast gives for its state. */
export function reasonClass(state: keyof typeof stateVariants): string {
  if (state === "error") return "problem";
  return state === "fallback" || state === "stale" ? "callout" : "muted";
}
