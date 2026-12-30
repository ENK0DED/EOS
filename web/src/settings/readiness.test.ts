import { describe, expect, it } from "vitest";
import { golden } from "@/api/fixtures/golden";
import type { Readiness } from "@/api";
import configured from "./fixtures/config-configured.json";
import { settingsMessages } from "./messages";
import { nodeAt } from "./schema";
import { areaSections, describeSentence, parseSentence, settingOf } from "./readiness";
import { isSectionId } from "./sections";

const recorded = [...golden("c/readiness").values()]
  .filter(({ target, status, body }) => target.endsWith("readiness") && status === 200 && body)
  .map(({ body }) => JSON.parse(body) as Readiness);
const german = (key: string, parts: Record<string, string | number>) => {
  const text = (settingsMessages.de as unknown as { readiness: Record<string, string> }).readiness[
    key.replace("settings.readiness.", "")
  ]!;
  return text.replace(/\{(\w+)\}/g, (_, name: string) => String(parts[name]));
};
const say = (text: string) =>
  describeSentence(text, german, {
    labelOf: (path) => `<${path.join("/")}>`,
    labelOfName: (name) => `<${name}>`,
    providerOf: (id) => `<${id}>`,
  });

describe("sentences of the readiness", () => {
  it("knows every recorded sentence and area", () => {
    expect(recorded).toHaveLength(3);
    for (const { areas, hints } of recorded) {
      expect(Object.keys(areas).filter((area) => !isSectionId(areaSections[area]))).toEqual([]);
      const texts = [...Object.values(areas), ...Object.values(hints ?? {})].flat();
      expect(texts.filter((text) => !parseSentence(text))).toEqual([]);
    }
  });

  it("puts the changing parts and labels into the sentence of the page", () => {
    expect(say("elecprice.tibber.access_token is not set.")).toBe(
      "Es fehlt noch: <elecprice/tibber/access_token>.",
    );
    expect(say("Plane 0 of pvforecast.planes has no peakpower, surface_tilt.")).toBe(
      "Bei Dachseite 1 fehlt noch: <peakpower>, <surface_tilt>.",
    );
    expect(parseSentence("bat1 has more than one inverter (inv1, inv2).")).toEqual({
      key: "manyInverters",
      parts: { battery: "bat1", inverters: "inv1, inv2" },
    });
    expect(say("A sentence of a newer server.")).toBe("A sentence of a newer server.");
  });

  it("leads from every recorded sentence to a setting", () => {
    const texts = recorded.flatMap(({ areas, hints }) =>
      [...Object.values(areas), ...Object.values(hints ?? {})].flat(),
    );
    const known = (text: string) => {
      const path = settingOf(text, configured);
      return path !== null && nodeAt(path) !== undefined;
    };
    expect(texts.filter((text) => !known(text))).toEqual([]);
    expect(
      settingOf(
        "bat1 has no nominal_capacity_wh: its profile does not give one. Set profile_adjustment.nominal_capacity_wh, or select a profile that has it.",
        configured,
      )?.join("/"),
    ).toBe("devices/batteries/bat1/profile_adjustment/nominal_capacity_wh");
  });
});
