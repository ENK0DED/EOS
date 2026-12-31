<script setup lang="ts">
/** What a kilowatt-hour costs in the end, with an exchange price as an example. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import NumberField from "./NumberField.vue";
import { useCurrency, useSettings } from "./context";
import { billOf } from "./sources";
import { toShown, toStored, unitOf } from "./units";

const { t, locale } = useI18n();
const { draft, disabled } = useSettings();
const currency = useCurrency();
const unit = computed(() => unitOf({ input: "price" }, {}, null, currency.value));
/** A usual price on the exchange in the last years [amount/kWh]. */
const exchange = shallowRef<number | null>(0.094);
const bill = computed(() => billOf(draft.value, exchange.value ?? 0));
const amount = (value: number) =>
  `${value.toLocaleString(locale.value, { maximumFractionDigits: 2 })}`;
function range([from, to]: readonly [number, number], name: string) {
  const [low, high] = [amount(from), amount(to)];
  return `${low === high ? low : t("settings.source.range", { from: low, to: high })} ${name}`;
}
const price = ([from, to]: readonly [number, number]) =>
  range([toShown(from, unit.value), toShown(to, unit.value)], unit.value.unit);
</script>
<template>
  <section class="bill">
    <h4>{{ t("settings.source.bill.title") }}</h4>
    <NumberField
      :label="t('settings.source.bill.exchange')"
      :unit="unit.unit"
      :value="exchange === null ? null : toShown(exchange, unit)"
      :disabled="disabled"
      @change="(next) => (exchange = next === null ? null : toStored(next, unit))"
    />
    <dl v-if="bill" class="facts rows" aria-live="polite">
      <div>
        <dt>{{ t("settings.source.bill.fees") }}</dt>
        <dd>+ {{ price(bill.fee) }}</dd>
      </div>
      <div>
        <dt>{{ t("settings.source.bill.percent") }}</dt>
        <dd>+ {{ range(bill.percent, "%") }}</dd>
      </div>
      <div class="total">
        <dt>{{ t("settings.source.bill.total") }}</dt>
        <dd>{{ price(bill.total) }}</dd>
      </div>
    </dl>
    <p v-else class="muted">{{ t("settings.source.bill.varies") }}</p>
    <p v-if="bill" class="hint">{{ t("settings.source.bill.compare") }}</p>
  </section>
</template>
<style scoped>
.bill {
  display: grid;
  gap: 10px;
  min-width: 0;
  padding: 14px 16px;
  border-radius: 12px;
  background: var(--surface-container);
}
h4 {
  font-size: 1rem;
  font-weight: 600;
}
.facts.rows .total :is(dt, dd) {
  color: var(--on-surface);
  font-size: 1rem;
  font-weight: 600;
}
dd {
  font-variant-numeric: tabular-nums;
}
</style>
