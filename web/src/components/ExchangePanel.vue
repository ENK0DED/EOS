<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import { Download04Icon, Upload04Icon, LoaderCircleIcon } from "@hugeicons/core-free-icons";
import { computed, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { Input } from "@ui-sdk/vue/input";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { api } from "@/api";
import { fileLimit, transfer, pages, ranges, rowLimit, type Row } from "@/api/exchange";
import { downloadJson } from "@/download";
import { useProviders } from "@/settings/providernames";
import { fromLocalInput, toIso } from "@/devices/zoned";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Message } from "@/components/ui/message";
import { Button } from "./ui/button";
const { read, execute, refresh, busy, offline, runtime, timezone } = useHome();
const { t } = useI18n();
const { exactStamp } = useFormat();
const { fullName } = useProviders();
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
  ...destinations.value.map((value) => ({ value, label: fullName(value) })),
]);
const disabled = computed(() => working.value || !!busy.value || offline.value);
watch(destinations, (available) => {
  if (target.value && !available.includes(target.value)) target.value = "";
});
const at = (row?: Row) => (row ? exactStamp(Date.parse(row[0])) : "");
let generation = 0;
watch([column, target], () => {
  generation++;
  ready.value = [];
  status.value = "";
  failed.value = false;
});
/** The field gives the time of the home, the server takes an instant. */
function instantOf(local: string) {
  const at = fromLocalInput(local, timezone.value);
  if (at === null) throw new Error(t("devices.reading.problem.time"));
  return toIso(at);
}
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
  status.value = `0 / ${batches.length}`;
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
      status.value = `${t("ui.transferImported")}: ${count}`;
      await refresh();
    } else {
      failed.value = true;
      status.value = [
        `${t("ui.transferConfirmed")}: ${count}`,
        uncertain && `${t("ui.transferVerify")}: ${uncertain.join(" – ")}`,
        `${t("ui.transferUnsent")}: ${unsent}`,
      ]
        .filter(Boolean)
        .join("\n");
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
      bounds = ranges(instantOf(start.value), instantOf(end.value));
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
    const text = JSON.stringify(data);
    if (new Blob([text]).size > fileLimit) throw new Error(t("ui.transferSizeLimit"));
    downloadJson(name, text);
    failed.value = false;
    status.value = `${t("ui.transferExported")}: ${data.length}`;
  } catch (error) {
    status.value = String(error);
    failed.value = true;
  } finally {
    working.value = false;
  }
}
</script>
<template>
  <details>
    <summary>{{ t("ui.transferTitle") }}</summary>
    <form @submit.prevent="download">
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
        <Message v-if="runtime?.utc_fallback">
          {{ t("ui.transferUtc") }}
        </Message>
        <Field :disabled="disabled"
          ><FieldLabel>{{ t("ui.transferStart") }}</FieldLabel
          ><Input class="control" v-model="start" type="datetime-local" required
        /></Field>
        <Field :disabled="disabled"
          ><FieldLabel>{{ t("ui.transferEnd") }}</FieldLabel
          ><Input class="control" v-model="end" type="datetime-local" required
        /></Field>
        <Button type="submit" variant="secondary" class="justify-self-start"
          ><HugeiconsIcon :icon="Download04Icon" :stroke-width="2" aria-hidden="true" />{{
            t("ui.transferDownload")
          }}</Button
        >
        <label
          ><span class="font-semibold">{{ t("ui.transferFile") }}</span>
          <span class="hint"
            >{{ t("ui.transferLimits") }} <code>[["2026-03-01T00:00:00Z", 120]]</code></span
          >
          <input :key="column + target" type="file" accept=".json" @change="preview"
        /></label>
        <template v-if="ready.length">
          <p>{{ t("ui.fromTo", { low: at(ready[0]?.[0]), high: at(ready.at(-1)?.at(-1)) }) }}</p>
          <Button class="justify-self-start" @click="upload"
            ><HugeiconsIcon :icon="Upload04Icon" :stroke-width="2" aria-hidden="true" />{{
              t("ui.transferUpload")
            }}
            ({{ ready.length }})</Button
          >
        </template>
      </fieldset>
    </form>
    <Message
      v-if="status"
      role="status"
      class="mt-3"
      :tone="failed ? 'error' : working ? 'info' : 'success'"
      :busy="working"
      :icon="working ? LoaderCircleIcon : undefined"
    >
      {{ status }}
    </Message>
  </details>
</template>
<style scoped>
fieldset,
label {
  display: grid;
  min-width: 0;
  gap: 20px;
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
  background: var(--secondary-container);
  color: var(--on-secondary-container);
  border: 0;
  border-radius: 24px;
  min-height: 40px;
  padding: 4px 16px;
  margin-inline-end: 8px;
  font-weight: 500;
}
@media (pointer: coarse) {
  input[type="file"]::file-selector-button {
    min-height: 44px;
  }
}
</style>
