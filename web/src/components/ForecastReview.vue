<script setup lang="ts">
/** Forecast against measurement for the days that have both. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Overview } from "@/api";
import { useFormat } from "@/format";
import { deviation } from "./outlook";

const props = defineProps<{ overview: Overview }>();
const { t } = useI18n();
const { num, shortDate } = useFormat();
const newest = computed(() => [...props.overview.days].reverse());
const shown = computed(() =>
  (["pv", "load"] as const).filter((key) => props.overview.days.some((day) => day[key])),
);
const temperature = computed(() => props.overview.days.some((day) => day.temperature));
const summary = computed(() =>
  shown.value.flatMap((key) => {
    const percent = deviation(props.overview.days, key);
    if (percent === null) return [];
    const size = Math.round(Math.abs(percent));
    const relation = size === 0 ? "same" : percent > 0 ? "more" : "less";
    return [t(`ui.review_${key}_${relation}`, { percent: size })];
  }),
);
</script>

<template>
  <section class="panel grid min-w-0 gap-4">
    <div class="grid gap-1">
      <h2>{{ t("ui.review") }}</h2>
      <p v-for="text in summary" :key="text">{{ text }}</p>
    </div>
    <div class="overflow-x-auto" tabindex="0">
      <table class="data-table whitespace-nowrap">
        <caption>
          {{ t("ui.reviewHint") }}
        </caption>
        <thead>
          <tr>
            <th scope="col" rowspan="2">{{ t("ui.day") }}</th>
            <th v-for="key in shown" :key="key" scope="colgroup" colspan="2" class="num">
              {{ t(key === "pv" ? "ui.solar" : "ui.consumption") }} (kWh)
            </th>
            <th v-if="temperature" scope="col" rowspan="2" class="num">
              {{ t("ui.temperatureError") }}
            </th>
          </tr>
          <tr>
            <template v-for="key in shown" :key="key">
              <th scope="col" class="num">{{ t("ui.forecast") }}</th>
              <th scope="col" class="num">{{ t("ui.measured") }}</th>
            </template>
          </tr>
        </thead>
        <tbody>
          <tr v-for="row in newest" :key="row.day">
            <th scope="row">
              {{ row.day === overview.today ? t("ui.todaySoFar") : shortDate(row.day) }}
            </th>
            <template v-for="key in shown" :key="key">
              <td class="num">{{ num(row[key]?.forecast_kwh, 1) }}</td>
              <td class="num">{{ num(row[key]?.measured_kwh, 1) }}</td>
            </template>
            <td v-if="temperature" class="num">{{ num(row.temperature?.mean_abs_error_k, 1) }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>
