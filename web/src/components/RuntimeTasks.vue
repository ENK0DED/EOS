<script setup lang="ts">
/** What the server does in the background and which requests it handled last. */
import { useI18n } from "vue-i18n";
import type { Runtime } from "@/api/runtime";
import { useFormat } from "@/format";

defineProps<{ info: Runtime }>();
const { t, te } = useI18n();
const { num, stamp } = useFormat();
/** A duration in the largest unit that keeps it above one. */
function duration(seconds: number | null) {
  if (seconds === null) return "–";
  if (seconds >= 5400) return `${num(seconds / 3600, seconds % 3600 ? 1 : 0)} h`;
  if (seconds >= 90) return `${num(seconds / 60, 0)} min`;
  const ms = Math.round(seconds * 1000);
  if (seconds > 0 && ms < 1000) return `${num(Math.max(1, ms), 0)} ms`;
  return `${num(seconds, seconds < 10 ? 1 : 0)} s`;
}
/** Newer servers may know tasks and requests that have no name here yet. */
const named = (key: string, name: string) => (te(key) ? t(key) : name);
const at = (time: string | null) => (time ? stamp(Date.parse(time)) : "–");
</script>
<template>
  <div v-if="info.jobs.length" class="overflow-x-auto" tabindex="0">
    <table class="data-table">
      <caption class="sr-only">
        {{ t("ui.runtimeJobs") }}
      </caption>
      <thead>
        <tr>
          <th scope="col">{{ t("ui.runtimeJob") }}</th>
          <th scope="col">{{ t("ui.runtimeState") }}</th>
          <th scope="col" class="num">{{ t("ui.runtimeInterval") }}</th>
          <th scope="col" class="num">{{ t("ui.runtimeLastRun") }}</th>
          <th scope="col" class="num">{{ t("ui.runtimeDuration") }}</th>
          <th scope="col" class="num">{{ t("ui.runtimeDue") }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="job in info.jobs" :key="job.name">
          <th scope="row">{{ named(`ui.job_${job.name}`, job.name) }}</th>
          <td>
            <span v-if="job.failed" class="problem">{{ t("ui.runtimeFailed") }}</span>
            <template v-else-if="job.running">{{ t("ui.runtimeRunning") }}</template>
            <template v-else>{{ t("ui.runtimeRuns", { n: job.runs }, job.runs) }}</template>
          </td>
          <td class="num">{{ duration(job.interval_s) }}</td>
          <td class="num">{{ duration(job.last_seen_s) }}</td>
          <td class="num">{{ job.runs ? duration(job.last_duration_s) : "–" }}</td>
          <td class="num">{{ duration(job.due_in_s) }}</td>
        </tr>
      </tbody>
    </table>
  </div>
  <details v-if="info.operations.length" class="min-w-0">
    <summary>{{ t("ui.runtimeOperations") }}</summary>
    <ul class="grid gap-3">
      <li v-for="op in info.operations" :key="op.id">
        <strong>{{ op.operation }}</strong>
        <small class="hint block"
          >{{ t(`ui.operation_${op.state}`) }}, {{ at(op.finished_at ?? op.accepted_at) }}</small
        >
        <code class="text-xs">{{ op.id }}</code>
      </li>
    </ul>
  </details>
</template>
<style scoped>
/* On phones the table scrolls instead of splitting words. */
.data-table :is(thead th, td) {
  white-space: nowrap;
}
.data-table tbody th {
  min-width: 140px;
  overflow-wrap: normal;
}
</style>
