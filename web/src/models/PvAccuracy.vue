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
    <table class="w-full text-right" aria-labelledby="pv-accuracy">
      <caption class="text-left text-[13px] text-muted-foreground mt-1 mb-3">
        {{ t("models.pv.sample") }}
      </caption>
      <thead class="max-sm:sr-only">
        <tr>
          <th scope="col" class="text-left">{{ t("models.pv.horizon") }}</th>
          <th scope="col">{{ t("models.pv.model") }}</th>
          <th scope="col">{{ t("models.pv.baseline") }}</th>
          <th scope="col">{{ t("models.pv.change") }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="row in history" :key="row.horizon_minutes">
          <th scope="row" class="text-left">
            {{ row.horizon_minutes }} min
            <span class="block text-[13px] font-normal text-muted-foreground">
              {{ count(row.n, "pairs") }} · {{ count(row.days, "days") }}
            </span>
          </th>
          <td>
            <span aria-hidden="true" class="sm:hidden">{{ t("models.pv.model") }}</span>
            {{ watts.format(row.adaptive_mae_w) }} W
          </td>
          <td>
            <span aria-hidden="true" class="sm:hidden">{{ t("models.pv.baseline") }}</span>
            {{ row.raw_mae_w == null ? t("ui.unavailable") : watts.format(row.raw_mae_w) + " W" }}
          </td>
          <td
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
thead th,
td span {
  color: var(--quiet);
  font-size: 13px;
  font-weight: 550;
}
tbody tr {
  border-top: 1px solid var(--border);
}
th,
td {
  padding-block: 5px;
  font-weight: 600;
}
.lower {
  color: var(--good);
}
.higher {
  color: var(--danger);
}
@media (width < 40rem) {
  tbody tr {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    column-gap: 8px;
  }
  td:first-of-type {
    text-align: left;
  }
  td span {
    display: block;
  }
  td:last-child {
    grid-area: 1 / 2;
  }
}
</style>
