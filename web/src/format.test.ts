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
    expect(swiss.priceTick(0.1, 0.05)).toBe("10");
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
    // Within a day the end has a date only where its time alone would mean the wrong day.
    const noon = Date.parse("2026-03-28T11:00:00Z");
    expect(f.endTime(noon, noon + 14 * 3600000)).toBe("03:00");
    expect(f.endTime(noon, noon + 23 * 3600000)).toMatch(/^29\. März, 12:00/);
    expect(f.endTime(noon, noon + 26 * 3600000)).toMatch(/^29\. März, 15:00/);
    const station = formats("en", "Antarctica/Troll");
    expect(station.stamp(ms)).not.toBe(station.stamp(ms + 7200000));
    const island = formats("en", "Australia/Lord_Howe");
    const half = Date.parse("2026-04-04T14:45:00Z");
    expect(island.stamp(half)).not.toBe(island.stamp(half + 1800000));
  });
  it("shows the offset and the date only where the time alone is not clear", () => {
    const at = Date.parse("2026-09-16T10:20:00Z");
    const home = formats("de", "Europe/Berlin", false, "Europe/Vienna");
    expect(home.stamp(at, home.day(at))).toBe("12:20");
    expect(home.stamp(at, home.day(at + 86_400_000))).toBe("16. Sept., 12:20");
    const away = formats("de", "Europe/Berlin", false, "America/New_York");
    expect(away.stamp(at, away.day(at))).toBe("12:20 GMT+2");
    expect(home.stamp(NaN)).toBe("–");
  });
  it("writes the marks of an axis with the decimals of their distance", () => {
    const f = formats("en", "Europe/Berlin", true);
    const marks = (step: number) => [0, 1, 2].map((n) => f.tick(n * step, step));
    expect(marks(2.5)).toEqual(["0", "2.5", "5.0"]);
    expect(marks(20)).toEqual(["0", "20", "40"]);
    expect(f.priceTick(0.125, 0.025)).toBe("12.5");
  });
});
