<script setup lang="ts">
/** The surroundings a settings row or control needs, on settings of its own. */
import { computed, ref, shallowRef, useId } from "vue";
import { createJsonDrafts } from "@/settings/editor";
import { provideSettings } from "@/settings/context";
import { removal } from "@/settings/entries";
import { setAt } from "@/settings/draft";
import type { Path } from "@/settings/schema";
import { provideHomeAssistant, type HomeState } from "@/settings/home";
import { rememberEntities } from "@/settings/entities";
import { config, homeAssistant } from "./sample";

const props = withDefaults(
  defineProps<{
    base?: unknown;
    /** Edits that are not saved yet. */
    edits?: readonly (readonly [path: string, value: unknown])[];
    errors?: Readonly<Record<string, string>>;
    disabled?: boolean;
    /** The setting a link leads to: the rows on the way are open. */
    target?: string;
    /** Whether Home Assistant lists its entities. */
    home?: HomeState;
  }>(),
  {
    base: () => config,
    edits: () => [],
    errors: () => ({}),
    disabled: false,
    target: "",
    home: "ready",
  },
);
const draft = shallowRef(
  props.edits.reduce((value, [path, next]) => setAt(value, path.split("/"), next), props.base),
);
function update(path: Path, value: unknown) {
  draft.value = setAt(draft.value, path, value);
}
provideSettings({
  draft,
  base: ref(props.base),
  errors: computed(() => props.errors),
  disabled: computed(() => props.disabled),
  target: computed(() => props.target),
  scope: useId() + "-",
  jsonDrafts: createJsonDrafts(),
  update,
  remove(entry: Path) {
    for (const [path, value] of removal(draft.value, props.base, entry)) update(path, value);
  },
});
rememberEntities(homeAssistant.entities);
provideHomeAssistant({
  state: computed(() => props.home),
  home: computed(() => (props.home === "ready" ? homeAssistant : null)),
  load: async () => undefined,
  renew: async () => undefined,
});
defineSlots<{ default(props: { draft: unknown }): unknown }>();
</script>
<template><slot :draft="draft" /></template>
