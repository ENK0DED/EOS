/**
 * Recorded answers of the reference server for the tests (see `fixtures/README.md`).
 */
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** Read a fixture as parsed JSON. */
export function fixture(path: string): unknown {
  return JSON.parse(
    readFileSync(fileURLToPath(new URL(`./fixtures/${path}`, import.meta.url)), "utf8"),
  );
}

/** The instant the recordings were made at. */
export const RECORDED = Date.parse("2026-09-16T08:20:30.123Z");
