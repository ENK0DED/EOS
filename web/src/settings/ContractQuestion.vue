<script setup lang="ts">
/** Which contract the home has. The answer sets the source of the price and of the fees. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { Message } from "@/components/ui/message";
import AnswerCards from "./AnswerCards.vue";
import { useSettings } from "./context";
import { getAt } from "./draft";
import { contractEdits, contractOf, type Exchange } from "./sources";

const { t } = useI18n();
const { draft, base, disabled, update } = useSettings();
const contract = computed(() => contractOf(draft.value));
/** An answer that sets nothing yet: the country is open, or the contract is not known. */
const asking = shallowRef<"dynamic" | "unknown" | null>(null);
const source = computed(() => String(getAt(draft.value, ["elecprice", "provider"]) ?? ""));
const exchange = computed(() => {
  if (contract.value !== "dynamic") return null;
  return source.value === "ElecPriceEnergyCharts" ? "other" : "germany";
});
const regionOpen = computed(
  () =>
    source.value === "ElecPriceEnergyCharts" &&
    getAt(draft.value, ["elecprice", "energycharts", "bidding_zone"]) === "DE-LU",
);
const answersOf = (names: readonly string[]) =>
  names.map((name) => ({
    value: name,
    label: t(`settings.source.contract.${name}`),
    help: t(`settings.source.contract.${name}Help`),
  }));
const apply = (...answer: Parameters<typeof contractEdits>) =>
  contractEdits(...answer).forEach(([path, value]) => update(path, value));

function choose(answer: string) {
  if (answer === "fixed" || answer === "tibber") {
    asking.value = null;
    apply(draft.value, base.value, answer);
  } else if (answer === "unknown") asking.value = "unknown";
  else if (contract.value === "dynamic") asking.value = null;
  else if (contractOf(base.value) === "dynamic") {
    asking.value = null;
    apply(draft.value, base.value, "dynamic");
  } else asking.value = "dynamic";
}
function live(where: string) {
  asking.value = null;
  if (exchange.value !== where) apply(draft.value, base.value, "dynamic", where as Exchange);
}
</script>
<template>
  <AnswerCards
    :question="t('settings.source.contract.title')"
    :answers="answersOf(['fixed', 'tibber', 'dynamic', 'unknown'])"
    :value="asking ?? (contract === 'own' ? null : contract)"
    :disabled="disabled"
    @choose="choose"
  />
  <Message v-if="asking === 'unknown'" role="status">
    {{ t("settings.source.contract.howToTell") }}
  </Message>
  <AnswerCards
    v-else-if="asking === 'dynamic' || contract === 'dynamic'"
    :question="t('settings.source.contract.where')"
    :answers="answersOf(['germany', 'other'])"
    :value="exchange"
    :disabled="disabled"
    @choose="live"
  />
  <Message v-if="regionOpen" tone="warning">{{
    t("settings.source.contract.checkRegion")
  }}</Message>
  <p v-if="contract === 'own'" class="hint">{{ t("settings.source.contract.own") }}</p>
  <p v-if="contract === 'fixed'" class="muted">{{ t("settings.source.contract.gross") }}</p>
</template>
