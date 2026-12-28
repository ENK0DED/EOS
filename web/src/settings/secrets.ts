// Mirrors src/akkudoktoreos/server/rest/secrets.py: the server masks every credential in its
// answers, and a mask must never be written back as a value.

export const MASK = "***";

const names = new Set([
  "token",
  "access_token",
  "api_key",
  "apikey",
  "password",
  "passwd",
  "secret",
  "dsn",
  "sesskey",
  "eosdash_sesskey",
]);
const suffixes = ["_token", "_password", "_secret", "_api_key", "_apikey", "_sesskey"];
const dsnPasswords = [
  /^([a-zA-Z][a-zA-Z0-9+.-]*:\/\/[^:/@]*:)([^@]*)(?=@)/g,
  /([?&](?:password|pwd)=)([^&#]*)/gi,
  /(?<!\S)((?:password|pwd)\s*=\s*)('(?:\\.|[^'\\])*'|\S+)/gi,
];

/** Whether a configuration key names a credential. */
export function isSecretKey(key: string): boolean {
  const lowered = key.toLowerCase();
  return names.has(lowered) || suffixes.some((suffix) => lowered.endsWith(suffix));
}

/** Whether a value of a secret key is (or, for a DSN, contains) the mask of the server. */
export function isMasked(key: string, value: unknown): boolean {
  if (value === MASK) return true;
  if (key.toLowerCase() !== "dsn" || typeof value !== "string") return false;
  return dsnPasswords.some((pattern) =>
    [...value.matchAll(new RegExp(pattern.source, pattern.flags))].some(
      (match) => match[2] === MASK,
    ),
  );
}

/** A copy without the secret entries that still hold the mask. */
export function stripMasked(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(stripMasked);
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value)
        .filter(([key, item]) => !(isSecretKey(key) && isMasked(key, item)))
        .map(([key, item]) => [key, stripMasked(item)]),
    );
  }
  return value;
}

/** Whether the value of the key holds a credential in clear, itself or anywhere below it. */
export function containsSecret(key: string, value: unknown): boolean {
  if (value !== null && typeof value === "object")
    return Object.entries(value).some(([name, item]) => containsSecret(name, item));
  return isSecretKey(key) && value != null && value !== "" && !isMasked(key, value);
}

/** Whether the value holds a mask anywhere below it. */
export function containsMask(value: unknown): boolean {
  if (Array.isArray(value)) return value.some(containsMask);
  if (value !== null && typeof value === "object") {
    return Object.entries(value).some(
      ([key, item]) => (isSecretKey(key) && isMasked(key, item)) || containsMask(item),
    );
  }
  return false;
}
