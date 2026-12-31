<script setup lang="ts">
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useDocumentVisibility, useIntervalFn } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon } from "@hugeicons/core-free-icons";
import { api, isApiError, isNotFound, type Model, type ModelAction, type Models } from "@/api";
import { Button } from "@/components/ui/button";
import { useHome } from "@/state";
import { Message } from "@/components/ui/message";
import HeatingReport from "./HeatingReport.vue";
import ModelPanel from "./ModelPanel.vue";
import PriceForecast from "./PriceForecast.vue";
import WeatherForecast from "./WeatherForecast.vue";

type Operation = { id: Model["id"]; action: ModelAction };
const { t } = useI18n();
const { read, execute, busy, offline } = useHome();
const visibility = useDocumentVisibility();
const snapshot = shallowRef<Models>();
const loading = shallowRef(false);
const failure = shallowRef<string>();
const pending = shallowRef<Operation>();
const completed = shallowRef<Operation>();
const disabled = computed(() => !!busy.value || loading.value || offline.value || !!failure.value);

async function load() {
  if (loading.value || busy.value || visibility.value !== "visible") return;
  loading.value = true;
  try {
    const previous = snapshot.value;
    snapshot.value = await read(api.models());
    failure.value = undefined;
    const id = completed.value?.id;
    const prior = previous?.models.find((row) => row.id === id);
    const current = snapshot.value.models.find((row) => row.id === id);
    if (prior?.state !== "training" || !current || current.state === "error") {
      completed.value = undefined;
    }
  } catch (error) {
    failure.value = isApiError(error) && isNotFound(error) ? "models.unsupported" : "ui.failed";
  } finally {
    loading.value = false;
  }
}

// A return to this page during a write must wait for the resulting snapshot.
watch(
  [visibility, busy],
  () => {
    if (!pending.value) void load();
  },
  { immediate: true },
);
const pollInterval = computed(() =>
  !failure.value && snapshot.value?.models.some((model) => model.state === "training")
    ? 5000
    : 30_000,
);
useIntervalFn(load, pollInterval);

async function confirm(id: Model["id"], action: ModelAction) {
  if (disabled.value || !snapshot.value?.models.find((m) => m.id === id)?.actions.includes(action))
    return;
  completed.value = undefined;
  pending.value = { id, action };
  const result = await execute(api.modelAction(id, action), action);
  if (result) {
    snapshot.value = result;
    completed.value = pending.value;
  } else {
    // A conflict or disconnect can leave the advertised action list out of date.
    await load();
  }
  pending.value = undefined;
}
</script>

<template>
  <div class="page-title line flex-wrap">
    <h1>{{ t("ui.models") }}</h1>
    <Button variant="secondary" :disabled="loading || !!busy" @click="load">
      <HugeiconsIcon
        :icon="RefreshCwIcon"
        :stroke-width="2"
        aria-hidden="true"
        :class="{ 'animate-spin': loading }"
      />
      {{ t(failure ? "ui.retry" : "ui.refresh") }}
    </Button>
  </div>
  <Message v-if="failure" role="alert" tone="error" page>
    {{ t(failure) }} <b v-if="snapshot">{{ t("ui.cached") }}</b>
  </Message>
  <div v-else-if="!snapshot" role="status">
    <span class="sr-only">{{ t("models.loading") }}</span>
    <div class="page-skeleton" aria-hidden="true"><i /><i /></div>
  </div>
  <div v-if="snapshot" class="grid gap-4">
    <PriceForecast :forecast="snapshot.price_forecast" />
    <WeatherForecast :weather="snapshot.weather" />
    <HeatingReport
      v-for="name in snapshot.models.find((m) => m.id === 'thermal')?.zones"
      :zone="name"
      :key="'report-' + name"
    />
    <ModelPanel
      v-for="model in snapshot.models"
      :key="model.id"
      :model="model"
      :disabled="disabled"
      :pending="pending?.id === model.id ? pending.action : undefined"
      :completed="completed?.id === model.id ? completed.action : undefined"
      @confirm="confirm(model.id, $event)"
    />
  </div>
</template>
