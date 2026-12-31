/** The look of every dialog. ConfirmDialog has another base component, but the same look. */
export const dialogLooks = {
  overlay:
    "data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 data-open:animate-in data-open:fade-in-0 bg-black/32 backdrop-blur-xs duration-100 fixed inset-0 isolate z-50",
  content:
    "bg-surface-container-high text-on-surface data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0 data-[state=closed]:zoom-out-95 data-[state=open]:zoom-in-95 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 grid max-w-[calc(100%-2rem)] gap-4 rounded-3xl p-6 text-sm duration-100 sm:max-w-sm fixed top-1/2 left-1/2 z-50 w-full -translate-x-1/2 -translate-y-1/2 outline-none",
  header: "gap-2 flex flex-col",
  title: "text-base leading-none font-medium",
  description:
    "text-on-surface-variant *:[a]:hover:text-on-surface text-sm *:[a]:underline *:[a]:underline-offset-3",
  footer: "flex flex-wrap justify-end gap-2",
} as const;
