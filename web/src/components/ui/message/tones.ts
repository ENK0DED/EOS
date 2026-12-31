/** What a message is, which decides its color and icon. */
import { Alert02Icon, Tick02Icon } from "@hugeicons/core-free-icons";

export type Icon = typeof Tick02Icon;
export type MessageTone = "info" | "success" | "warning" | "error";

/** A letter for the round mark, as the icons of the set bring a circle of their own. */
const sign = (stroke: string, dot: number): Icon => [
  ["path", { d: stroke, stroke: "currentColor", strokeLinecap: "round", key: "0" }],
  ["path", { d: `M12 ${dot}v0.01`, stroke: "currentColor", strokeLinecap: "round", key: "1" }],
];
export const toneIcons: Record<MessageTone, Icon> = {
  info: sign("M12 11v8.5", 4.5),
  success: Tick02Icon,
  warning: Alert02Icon,
  error: sign("M12 4.5v8.5", 19.5),
};
