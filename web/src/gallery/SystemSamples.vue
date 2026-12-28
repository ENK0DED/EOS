<script setup lang="ts">
/** Server status and data exchange. */
import ExchangePanel from "@/components/ExchangePanel.vue";
import ReportsPanel from "@/components/ReportsPanel.vue";
import RuntimePanel from "@/components/RuntimePanel.vue";
import type { Runtime } from "@/api/runtime";
import Specimen from "./Specimen.vue";
import { reports, runtime } from "./sample";

const troubled: Runtime = {
  ...runtime,
  draining: true,
  writable: false,
  settings_unreadable: true,
  storage_imported: true,
  network_unsupported: true,
  database_failed: true,
  utc_fallback: true,
  probe_bound: false,
  solar: false,
  storage: { ...runtime.storage, requested: "LMDB", pending: 3, restart_required: true },
};
</script>

<template>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen component="RuntimePanel" source="runtime">
      <div class="grid gap-4"><RuntimePanel :info="runtime" /></div>
    </Specimen>
    <Specimen component="RuntimePanel" title="every problem">
      <div class="grid gap-4"><RuntimePanel :info="troubled" /></div>
    </Specimen>
    <Specimen component="ExchangePanel" source="exchange"><ExchangePanel /></Specimen>
    <Specimen component="ReportsPanel" source="reports"
      ><ReportsPanel :reports="reports"
    /></Specimen>
    <Specimen component="ReportsPanel" title="no failed run">
      <ReportsPanel :reports="[]" />
    </Specimen>
    <Specimen component="ReportsPanel" title="list not loaded">
      <ReportsPanel :reports="null" />
    </Specimen>
  </div>
</template>
