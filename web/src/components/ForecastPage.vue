<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon } from "@hugeicons/core-free-icons";
import { useI18n } from "vue-i18n";
import { RouterLink, useRoute, useRouter } from "vue-router";
import { computed, shallowRef, watch } from "vue";
import { api, type Overview } from "@/api";
import { useHome } from "@/state";
import Forecast from "./Forecast.vue";
import ForecastReview from "./ForecastReview.vue";
import PriceOutlook from "./PriceOutlook.vue";
import { metrics, type Metric } from "./chart";
import { Button } from "./ui/button";
const { t } = useI18n();
const route = useRoute();
const router = useRouter();
const { busy, config, plan, pendingRun, read, updateForecast, refresh, offline, missingForecasts } =
  useHome();
/** The shown values are part of the address, so that a link or a reload shows the same. */
const metric = computed<Metric>({
  get: () =>
    (Object.keys(metrics) as Metric[]).find((key) => key === route.query.metric) ?? "power",
  set: (key) =>
    void router.replace({ query: { ...route.query, metric: key === "power" ? undefined : key } }),
});
/** The settings page of each kind of forecast. */
const sections: Record<string, string> = {
  pvforecast: "solar",
  load: "consumption",
  weather: "weather",
};
/** Extra panels: a server that cannot answer leaves them out. */
const overview = shallowRef<Overview | null>(null);
let request = 0;
async function load() {
  const current = ++request;
  const answer = await read(api.predictionOverview()).catch(() => null);
  if (current === request) overview.value = answer;
}
watch([() => plan.value?.id, config], load, { immediate: true });
const done = shallowRef(false);
async function update() {
  done.value = !!(await updateForecast());
  // Some providers may be updated also after a failure, whose message stays.
  await Promise.all([refresh(), load()]);
}
</script>
<template>
  <div class="page-title line flex-wrap">
    <h1>{{ t("ui.forecast") }}</h1>
    <Button
      size="lg"
      variant="outline"
      :disabled="!!busy || offline || !!pendingRun"
      @click="update"
      ><HugeiconsIcon
        :icon="RefreshCwIcon"
        :stroke-width="2"
        aria-hidden="true"
        data-icon="inline-start"
      />{{ t("ui.update") }}</Button
    >
  </div>
  <p v-if="done" role="status" class="notice">{{ t("ui.updated") }}</p>
  <p v-if="missingForecasts.length" class="notice warning">
    <i18n-t keypath="ui.missingForecasts" tag="span" scope="global">
      <template #areas>
        <template v-for="({ area }, index) in missingForecasts" :key="area"
          >{{ index ? ", " : ""
          }}<RouterLink
            class="underline"
            :to="{ name: 'settings', params: { section: sections[area] ?? 'prices' } }"
            >{{ t("ui.area_" + area) }}</RouterLink
          ></template
        >
      </template>
    </i18n-t>
  </p>
  <Forecast v-model:metric="metric" class="panel" large />
  <div
    v-if="overview?.price?.daily.length || overview?.days.length"
    class="mt-5 grid items-start gap-5 lg:grid-cols-2"
  >
    <PriceOutlook v-if="overview.price?.daily.length" :price="overview.price" />
    <ForecastReview v-if="overview.days.length" :overview="overview" />
  </div>
</template>
