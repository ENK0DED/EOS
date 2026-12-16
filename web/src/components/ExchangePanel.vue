<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { Input } from "@ui-sdk/vue/input";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { api } from "@/api";
import { fileLimit, transfer, pages, ranges, rowLimit, type Row } from "@/api/exchange";
import { useHome } from "@/state";
import { Button } from "./ui/button";
const { read, execute, refresh, busy, offline, runtime } = useHome();
const { t } = useI18n();
const column = ref(""),
  target = ref(""),
  start = ref(""),
  end = ref(""),
  status = ref(""),
  failed = ref(false);
const working = ref(false),
  ready = shallowRef<Row[][]>([]);
const destinations = computed(
  () =>
    runtime.value?.provider_capabilities
      ?.filter((source) => source.enabled && source.import)
      .map((source) => source.id) ?? [],
);
const options = computed(() => [
  { value: "", label: t("ui.transferMeasurement") },
  ...destinations.value.map((value) => ({ value, label: value })),
]);
const disabled = computed(() => working.value || !!busy.value || offline.value);
watch(destinations, (available) => {
  if (target.value && !available.includes(target.value)) target.value = "";
});
let generation = 0;
watch([column, target], () => {
  generation++;
  ready.value = [];
  status.value = "";
  failed.value = false;
});
function key() {
  const name = column.value.trim();
  if (!/^[a-zA-Z0-9_.-]{1,128}$/.test(name)) throw new Error(t("ui.transferInvalidKey"));
  return name;
}
async function preview(event: Event) {
  const file = (event.target as HTMLInputElement).files?.[0];
  ready.value = [];
  status.value = "";
  failed.value = false;
  const current = ++generation;
  if (!file) return;
  try {
    key();
    if (file.size > fileLimit) throw new Error(t("ui.transferTooLarge"));
    const rows = pages(JSON.parse(await file.text()));
    if (generation === current) ready.value = rows;
  } catch (error) {
    if (generation === current) {
      status.value = String(error);
      failed.value = true;
    }
  }
}
async function upload() {
  const batches = ready.value;
  const name = key(),
    provider = target.value || undefined;
  ready.value = [];
  working.value = true;
  failed.value = false;
  status.value = "0 / " + batches.length;
  try {
    const { confirmed, uncertain, unsent } = await transfer(
      batches,
      (rows) => api.importPage(name, rows, provider),
      execute,
      (done) => {
        status.value = done + " / " + batches.length;
      },
    );
    const count = confirmed + " / " + batches.length;
    if (confirmed === batches.length) {
      status.value = t("ui.transferImported") + " · " + count;
      await refresh();
    } else {
      failed.value = true;
      status.value = [
        t("ui.transferConfirmed") + " · " + count,
        uncertain && t("ui.transferVerify") + " " + uncertain.join(" – "),
        t("ui.transferUnsent") + " " + unsent,
      ]
        .filter(Boolean)
        .join(" · ");
    }
  } finally {
    working.value = false;
  }
}
async function download() {
  working.value = true;
  failed.value = false;
  try {
    const name = key(),
      bounds = ranges(start.value, end.value);
    const rows: unknown[] = [];
    for (const [i, [from, to]] of bounds.entries()) {
      status.value = i + 1 + " / " + bounds.length;
      const series = await read(
        (target.value ? api.prediction : api.measurement)(name, from, to, { processing: "raw" }),
      );
      for (const [at, n] of Object.entries(series.data)) {
        if (rows.length >= rowLimit) throw new Error(t("ui.transferRowLimit"));
        rows.push([at, n]);
      }
    }
    const data = rows.length ? pages(rows).flat() : [];
    const file = new Blob([JSON.stringify(data)], { type: "application/json" });
    if (file.size > fileLimit) throw new Error(t("ui.transferSizeLimit"));
    const link = document.createElement("a");
    link.href = URL.createObjectURL(file);
    link.download = name + ".json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    failed.value = false;
    status.value = t("ui.transferExported") + " · " + data.length;
  } catch (error) {
    status.value = String(error);
    failed.value = true;
  } finally {
    working.value = false;
  }
}
</script>
<template>
  <section class="panel">
    <details>
      <summary>{{ t("ui.transferTitle") }}</summary>
      <fieldset :disabled="disabled">
        <p class="muted">
          {{ t("ui.transferInstructions") }}
        </p>
        <Field :disabled="disabled"
          ><FieldLabel>{{ t("ui.transferDestination") }}</FieldLabel
          ><Select v-model="target"><SelectOptions :options="options" /></Select
        ></Field>
        <Field :disabled="disabled"
          ><FieldLabel>{{ t("ui.transferColumn") }}</FieldLabel
          ><Input class="control" v-model="column" placeholder="load0_emr"
        /></Field>
        <p v-if="runtime?.utc_fallback" class="callout">
          {{ t("ui.transferUtc") }}
        </p>
        <Field :disabled="disabled"
          ><FieldLabel>{{ t("ui.transferStart") }}</FieldLabel
          ><Input class="control" v-model="start" placeholder="2026-03-01T00:00:00Z"
        /></Field>
        <Field :disabled="disabled"
          ><FieldLabel>{{ t("ui.transferEnd") }}</FieldLabel
          ><Input class="control" v-model="end" placeholder="2026-04-01T00:00:00Z"
        /></Field>
        <Button variant="outline" @click="download">{{ t("ui.transferDownload") }}</Button>
        <label
          >{{ t("ui.transferFile") }} · 16 MiB ·
          {{ t("ui.transferRows") }}
          <code>[["2026-03-01T00:00:00Z", 120]]</code>
          <input :key="column + target" type="file" accept=".json" @change="preview"
        /></label>
        <template v-if="ready.length">
          <p>{{ ready[0]?.[0]?.[0] }} – {{ ready.at(-1)?.at(-1)?.[0] }}</p>
          <Button @click="upload">{{ t("ui.transferUpload") }} ({{ ready.length }})</Button>
        </template>
      </fieldset>
      <p role="status" v-if="status" class="mt-3" :class="failed ? 'problem' : 'status'">
        {{ status }}
      </p>
    </details>
  </section>
</template>
<style scoped>
fieldset,
label {
  display: grid;
  min-width: 0;
  gap: 8px;
  margin-top: 12px;
}
input[type="file"]:enabled {
  cursor: pointer;
}
input[type="file"] {
  max-width: 100%;
  min-width: 0;
}
input[type="file"]::file-selector-button {
  cursor: inherit;
  background: var(--muted);
  color: var(--foreground);
  border: 1px solid var(--control-edge);
  border-radius: 8px;
  padding: 6px 12px;
  margin-inline-end: 8px;
  font-weight: 500;
}
</style>
