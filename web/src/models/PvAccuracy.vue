<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Model } from "@/api";
import { modelUnit } from "./messages";

type History = NonNullable<Model["accuracy_history"]>;
defineProps<{ history: History }>();
const { t, locale } = useI18n();
const watts = computed(() => new Intl.NumberFormat(locale.value, { maximumSignificantDigits: 5 }));
const percent = computed(
  () => new Intl.NumberFormat(locale.value, { style: "percent", maximumFractionDigits: 1 }),
);
function count(value: number, unit: string) {
  return `${value.toLocaleString(locale.value)}\u00a0${modelUnit(unit, value, locale.value)}`;
}

function change({ raw_mae_w: raw, adaptive_mae_w: model }: History[number]) {
  if (raw == null) return t("ui.unavailable");
  if (model === raw) return t("models.pv.same");
  if (raw === 0) return t("models.pv.higher", { amount: `${watts.value.format(model)} W` });
  const fraction = Math.abs(raw - model) / raw;
  const amount =
    fraction < 0.001 ? "<" + percent.value.format(0.001) : percent.value.format(fraction);
  return t(model < raw ? "models.pv.lower" : "models.pv.higher", { amount });
}
</script>

<template>
  <div class="border-t pt-3">
    <h3 id="pv-accuracy" class="font-semibold">{{ t("models.pv.retained") }}</h3>
    <table class="data-table mt-1" aria-labelledby="pv-accuracy">
      <caption>
        {{ t("models.pv.sample") }}
      </caption>
      <thead class="max-sm:sr-only">
        <tr>
          <th scope="col">{{ t("models.pv.horizon") }}</th>
          <th scope="col" class="num">{{ t("models.pv.model") }}</th>
          <th scope="col" class="num">{{ t("models.pv.baseline") }}</th>
          <th scope="col" class="num">{{ t("models.pv.change") }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="row in history" :key="row.horizon_minutes">
          <th scope="row">
            {{ row.horizon_minutes }} min
            <span class="hint block">
              {{ count(row.n, "pairs") }}, {{ count(row.days, "days") }}
            </span>
          </th>
          <td class="num">
            <span aria-hidden="true" class="sm:hidden">{{ t("models.pv.model") }}</span>
            {{ watts.format(row.adaptive_mae_w) }} W
          </td>
          <td class="num">
            <span aria-hidden="true" class="sm:hidden">{{ t("models.pv.baseline") }}</span>
            {{ row.raw_mae_w == null ? t("ui.unavailable") : watts.format(row.raw_mae_w) + " W" }}
          </td>
          <td
            class="num"
            :class="{
              lower: row.raw_mae_w != null && row.adaptive_mae_w < row.raw_mae_w,
              higher: row.raw_mae_w != null && row.adaptive_mae_w > row.raw_mae_w,
            }"
          >
            {{ change(row) }}
          </td>
        </tr>
      </tbody>
    </table>
  </div>
</template>

<style scoped>
.lower {
  color: var(--success);
}
.higher {
  color: var(--error);
}
@media (width < 600px) {
  tbody tr {
    border-top: 1px solid var(--outline-variant);
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    column-gap: 8px;
  }
  .data-table tbody :is(th, td) {
    border-top: 0;
  }
  td:first-of-type {
    text-align: start;
  }
  td span {
    display: block;
    color: var(--on-surface-variant);
  }
  td:last-child {
    grid-area: 1 / 2;
  }
}
</style>
