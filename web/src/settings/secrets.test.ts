import { describe, expect, it } from "vitest";
import { containsMask, containsSecret, isMasked, isSecretKey, MASK, stripMasked } from "./secrets";

describe("secrets, as src/akkudoktoreos/server/rest/secrets.py", () => {
  it("names the credentials of the configuration", () => {
    for (const key of [
      "token",
      "access_token",
      "api_key",
      "dsn",
      "eosdash_sesskey",
      "Hass_Token",
    ]) {
      expect(isSecretKey(key)).toBe(true);
    }
    for (const key of ["home_id", "site_id", "tokens", "entity_id"])
      expect(isSecretKey(key)).toBe(false);
  });

  it("recognizes the mask and a masked DSN password", () => {
    expect(isMasked("token", MASK)).toBe(true);
    expect(isMasked("token", "example-credential")).toBe(false);
    expect(isMasked("dsn", "postgresql://user:***@localhost/eos")).toBe(true);
    expect(isMasked("dsn", "host=db password=*** user=eos")).toBe(true);
    expect(isMasked("dsn", "postgresql://user:pw@localhost/eos")).toBe(false);
  });

  it("finds a credential in clear, alone or in an entry", () => {
    expect(containsSecret("token", "example-credential")).toBe(true);
    expect(containsSecret("bat1", { links: [{ api_key: "example-credential" }] })).toBe(true);
    for (const value of [MASK, null, ""]) expect(containsSecret("token", value)).toBe(false);
    expect(containsSecret("latitude", 48)).toBe(false);
  });

  it("drops masked values from a section written back (recorded c/secrets)", () => {
    const section = {
      entity_id: "sensor.pv_forecast",
      attribute: "forecast",
      base_url: null,
      token: MASK,
    };
    expect(stripMasked(section)).toEqual({
      entity_id: "sensor.pv_forecast",
      attribute: "forecast",
      base_url: null,
    });
    expect(stripMasked({ access_token: MASK, home_id: null })).toEqual({ home_id: null });
    expect(stripMasked({ token: "new" })).toEqual({ token: "new" });
    expect(containsMask({ a: [{ api_key: MASK }] })).toBe(true);
    expect(containsMask({ a: [{ api_key: "" }] })).toBe(false);
  });
});
