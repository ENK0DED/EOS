<script setup lang="ts">
/** The surroundings a settings row or control needs, on settings of its own. */
import { computed, ref, shallowRef } from "vue";
import { createJsonDrafts } from "@/settings/editor";
import { provideSettings } from "@/settings/context";
import { setAt } from "@/settings/draft";
import type { Path } from "@/settings/schema";
import { config } from "./sample";

const props = withDefaults(
  defineProps<{
    base?: unknown;
    /** Edits that are not saved yet. */
    edits?: readonly (readonly [path: string, value: unknown])[];
    errors?: Readonly<Record<string, string>>;
    disabled?: boolean;
    /** The setting a link leads to: the rows on the way are open. */
    target?: string;
  }>(),
  { base: () => config, edits: () => [], errors: () => ({}), disabled: false, target: "" },
);
const draft = shallowRef(
  props.edits.reduce((value, [path, next]) => setAt(value, path.split("/"), next), props.base),
);
provideSettings({
  draft,
  base: ref(props.base),
  errors: computed(() => props.errors),
  disabled: computed(() => props.disabled),
  target: computed(() => props.target),
  jsonDrafts: createJsonDrafts(),
  update: (path: Path, value: unknown) => (draft.value = setAt(draft.value, path, value)),
});
defineSlots<{ default(props: { draft: unknown }): unknown }>();
</script>
<template><slot :draft="draft" /></template>
