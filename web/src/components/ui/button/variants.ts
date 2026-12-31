import type { VariantProps } from "class-variance-authority";
import { cva } from "class-variance-authority";

// The common button of Material: a pill with a light layer of its text color under the mouse,
// on focus and while pressed.
export const buttonVariants = cva(
  "group/button inline-flex shrink-0 items-center justify-center rounded-full text-sm font-medium whitespace-nowrap transition-colors outline-none select-none focus-visible:outline-3 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:pointer-events-none disabled:text-on-surface/38 aria-disabled:pointer-events-none aria-disabled:text-on-surface/38 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*=size-])]:size-5 pointer-coarse:min-h-11 pointer-coarse:min-w-11",
  {
    variants: {
      variant: {
        default:
          "bg-primary text-on-primary hover:bg-[color-mix(in_srgb,var(--on-primary)_8%,var(--primary))] active:bg-[color-mix(in_srgb,var(--on-primary)_16%,var(--primary))] disabled:bg-on-surface/10 aria-disabled:bg-on-surface/10",
        secondary:
          "bg-secondary-container text-on-secondary-container hover:bg-[color-mix(in_srgb,var(--on-secondary-container)_8%,var(--secondary-container))] active:bg-[color-mix(in_srgb,var(--on-secondary-container)_16%,var(--secondary-container))] aria-expanded:bg-[color-mix(in_srgb,var(--on-secondary-container)_8%,var(--secondary-container))] disabled:bg-on-surface/10 aria-disabled:bg-on-surface/10",
        destructive:
          "bg-error text-on-error hover:bg-[color-mix(in_srgb,var(--on-error)_8%,var(--error))] active:bg-[color-mix(in_srgb,var(--on-error)_16%,var(--error))] disabled:bg-on-surface/10 aria-disabled:bg-on-surface/10",
        ghost:
          "text-on-surface-variant hover:bg-on-surface-variant/8 active:bg-on-surface-variant/16 aria-expanded:bg-on-surface-variant/8",
        text: "text-primary hover:bg-primary/8 active:bg-primary/16 aria-expanded:bg-primary/8",
      },
      // 40px beside fields and for actions of their own, 32px inside a line. The heights are the
      // least, so that larger text fits.
      size: {
        default: "min-h-10 gap-2 px-4 py-1",
        sm: "min-h-8 gap-1 px-3 py-0.5",
        wrap: "min-h-8 gap-1 rounded-2xl px-3 py-1 text-start whitespace-normal",
        icon: "size-10",
        "icon-sm": "size-8",
      },
    },
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  },
);
export type ButtonVariants = VariantProps<typeof buttonVariants>;
