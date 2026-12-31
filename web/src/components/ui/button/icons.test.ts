import { expect, it } from "vitest";

const pages = import.meta.glob<string>("/src/**/*.vue", {
  query: "?raw",
  import: "default",
  eager: true,
});

it("gives every button an icon", () => {
  const without = Object.entries(pages).flatMap(([file, code]) =>
    Array.from(
      code.matchAll(
        /<(Button|PlanButton|IconButton)\b[\s\S]*?<\/\1\s*>|<template #trigger>[\s\S]*?<\/template/g,
      ),
      ([button]) => button,
    )
      // A button around a slot gets its icon from the place that uses it.
      .filter((button) => !/<HugeiconsIcon|<slot/.test(button))
      .map((button) => `${file}: ${button}`),
  );
  expect(without).toEqual([]);
});
