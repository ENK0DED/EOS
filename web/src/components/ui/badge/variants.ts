import type { VariantProps } from "class-variance-authority";
import { cva } from "class-variance-authority";

// A label is a pill in a container color and the text color that belongs to it. `count` is the
// badge of Material, a number on an entry of a menu.
export const badgeVariants = cva(
  "inline-flex w-fit shrink-0 items-center justify-center gap-1 rounded-full text-xs font-medium whitespace-nowrap [&>svg]:pointer-events-none [&>svg]:size-4! [&>svg]:shrink-0",
  {
    variants: {
      variant: {
        neutral:
          "min-h-6 bg-surface-container-highest px-2 text-on-surface-variant has-[>svg]:pl-1.5",
        secondary:
          "min-h-6 bg-secondary-container px-2 text-on-secondary-container has-[>svg]:pl-1.5",
        info: "min-h-6 bg-primary-container px-2 text-on-primary-container has-[>svg]:pl-1.5",
        success: "min-h-6 bg-success-container px-2 text-on-success-container has-[>svg]:pl-1.5",
        warning: "min-h-6 bg-warning-container px-2 text-on-warning-container has-[>svg]:pl-1.5",
        error: "min-h-6 bg-error-container px-2 text-on-error-container has-[>svg]:pl-1.5",
        count: "min-h-4 min-w-4 bg-error px-1 text-on-error",
      },
    },
    defaultVariants: {
      variant: "neutral",
    },
  },
);
export type BadgeVariants = VariantProps<typeof badgeVariants>;
