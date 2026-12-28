import { describe, it, expect } from "vitest";
import { formats } from "./format";

describe("localization", () => {
  it("chooses currency by installation and formatting by language", () => {
    expect(formats("de", "America/New_York").money(12.3)).toMatch(/12,30.*\$/);
    expect(formats("en", "Europe/Berlin").money(12.3)).toContain("€12.30");
    expect(formats("en", "UTC").money(12.3)).toBe("12.30");
  });
  it("uses the configured minor unit for tariffs only where one exists", () => {
    const swiss = formats("de", "Europe/Zurich", true);
    expect(swiss.price(0.315)).toBe("31,50 Rp./kWh");
    expect(swiss.priceTick(0.315)).toBe("31,50");
    expect(formats("en", "Europe/London", true).price(-0.02)).toBe("-2.00 p/kWh");
    expect(formats("en", "Europe/London").priceUnit).toBe("GBP/kWh");
    expect(formats("en", "Asia/Tokyo", true).priceUnit).toBe("JPY/kWh");
  });
  it("distinguishes the repeated local hour at the end of summer time", () => {
    const f = formats("de", "Europe/Berlin");
    const ms = Date.parse("2026-10-25T00:15:00Z");
    expect(f.time(ms)).toBe(f.time(ms + 3600000));
    expect(f.stamp(ms)).not.toBe(f.stamp(ms + 3600000));
    const times = [-1, 0, 1, 2].map((hours) => f.exactTime(ms + hours * 3600000));
    expect(times).toEqual(["01:15", "02:15 GMT+2", "02:15 GMT+1", "03:15"]);
    expect(f.exactTime(NaN)).toBe("–");
  });
});
