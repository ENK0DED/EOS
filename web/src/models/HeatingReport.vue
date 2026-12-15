<script setup lang="ts">
import { shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { api } from "@/api";
import type { Identification } from "@/api/runtime";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import CheckBox from "@/components/CheckBox.vue";
import { Button } from "@/components/ui/button";
const { zone } = defineProps<{ zone: string }>();
const { read, offline, busy, config } = useHome();
const { stamp } = useFormat();
const { locale, t } = useI18n();
const show = (n?: number | null) =>
  n == null ? "–" : n.toLocaleString(locale.value, { maximumFractionDigits: 4 });
const result = shallowRef<typeof Identification.Type>();
const confirmed = shallowRef(false),
  working = shallowRef(false),
  failed = shallowRef(false);
let generation = 0;
watch(
  () =>
    [
      zone,
      JSON.stringify([config.value?.thermal, config.value?.devices, config.value?.measurement]),
      confirmed.value,
    ].join("/"),
  () => {
    generation++;
    result.value = undefined;
    failed.value = false;
  },
);
async function evaluate() {
  if (!confirmed.value || working.value) return;
  const request = ++generation;
  working.value = true;
  failed.value = false;
  result.value = undefined;
  try {
    const response = await read(api.identify(zone));
    if (request === generation && response.zone === zone) result.value = response;
  } catch {
    if (request === generation) failed.value = true;
  } finally {
    working.value = false;
  }
}
</script>
<template>
  <section class="panel grid gap-3">
    <h2>{{ t("ui.heatingTitle") }} · {{ zone }}</h2>
    <p>
      {{ t("ui.heatingDescription") }}
    </p>
    <label class="choice"
      ><CheckBox v-model:checked="confirmed" /> {{ t("ui.heatingConfirmation") }}</label
    >
    <Button
      class="justify-self-start"
      variant="outline"
      :disabled="!confirmed || !!busy || offline || working"
      @click="evaluate"
      >{{ working ? t("ui.heatingChecking") : t("ui.heatingEvaluate") }}</Button
    >
    <p v-if="failed" role="status">
      {{ t("ui.heatingFailed") }}
    </p>
    <div v-if="result" role="status" class="grid gap-2">
      <strong v-if="result.reason">{{ result.reason }}</strong>
      <p v-if="result.source">{{ result.source }} · {{ result.channels?.join(" · ") }}</p>
      <p v-if="result.start && result.end">
        {{ stamp(Date.parse(result.start)) }} – {{ stamp(Date.parse(result.end)) }}
      </p>
      <p v-if="result.examined">
        {{ t("ui.heatingUsable") }} · {{ result.usable }} / {{ result.examined }} ·
        {{ t("ui.heatingExcluded") }} ·
        {{ result.negative }}
      </p>
      <template v-if="result.validation">
        <p>
          {{ t("ui.heatingTraining") }} · {{ result.training }} · {{ t("ui.heatingValidation") }} ·
          {{ result.validation }}
        </p>
        <p>
          {{ t("ui.heatingMetric") }}
        </p>
        <dl>
          <div>
            <dt>{{ t("ui.heatingCandidate") }}</dt>
            <dd>{{ show(result.candidate) }} K</dd>
          </div>
          <div>
            <dt>{{ t("ui.heatingConfigured") }}</dt>
            <dd>{{ result.configured == null ? "–" : show(result.configured) + " K" }}</dd>
          </div>
          <div>
            <dt>{{ t("ui.heatingPersistence") }}</dt>
            <dd>{{ show(result.persistence) }} K</dd>
          </div>
        </dl>
      </template>
      <details v-if="result.parameters">
        <summary>{{ t("ui.heatingParameters") }}</summary>
        <dl>
          <div>
            <dt>{{ t("ui.heatingLoss") }}</dt>
            <dd>{{ show(result.parameters.loss) }} /h</dd>
          </div>
          <div>
            <dt>{{ t("ui.heatingExchange") }}</dt>
            <dd>{{ show(result.parameters.exchange) }} /h</dd>
          </div>
          <div>
            <dt>{{ t("ui.heatingCapacity") }}</dt>
            <dd>{{ show(result.parameters.capacity_ratio) }}</dd>
          </div>
          <div>
            <dt>{{ t("ui.heatingGain") }}</dt>
            <dd>{{ show(result.parameters.gain) }} K/kWh</dd>
          </div>
        </dl>
      </details>
    </div>
  </section>
</template>
<style scoped>
section {
  min-width: 0;
  overflow-wrap: anywhere;
}
dl > div {
  display: flex;
  justify-content: space-between;
  gap: 12px;
}
dd {
  font-variant-numeric: tabular-nums;
}
</style>
