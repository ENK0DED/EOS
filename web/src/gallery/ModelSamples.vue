<script setup lang="ts">
/** Local models and the forecasts they support. */
import { onMounted, useTemplateRef } from "vue";
import HeatingReport from "@/models/HeatingReport.vue";
import ModelPanel from "@/models/ModelPanel.vue";
import PriceForecast from "@/models/PriceForecast.vue";
import ReasonText from "@/models/ReasonText.vue";
import WeatherForecast from "@/models/WeatherForecast.vue";
import HomeState from "./HomeState.vue";
import Specimen from "./Specimen.vue";
import { clickAll } from "./act";
import { models, prices, weathers } from "./sample";

const archive = {
  ...models.ready,
  coverage: [
    ...models.ready.coverage,
    { code: "archive_allocation", label: "Archive size", value: 12_400_000, unit: "bytes" },
  ],
};
const broken = { read: () => Promise.reject(new Error("The server did not answer.")) };

/** Only German has other words than the server, so only there the second one differs. */
const reasons = ["Fitting price models from local history.", "A sentence of a newer server."];

const evaluated = useTemplateRef("evaluated");
const failed = useTemplateRef("failed");
// The result only exists after a click on the confirmed report.
onMounted(() => {
  for (const report of [evaluated.value, failed.value])
    void clickAll(report, '[data-slot="checkbox"]', '[data-slot="button"]');
});
</script>

<template>
  <Specimen
    v-for="(model, state) in models"
    :key="state"
    component="ModelPanel"
    :title="state"
    :source="'model ' + state"
  >
    <ModelPanel :model="model" :disabled="false" />
  </Specimen>
  <Specimen component="ModelPanel" title="ready, with the size of its archive">
    <ModelPanel :model="archive" :disabled="false" />
  </Specimen>
  <Specimen component="ModelPanel" title="action running">
    <ModelPanel :model="models.ready" disabled pending="retrain" />
  </Specimen>
  <Specimen component="ModelPanel" title="action finished" source="model done">
    <ModelPanel :model="models.ready" :disabled="false" completed="reset" />
  </Specimen>
  <Specimen component="ReasonText" title="known, new to this page" panel>
    <div class="grid gap-3">
      <ReasonText v-for="text in reasons" :key="text" :text="text" />
    </div>
  </Specimen>
  <Specimen component="PriceForecast" source="prices"
    ><PriceForecast :forecast="prices"
  /></Specimen>
  <Specimen component="PriceForecast" title="without a provider">
    <PriceForecast
      :forecast="{
        ...prices,
        provider: null,
        uses_price_history: false,
        keep_history: false,
        last_fit: null,
        benchmark: [],
      }"
    />
  </Specimen>
  <Specimen
    v-for="(weather, state) in weathers"
    :key="state"
    component="WeatherForecast"
    :title="state"
    :source="'weather ' + state"
  >
    <WeatherForecast :weather="weather" />
  </Specimen>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen component="HeatingReport"><HeatingReport zone="living" /></Specimen>
    <Specimen component="HeatingReport" title="evaluated" source="heating">
      <div ref="evaluated"><HeatingReport zone="living" /></div>
    </Specimen>
    <Specimen component="HeatingReport" title="failed">
      <div ref="failed">
        <HomeState :changes="broken"><HeatingReport zone="living" /></HomeState>
      </div>
    </Specimen>
  </div>
</template>
