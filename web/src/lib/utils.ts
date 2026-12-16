import type { ClassValue } from "clsx";
import { clsx } from "clsx";
import { extendTailwindMerge } from "tailwind-merge";

// tailwind-merge takes unknown text-* classes for colors.
const twMerge = extendTailwindMerge({ extend: { theme: { text: ["caption"] } } });

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}
