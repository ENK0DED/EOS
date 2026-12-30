<script setup lang="ts">
/** What the server still needs in the given areas, with a way to the settings. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Readiness } from "@/api";
import { useCatalog } from "./catalog";
import { areaSections, describeSentence } from "./readiness";

const props = defineProps<{
  readiness: Readiness;
  areas: readonly string[];
  /** Name the settings section of each area and link to it. */
  linked?: boolean;
}>();
const { t } = useI18n();
const { labelOfName } = useCatalog();
const describe = (texts: readonly string[] | undefined) =>
  (texts ?? []).map((text) => describeSentence(text, t, labelOfName));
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
      class="justify-self-start text-sm font-semibold underline"
      >{{ t(`settings.section.${section}`) }}</RouterLink
    >
    <ul v-if="todo.length" class="callout grid gap-1">
      <li v-for="text in todo" :key="text">{{ text }}</li>
    </ul>
    <p v-for="text in hints" :key="text" class="muted">{{ text }}</p>
  </div>
</template>
