<script setup lang="ts">
/** Whether the home has solar panels. Without them, Wattwerk plans with a forecast of zeros. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon } from "@hugeicons/core-free-icons";
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import AnswerCards from "./AnswerCards.vue";
import { useSettings } from "./context";
import { getAt } from "./draft";
import {
  forecastHours,
  hasNoPanels,
  hasOwnForecast,
  hoursWithoutPanels,
  withoutPanels,
  withPanels,
  type Edit,
} from "./sources";

const { t } = useI18n();
const { draft, base, disabled, update } = useSettings();
const none = computed(() => hasNoPanels(draft.value));
/** Says yes before a source is chosen. */
const yes = shallowRef(false);
const answer = computed(() => {
  if (none.value) return "no";
  return yes.value || sides.value || getAt(draft.value, ["pvforecast", "provider"]) ? "yes" : null;
});
const hours = computed(() => forecastHours(draft.value));
const covered = computed(() => hoursWithoutPanels(draft.value) ?? 0);
const sides = computed(() => {
  const planes = getAt(draft.value, ["pvforecast", "planes"]);
  return Array.isArray(planes) ? planes.length : 0;
});
const apply = (edits: readonly Edit[]) => edits.forEach(([path, value]) => update(path, value));
const zeros = () => apply(withoutPanels(draft.value, base.value));
function choose(next: string) {
  yes.value = next === "yes";
  if (next === "no") zeros();
  else if (none.value) apply(withPanels(draft.value, base.value));
}
const answers = computed(() =>
  ["yes", "no"].map((name) => ({
    value: name,
    label: t(`settings.source.panels.${name}`),
    help: t(`settings.source.panels.${name}Help`),
  })),
);
</script>
<template>
  <AnswerCards
    :question="t('settings.source.panels.title')"
    :answers="answers"
    :value="answer"
    :disabled="disabled"
    @choose="choose"
  />
  <template v-if="none">
    <Message v-if="covered < hours" role="alert" tone="warning">
      <p>{{ t("settings.source.panels.short", { n: covered, hours }) }}</p>
      <template #actions>
        <Button variant="secondary" size="sm" :disabled="disabled" @click="zeros"
          ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.panels.extend", { hours })
          }}</Button
        >
      </template></Message
    >
    <p v-else class="muted">{{ t("settings.source.panels.done", { n: covered }) }}</p>
    <p v-if="sides" class="hint">
      {{ t("settings.source.panels.sidesStay", { n: sides }, sides) }}
    </p>
    <p class="hint">
      {{
        t("settings.source.panels.feedIn", {
          page: t("settings.section.prices"),
          answer: t("settings.source.feedIn.none"),
        })
      }}
    </p>
  </template>
  <p v-else-if="hasOwnForecast(draft)" class="hint">{{ t("settings.source.panels.replaces") }}</p>
</template>
