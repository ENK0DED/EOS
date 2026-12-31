import type { VariantProps } from "class-variance-authority";
import { cva } from "class-variance-authority";

export const buttonVariants = cva(
  "focus-visible:border-ring focus-visible:ring-ring/50 aria-invalid:ring-destructive/20 dark:aria-invalid:ring-destructive/40 aria-invalid:border-destructive dark:aria-invalid:border-destructive/50 rounded-lg border border-transparent bg-clip-padding text-sm font-medium focus-visible:ring-3 aria-invalid:ring-3 active:not-aria-[haspopup]:translate-y-px [&_svg:not([class*=size-])]:size-4 group/button inline-flex shrink-0 items-center justify-center whitespace-nowrap transition-colors outline-none select-none disabled:pointer-events-none disabled:opacity-50 aria-disabled:pointer-events-none aria-disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 pointer-coarse:min-h-11 pointer-coarse:min-w-11",
  {
    variants: {
      // Under the mouse and while pressed, each look gets a light layer of its text color.
      variant: {
        default:
          "bg-primary text-primary-foreground hover:bg-[color-mix(in_srgb,var(--primary-foreground)_12%,var(--primary))] active:bg-[color-mix(in_srgb,var(--primary-foreground)_20%,var(--primary))]",
        outline:
          "border-control-edge hover:bg-primary/10 active:bg-primary/18 aria-expanded:bg-primary/10",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-[color-mix(in_srgb,var(--secondary-foreground)_8%,var(--secondary))] active:bg-[color-mix(in_srgb,var(--secondary-foreground)_14%,var(--secondary))]",
        ghost: "hover:bg-primary/10 active:bg-primary/18 aria-expanded:bg-primary/10",
        text: "text-primary hover:bg-primary/10 active:bg-primary/18 aria-expanded:bg-primary/10",
        destructive:
          "bg-destructive/10 hover:bg-destructive/20 active:bg-destructive/28 focus-visible:ring-destructive/20 dark:focus-visible:ring-destructive/40 dark:bg-destructive/20 text-destructive focus-visible:border-destructive/40 dark:hover:bg-destructive/30 dark:active:bg-destructive/38",
        link: "text-primary underline-offset-4 hover:underline",
      },
      // 40px beside fields and for actions of their own, 32px inside a line. The heights are the
      // least, so that larger text fits.
      size: {
        default:
          "min-h-10 gap-2 px-4 py-1 has-data-[icon=inline-end]:pr-3 has-data-[icon=inline-start]:pl-3",
        sm: "min-h-8 gap-1.5 px-3 py-0.5 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
        inline: "gap-1.5 px-0 py-1 text-start whitespace-normal",
        wrap: "min-h-8 gap-1.5 px-3 py-1 text-start whitespace-normal",
        icon: "size-10 [&_svg:not([class*=size-])]:size-5",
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
