import { afterEach, expect, it, vi } from "vitest";
import { findPlaces, isSearchable } from "./geocoding";

afterEach(() => vi.unstubAllGlobals());

const answer = (body: unknown, status = 200) => {
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json(body, { status }));
  vi.stubGlobal("fetch", fetch);
  return fetch;
};

it("names places once per part and drops results without usable coordinates", async () => {
  const sent = answer({
    results: [
      {
        name: "Beispielviertel",
        admin4: "Musterstadt",
        admin2: "Musterstadt",
        admin1: 7,
        country: "Deutschland",
        latitude: 51.25,
        longitude: 9.5,
      },
      { name: "Nirgends", latitude: 91, longitude: 9 },
      { name: "Unbekannt", latitude: null, longitude: 9 },
      "text",
    ],
  });
  expect(await findPlaces(" Beispiel & Co ", "de")).toEqual([
    { name: "Beispielviertel, Musterstadt, Deutschland", latitude: 51.25, longitude: 9.5 },
  ]);
  const [url, init] = sent.mock.calls[0]!;
  expect(Object.fromEntries(new URL(url).searchParams)).toEqual({
    name: "Beispiel & Co",
    count: "10",
    language: "de",
    format: "json",
  });
  expect(init).toMatchObject({
    credentials: "omit",
    referrerPolicy: "no-referrer",
    cache: "no-store",
  });
});

it("tells no places from a service that fails", async () => {
  answer({ generationtime_ms: 0.4 });
  expect(await findPlaces("Musterstadt", "en")).toEqual([]);
  answer({ error: true }, 500);
  await expect(findPlaces("Musterstadt", "en")).rejects.toThrow();
  answer({ results: "none" });
  await expect(findPlaces("Musterstadt", "en")).rejects.toThrow();
});

it("needs between 2 and 120 characters", () => {
  expect([" a ", "ab", "x".repeat(120), "x".repeat(121)].map(isSearchable)).toEqual([
    false,
    true,
    true,
    false,
  ]);
});
