<script setup lang="ts">
/** When readings came in and plans went out. Nothing is said about what never happened. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Runtime } from "@/api/runtime";
import { useFormat } from "@/format";

const { info } = defineProps<{ info: Runtime }>();
const { t } = useI18n();
const { stamp } = useFormat();
const facts = computed(() => {
  const at = (time?: string | null) => time && stamp(Date.parse(time));
  return (
    [
      ["runtimeAcquisition", at(info.last_acquisition_at)],
      ["runtimeMapping", info.mapping_errors],
      ["runtimeDispatch", at(info.last_dispatch_at)],
      ["runtimeDispatchErrors", info.dispatch_errors],
      ["runtimeNotification", at(info.last_notification_at)],
      ["runtimeMissed", info.missed_notifications],
    ] as const
  ).flatMap(([key, value]) => (value ? [{ key, value }] : []));
});
</script>
<template>
  <div v-if="facts.length" class="grid gap-3">
    <h3 class="text-sm font-semibold">{{ t("ui.runtimeDelivery") }}</h3>
    <dl class="facts rows">
      <div v-for="{ key, value } in facts" :key="key">
        <dt>{{ t("ui." + key) }}</dt>
        <dd>{{ value }}</dd>
      </div>
    </dl>
    <p class="muted">{{ t("ui.runtimeDispatchHint") }}</p>
  </div>
</template>
