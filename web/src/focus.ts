import { nextTick } from "vue";

/**
 * Remember the pressed button before it is disabled for the time of a request. Call the result
 * afterwards: it gives the keyboard focus back, unless somebody has moved it elsewhere.
 */
export function keepFocus(): () => void {
  if (typeof document === "undefined") return () => undefined;
  const pressed = document.activeElement;
  return () =>
    void nextTick(() => {
      const lost = document.activeElement === null || document.activeElement === document.body;
      if (lost && pressed instanceof HTMLElement && pressed !== document.body)
        pressed.focus({ preventScroll: true });
    });
}
