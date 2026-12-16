<script setup lang="ts">
import { useI18n } from "vue-i18n";
import type { Runtime } from "@/api/runtime";
import { useFormat } from "@/format";
const { info } = defineProps<{ info: Runtime }>();
const { locale, t } = useI18n();
const { stamp } = useFormat();
const time = (s?: string | null) => (s ? stamp(Date.parse(s)) : "–");
const secs = (s: number | null) =>
  s == null ? "–" : s.toLocaleString(locale.value, { maximumFractionDigits: 2 }) + " s";
function remedy(reason: string) {
  switch (reason) {
    case "timeout":
    case "connection":
      return t("ui.runtimeConnection");
    case "http":
      return t("ui.runtimeService");
    case "limit":
      return t("ui.runtimeLimit");
    case "invalid":
      return t("ui.runtimeInvalid");
    default:
      return t("ui.runtimeSettings");
  }
}
</script>
<template>
  <section class="panel grid grid-cols-1 gap-3">
    <h2>{{ t("ui.runtimeReadiness") }}</h2>
    <p v-if="info.draining" class="callout">
      {{ t("ui.runtimeStopping") }}
    </p>
    <p v-if="info.writable === false || info.save_failed" class="callout">
      {{ t("ui.runtimeSaveFailed") }}
    </p>
    <p v-if="info.settings_unreadable" class="callout">
      {{ t("ui.runtimeUnreadable") }}
    </p>
    <p v-if="info.storage_imported" class="muted">
      {{ t("ui.runtimeImported") }}
    </p>
    <p v-if="info.network_unsupported" class="callout">
      {{ t("ui.runtimeNetwork") }}
    </p>
    <p v-if="info.database_failed" class="callout">
      {{ t("ui.runtimeDatabase") }}
    </p>
    <p v-if="info.storage.restart_required" class="callout">
      {{ t("ui.runtimeRestart") }}
    </p>
    <p v-if="info.utc_fallback" class="callout">
      {{ t("ui.runtimeUtc") }}
    </p>
    <p v-if="info.probe_bound === false" class="callout">
      {{ t("ui.runtimeProbe") }}
    </p>
    <p v-if="info.solar === false || info.dashboard === false" class="callout">
      {{ t("ui.runtimePackage") }}
    </p>
    <dl class="facts rows">
      <div>
        <dt>{{ t("ui.runtimeActive") }}</dt>
        <dd>{{ info.storage.active }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeRequested") }}</dt>
        <dd>{{ info.storage.requested }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimePending") }}</dt>
        <dd>{{ info.storage.pending }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeSaved") }}</dt>
        <dd>{{ time(info.last_save_at) }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeRevision") }}</dt>
        <dd>{{ info.revision }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeQueued") }}</dt>
        <dd>{{ info.queued }}</dd>
      </div>
    </dl>
    <details v-if="info.operations.length">
      <summary>{{ t("ui.runtimeOperations") }}</summary>
      <p v-for="op in info.operations" :key="op.id" class="muted">
        {{ op.operation }} · <code>{{ op.id }}</code> · {{ op.state }} ·
        {{ time(op.finished_at ?? op.accepted_at) }}
      </p>
    </details>
    <details v-for="job in info.jobs" :key="job.name">
      <summary>
        {{ job.name }} ·
        {{ job.failed ? t("ui.runtimeFailed") : job.running ? t("ui.runtimeRunning") : job.runs }}
      </summary>
      <dl class="facts rows">
        <div>
          <dt>{{ t("ui.runtimeInterval") }}</dt>
          <dd>{{ secs(job.interval_s) }}</dd>
        </div>
        <div>
          <dt>{{ t("ui.runtimeLastRun") }}</dt>
          <dd>{{ secs(job.last_seen_s) }}</dd>
        </div>
        <div>
          <dt>{{ t("ui.runtimeDuration") }}</dt>
          <dd>{{ job.runs ? secs(job.last_duration_s) : "–" }}</dd>
        </div>
        <div>
          <dt>{{ t("ui.runtimeDue") }}</dt>
          <dd>{{ secs(job.due_in_s) }}</dd>
        </div>
      </dl>
    </details>
  </section>
  <section class="panel grid grid-cols-1 gap-3">
    <h2>{{ t("ui.runtimeDelivery") }}</h2>
    <dl class="facts rows">
      <div>
        <dt>{{ t("ui.runtimeAcquisition") }}</dt>
        <dd>{{ time(info.last_acquisition_at) }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeMapping") }}</dt>
        <dd>{{ info.mapping_errors ?? "–" }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeDispatch") }}</dt>
        <dd>{{ time(info.last_dispatch_at) }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeDispatchErrors") }}</dt>
        <dd>{{ info.dispatch_errors ?? "–" }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeNotification") }}</dt>
        <dd>{{ time(info.last_notification_at) }}</dd>
      </div>
      <div>
        <dt>{{ t("ui.runtimeMissed") }}</dt>
        <dd>{{ info.missed_notifications ?? 0 }}</dd>
      </div>
    </dl>
    <p class="muted">
      {{ t("ui.runtimeDispatchHint") }}
    </p>
    <div v-for="source in info.providers" :key="source.id">
      <strong>{{ source.id }}</strong> · {{ time(source.updated_at) }}
      <p v-if="source.failure" class="problem">
        {{ source.failure }} · {{ remedy(source.failure) }}
      </p>
    </div>
  </section>
</template>
<style scoped>
section {
  min-width: 0;
  overflow-wrap: anywhere;
}
</style>
