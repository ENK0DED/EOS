<script setup lang="ts">
import { RefreshCw } from "@lucide/vue";
import { useI18n } from "vue-i18n";
import { useRoute } from "vue-router";
import { shallowRef } from "vue";
import { Effect } from "effect";
import { api } from "@/api";
import { useHome } from "@/state";
import Forecast from "./Forecast.vue";
import { Button } from "./ui/button";
const { t } = useI18n();
const route = useRoute();
const { busy, execute, refresh, offline, missingProviders } = useHome();
const done = shallowRef(false);
async function update() {
  done.value = !!(await execute(
    api.update(undefined, { forceUpdate: true }).pipe(Effect.as(true)),
    "forecast",
  ));
  if (done.value) await refresh();
}
</script>
<template>
  <div class="page-title line flex-wrap">
    <h1>{{ t("ui.forecast") }}</h1>
    <Button size="lg" variant="outline" :disabled="!!busy || offline" @click="update"
      ><RefreshCw data-icon="inline-start" />{{ t("ui.update") }}</Button
    >
  </div>
  <p v-if="done" role="status" class="notice">{{ t("ui.updated") }}</p>
  <p v-if="missingProviders.length" class="notice warning">
    {{ t("ui.noSeries", { names: missingProviders.join(", ") }) }}
  </p>
  <Forecast class="panel" large :initial="String(route.query.metric ?? '')" />
</template>
