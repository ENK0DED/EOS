<script setup lang="ts">
/** What the server reports about itself and needs a look. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { Runtime } from "@/api/runtime";
import { Message } from "@/components/ui/message";

const { info } = defineProps<{ info: Runtime }>();
const { t } = useI18n();
const notes = computed(() =>
  [
    info.draining && "runtimeStopping",
    (info.writable === false || info.save_failed) && "runtimeSaveFailed",
    info.settings_unreadable && "runtimeUnreadable",
    info.network_unsupported && "runtimeNetwork",
    info.database_failed && "runtimeDatabase",
    info.storage.restart_required && "runtimeRestart",
    info.utc_fallback && "runtimeUtc",
    info.probe_bound === false && "runtimeProbe",
    (info.solar === false || info.dashboard === false) && "runtimePackage",
  ].filter((key) => typeof key === "string"),
);
</script>
<template>
  <div v-if="notes.length" class="mb-3 grid gap-2">
    <Message v-for="key in notes" :key="key" tone="warning">{{ t("ui." + key) }}</Message>
  </div>
  <p v-if="info.storage_imported" class="muted">{{ t("ui.runtimeImported") }}</p>
</template>
