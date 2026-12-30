/** Texts in both languages next to each other, so that none is forgotten. */
export type Pair = readonly [en: string, de: string];
export type Copy = { [key: string]: Pair | Copy };
type Messages = { [key: string]: string | Messages };

/** The messages of one language. */
export function pick(copy: Copy, index: 0 | 1): Messages {
  return Object.fromEntries(
    Object.entries(copy).map(([key, value]) => [
      key,
      Array.isArray(value) ? (value as Pair)[index] : pick(value as Copy, index),
    ]),
  );
}
