import { expect, it } from "vitest";
import { cn } from "./utils";

it("treats text-caption as a font size next to a text color", () => {
  expect(cn("text-caption text-muted-foreground")).toBe("text-caption text-muted-foreground");
  expect(cn("text-sm", "text-caption")).toBe("text-caption");
});
