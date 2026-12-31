<script setup lang="ts">
/** When readings came in and plans went out, and how often that failed. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Runtime } from "@/api/runtime";
import { useFormat } from "@/format";

const { info } = defineProps<{ info: Runtime }>();
const { t } = useI18n();
const { stamp } = useFormat();
const facts = computed(() => {
  const at = (time?: string | null) => (time ? stamp(Date.parse(time)) : t("ui.notYet"));
  const count = (n?: number) => n ?? t("ui.unavailable");
  return {
    runtimeAcquisition: at(info.last_acquisition_at),
    runtimeMapping: count(info.mapping_errors),
    runtimeDispatch: at(info.last_dispatch_at),
    runtimeDispatchErrors: count(info.dispatch_errors),
    runtimeNotification: at(info.last_notification_at),
    runtimeMissed: count(info.missed_notifications),
  };
});
</script>
<template>
  <dl class="facts rows">
    <div v-for="(value, key) in facts" :key="key">
      <dt>{{ t("ui." + key) }}</dt>
      <dd>{{ value }}</dd>
    </div>
  </dl>
  <p class="muted">{{ t("ui.runtimeDispatchHint") }}</p>
</template>
