import { describe, expect, it } from "vitest";
import { fieldLabelsDe } from "./fieldlabels";
import { settingsMessages } from "./messages";
import { schema } from "./schema";

const schemaKeys = new Set(
  Object.values(schema.defs).flatMap((node) => Object.keys(node.props ?? {})),
);

describe("German field labels", () => {
  it("name every schema field that messages.ts does not label", () => {
    const labelled = new Set(Object.keys(settingsMessages.de.field));
    const missing = [...schemaKeys].filter((key) => !labelled.has(key) && !fieldLabelsDe[key]);
    expect(missing).toEqual([]);
  });

  it("hold no keys the schema does not know", () => {
    expect(Object.keys(fieldLabelsDe).filter((key) => !schemaKeys.has(key))).toEqual([]);
  });
});
