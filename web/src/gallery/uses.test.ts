import { expect, it } from "vitest";
import { listUses } from "../../uses";

it("finds nested components and every value a variant can have", () => {
  const code = `<template>
    <div><Panel>
      <Button variant="ghost" :size="kind === 'lg' ? 'pill' : 'sm'" />
      <Badge :variant="look" />
    </Panel></div>
  </template>`;
  expect(listUses(code, "a.vue")).toEqual([
    { tag: "Panel", file: "a.vue", looks: {} },
    { tag: "Button", file: "a.vue", looks: { variant: ["ghost"], size: ["pill", "sm"] } },
    { tag: "Badge", file: "a.vue", looks: { variant: [] } },
  ]);
});
