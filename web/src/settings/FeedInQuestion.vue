<script setup lang="ts">
/** What the home gets for electricity it feeds into the grid. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import AnswerCards from "./AnswerCards.vue";
import { useSettings } from "./context";
import { getAt } from "./draft";
import { feedInEdits, feedInOf, type Exchange } from "./sources";

const { t } = useI18n();
const { draft, base, disabled, update } = useSettings();
const feedIn = computed(() => feedInOf(draft.value));
const asking = shallowRef(false);
const exchange = computed(() => {
  if (feedIn.value !== "exchange") return null;
  const source = getAt(draft.value, ["feedintariff", "provider"]);
  if (source === "FeedInTariffEnergyCharts") return "other";
  return source === "FeedInTariffTibber" ? null : "germany";
});
const cards = (area: string, names: readonly string[]) =>
  names.map((name) => ({
    value: name,
    label: t(`settings.source.${area}.${name}`),
    help: t(`settings.source.${area}.${name}Help`),
  }));
const apply = (...answer: Parameters<typeof feedInEdits>) =>
  feedInEdits(...answer).forEach(([path, value]) => update(path, value));
function choose(answer: string) {
  const stored = feedInOf(base.value) === "exchange";
  asking.value = answer === "exchange" && feedIn.value !== "exchange" && !stored;
  if (answer === "fixed" || answer === "none") apply(draft.value, base.value, answer);
  else if (stored && feedIn.value !== "exchange") apply(draft.value, base.value, "exchange");
}
function live(where: string) {
  asking.value = false;
  if (exchange.value !== where) apply(draft.value, base.value, "exchange", where as Exchange);
}
</script>
<template>
  <AnswerCards
    :question="t('settings.source.feedIn.title')"
    :answers="cards('feedIn', ['fixed', 'exchange', 'none'])"
    :value="asking ? 'exchange' : feedIn === 'own' ? null : feedIn"
    :disabled="disabled"
    @choose="choose"
  />
  <AnswerCards
    v-if="asking || feedIn === 'exchange'"
    :question="t('settings.source.contract.where')"
    :answers="cards('contract', ['germany', 'other'])"
    :value="exchange"
    :disabled="disabled"
    @choose="live"
  />
  <p v-if="feedIn === 'own'" class="hint">{{ t("settings.source.feedIn.own") }}</p>
</template>
