<script setup lang="ts">
/** What the server still needs in the given areas, with a way to the settings. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Readiness } from "@/api";
import { Message } from "@/components/ui/message";
import { useCatalog } from "./catalog";
import { useSettings } from "./context";
import { pathText } from "./draft";
import { areaSections, describeSentence, settingOf } from "./readiness";
import { sectionOf } from "./sections";

const props = defineProps<{
  readiness: Readiness;
  areas: readonly string[];
  /** Name the page of each area, and link to it and to the settings. */
  linked?: boolean;
}>();
const { t } = useI18n();
const { labelOf, labelOfName, providerOf } = useCatalog();
const { draft } = useSettings();
const describe = (texts: readonly string[] | undefined) =>
  (texts ?? []).map((text) => {
    const path = settingOf(text, draft.value);
    return {
      text: describeSentence(text, t, { labelOf, labelOfName, providerOf }),
      to: path && {
        name: "settings",
        params: { section: sectionOf(path) },
        query: { path: pathText(path) },
      },
    };
  });
const entries = computed(() =>
  props.areas
    .map((area) => ({
      area,
      section: areaSections[area],
      todo: describe(props.readiness.areas[area]),
      hints: describe(props.readiness.hints?.[area]),
    }))
    .filter(({ todo, hints }) => todo.length + hints.length > 0),
);
</script>

<template>
  <div v-for="{ area, section, todo, hints } in entries" :key="area" class="grid gap-1.5">
    <RouterLink
      v-if="linked && section"
      :to="{ name: 'settings', params: { section } }"
      class="justify-self-start text-sm font-semibold underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
      >{{ t(`settings.section.${section}`) }}</RouterLink
    >
    <Message v-if="todo.length" tone="warning"
      ><ul class="grid gap-1">
        <li v-for="{ text, to } in todo" :key="text">
          <RouterLink
            v-if="linked && to"
            :to="to"
            class="underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
            >{{ text }}</RouterLink><template v-else>{{ text }}</template>
        </li>
      </ul></Message
    >
    <p v-for="{ text } in hints" :key="text" class="muted">{{ text }}</p>
  </div>
</template>
