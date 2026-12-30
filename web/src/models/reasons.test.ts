import { describe, expect, it } from "vitest";
import { reasonText } from "./reasons";

describe("the reason of a model", () => {
  it("is translated with the names of its sources, and never half", () => {
    const name = (id: string) => (id === "BrightSky" ? "Bright Sky" : id);
    const failed = "BrightSky request or response failed";
    const known = "Previous forecast outside the allowed age";
    expect(reasonText(`${failed}. ${known}`, "de", name)).toBe(
      "Bright Sky hat nicht richtig geantwortet. Die frühere Prognose ist zu alt.",
    );
    expect(reasonText(`${failed}. Something new.`, "de", name)).toBeNull();
    expect(reasonText("Something new.", "en", name)).toBe("Something new.");
  });
});
