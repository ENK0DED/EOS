/** Operate a sample to reach a state that only exists after some input. */
import { nextTick } from "vue";

/** Click the elements one after the other. Later ones may only exist after the earlier clicks. */
export async function clickAll(root: HTMLElement | null, ...selectors: string[]) {
  for (const selector of selectors) {
    root?.querySelector<HTMLElement>(selector)?.click();
    await nextTick();
  }
}

/** Type a text into a field. */
export async function fill(root: HTMLElement | null, selector: string, text: string) {
  const input = root?.querySelector<HTMLInputElement>(selector);
  if (!input) return;
  input.value = text;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  await nextTick();
}
