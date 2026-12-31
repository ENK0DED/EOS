<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import { CheckListIcon } from "@hugeicons/core-free-icons";
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { api } from "@/api";
import type { Identification } from "@/api/runtime";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import CheckBox from "@/components/CheckBox.vue";
import { Button } from "@/components/ui/button";
import { useRoomNames } from "@/devices/rooms";
import { Message } from "@/components/ui/message";
import ReasonText from "./ReasonText.vue";
const { zone } = defineProps<{ zone: string }>();
const { read, offline, busy, config, model } = useHome();
const nameOf = useRoomNames();
const { stamp } = useFormat();
const { locale, t } = useI18n();
const show = (n?: number | null) =>
  n == null ? "–" : n.toLocaleString(locale.value, { maximumFractionDigits: 4 });
const result = shallowRef<typeof Identification.Type>();
const confirmed = shallowRef(false),
  working = shallowRef(false),
  failed = shallowRef(false);
/** What the check read, without what the server did not send. */
const facts = computed(() => {
  const { source, channels, start, end, usable, examined, negative, training, validation } =
    result.value ?? {};
  const device = model.value.devices.find(({ id }) => id === source);
  const list: [key: string, value: string | number | null | undefined][] = [
    ["heatingSource", device?.name ?? source],
    ["heatingChannels", channels?.join(", ")],
    [
      "heatingPeriod",
      start && end ? `${stamp(Date.parse(start))} – ${stamp(Date.parse(end))}` : null,
    ],
    ["heatingUsable", examined ? `${show(usable)} / ${show(examined)}` : null],
    ["heatingExcluded", examined ? negative : null],
    ["heatingTraining", validation ? training : null],
    ["heatingValidation", validation || null],
  ];
  return list.flatMap(([key, value]) => (value == null || value === "" ? [] : [{ key, value }]));
});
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
  <section class="panel grid gap-3 text-sm">
    <h2>{{ t("ui.heatingTitle", { zone: nameOf(zone) }) }}</h2>
    <p class="muted">
      {{ t("ui.heatingDescription") }}
    </p>
    <label class="choice"
      ><CheckBox v-model:checked="confirmed" /> {{ t("ui.heatingConfirmation") }}</label
    >
    <Button
      class="justify-self-start"
      variant="secondary"
      :disabled="!confirmed || !!busy || offline || working"
      @click="evaluate"
      ><HugeiconsIcon :icon="CheckListIcon" :stroke-width="2" aria-hidden="true" />{{
        working ? t("ui.heatingChecking") : t("ui.heatingEvaluate")
      }}</Button
    >
    <Message v-if="failed" role="status" tone="error">
      {{ t("ui.heatingFailed") }}
    </Message>
    <div v-if="result" role="status" class="grid gap-2">
      <ReasonText v-if="result.reason" :text="result.reason" class="font-semibold" />
      <dl v-if="facts.length" class="facts rows">
        <div v-for="{ key, value } in facts" :key="key">
          <dt>{{ t("ui." + key) }}</dt>
          <dd :class="{ 'font-mono': key === 'heatingChannels' }">{{ value }}</dd>
        </div>
      </dl>
      <template v-if="result.validation">
        <p class="hint">
          {{ t("ui.heatingMetric") }}
        </p>
        <dl class="facts rows">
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
        <dl class="facts rows">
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
</style>
