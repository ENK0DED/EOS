<script setup lang="ts">
/** Server status and data exchange. */
import ExchangePanel from "@/components/ExchangePanel.vue";
import ReportsPanel from "@/components/ReportsPanel.vue";
import DeliveryFacts from "@/components/DeliveryFacts.vue";
import RuntimeNotes from "@/components/RuntimeNotes.vue";
import RuntimeTasks from "@/components/RuntimeTasks.vue";
import TechnicalDetail from "@/components/TechnicalDetail.vue";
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
    <Specimen component="RuntimeNotes" title="every problem">
      <div class="panel grid gap-4"><RuntimeNotes :info="troubled" /></div>
    </Specimen>
    <Specimen component="RuntimeTasks" source="runtime">
      <div class="panel grid gap-4"><RuntimeTasks :info="runtime" /></div>
    </Specimen>
    <Specimen component="DeliveryFacts">
      <div class="panel"><DeliveryFacts :info="runtime" /></div>
    </Specimen>
    <Specimen component="TechnicalDetail" title="closed, open" panel>
      <TechnicalDetail text="The sentence of the server." />
      <TechnicalDetail text="The sentence of the server." open />
    </Specimen>
    <Specimen component="ExchangePanel" source="exchange">
      <div class="panel"><ExchangePanel /></div>
    </Specimen>
    <Specimen component="ReportsPanel" source="reports">
      <div class="panel"><ReportsPanel :reports="reports" /></div>
    </Specimen>
    <Specimen component="ReportsPanel" title="no failed run">
      <div class="panel"><ReportsPanel :reports="[]" /></div>
    </Specimen>
    <Specimen component="ReportsPanel" title="list not loaded">
      <div class="panel"><ReportsPanel :reports="null" /></div>
    </Specimen>
  </div>
</template>
