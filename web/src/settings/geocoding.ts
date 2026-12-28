/** Search for a place with the geocoding API of Open-Meteo, straight from the browser. */
import { Option, Schema } from "effect";

const service = "https://geocoding-api.open-meteo.com/v1/search";
const timeoutMs = 8000;

export interface Place {
  readonly name: string;
  readonly latitude: number;
  readonly longitude: number;
}

const Answer = Schema.Struct({ results: Schema.optionalKey(Schema.Array(Schema.Unknown)) });
const Text = Schema.optionalKey(Schema.Unknown);
const Result = Schema.Struct({
  name: Schema.String,
  latitude: Schema.Finite.check(Schema.isBetween({ minimum: -90, maximum: 90 })),
  longitude: Schema.Finite.check(Schema.isBetween({ minimum: -180, maximum: 180 })),
  admin4: Text,
  admin2: Text,
  admin1: Text,
  country: Text,
});

/** Whether the text has the length the service searches for. */
export function isSearchable(text: string): boolean {
  const { length } = Array.from(text.trim());
  return length >= 2 && length <= 120;
}

/**
 * Up to ten places for the text. It can tell where somebody lives, so it is sent once, without
 * cookies or referrer, and neither logged nor kept in the browser's cache.
 *
 * @throws When the service does not answer in time or not as expected.
 */
export async function findPlaces(text: string, language: string, signal?: AbortSignal) {
  const query = new URLSearchParams({
    name: text.trim(),
    count: "10",
    language,
    format: "json",
  });
  const timeout = AbortSignal.timeout(timeoutMs);
  const response = await fetch(`${service}?${query}`, {
    credentials: "omit",
    referrerPolicy: "no-referrer",
    cache: "no-store",
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
  });
  if (!response.ok) throw new Error("The location service does not answer.");
  const { results = [] } = Schema.decodeUnknownSync(Answer)(await response.json());
  return results.slice(0, 10).flatMap((item): Place[] => {
    const place = Option.getOrNull(Schema.decodeUnknownOption(Result)(item));
    if (!place) return [];
    const { latitude, longitude } = place;
    // The municipality (admin4) names the town of a district.
    const names = [place.name, place.admin4, place.admin2, place.admin1, place.country];
    const parts = names.filter((name) => typeof name === "string" && name !== "");
    return [{ name: [...new Set(parts)].join(", "), latitude, longitude }];
  });
}
