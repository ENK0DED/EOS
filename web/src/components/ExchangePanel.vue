<script setup lang="ts">
import { computed, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Effect } from "effect";
import { api } from "@/api";
import { fileLimit, pages, ranges, rowLimit, type Row } from "@/api/exchange";
import { useHome } from "@/state";
import { Button } from "./ui/button";
const { read, execute, refresh, busy, offline, runtime } = useHome();
const { locale } = useI18n();
const l = (en: string, de: string) => (locale.value === "de" ? de : en);
const column = ref(""),
  target = ref(""),
  start = ref(""),
  end = ref(""),
  status = ref("");
const working = ref(false),
  ready = shallowRef<Row[][]>([]);
const destinations = computed(
  () =>
    runtime.value?.provider_capabilities
      ?.filter((source) => source.enabled && source.import)
      .map((source) => source.id) ?? [],
);
watch(destinations, (available) => {
  if (target.value && !available.includes(target.value)) target.value = "";
});
let generation = 0;
watch([column, target], () => {
  generation++;
  ready.value = [];
  status.value = "";
});
function key() {
  const name = column.value.trim();
  if (!/^[a-zA-Z0-9_.-]{1,128}$/.test(name))
    throw new Error(
      l(
        "Key must have 1–128 letters, digits, dots, underscores or hyphens.",
        "Schlüssel mit 1–128 Buchstaben, Ziffern, Punkten, Unter- oder Bindestrichen angeben.",
      ),
    );
  return name;
}
async function preview(event: Event) {
  const file = (event.target as HTMLInputElement).files?.[0];
  ready.value = [];
  status.value = "";
  if (!file) return;
  const current = ++generation;
  try {
    key();
    if (file.size > fileLimit)
      throw new Error(
        l("File exceeds 16 MiB. Split it by month.", "Datei über 16 MiB. Nach Monaten aufteilen."),
      );
    const rows = pages(JSON.parse(await file.text()));
    if (generation === current) ready.value = rows;
  } catch (error) {
    if (generation === current) status.value = String(error);
  }
}
async function upload() {
  const batches = ready.value;
  const name = key(),
    provider = target.value || undefined;
  ready.value = [];
  working.value = true;
  let done = 0;
  try {
    const ok = await execute(
      Effect.forEach(
        batches,
        (rows) =>
          api.importPage(name, rows, provider).pipe(
            Effect.tap(() =>
              Effect.sync(() => {
                status.value = ++done + " / " + batches.length;
              }),
            ),
          ),
        { concurrency: 1 },
      ).pipe(Effect.as(true)),
      "import",
    );
    if (ok) {
      status.value = l("Imported", "Importiert") + " · " + done + " / " + batches.length;
      await refresh();
    } else
      status.value =
        l("Confirmed pages", "Bestätigte Seiten") +
        " · " +
        done +
        " / " +
        batches.length +
        " · " +
        l("Check data from", "Daten prüfen ab") +
        " " +
        batches[done]?.[0]?.[0];
  } finally {
    working.value = false;
  }
}
async function download() {
  working.value = true;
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
        if (rows.length >= rowLimit)
          throw new Error(
            l(
              "Over 200,000 rows. Export a shorter range.",
              "Über 200.000 Zeilen. Kürzeren Zeitraum wählen.",
            ),
          );
        rows.push([at, n]);
      }
    }
    const data = rows.length ? pages(rows).flat() : [];
    const file = new Blob([JSON.stringify(data)], { type: "application/json" });
    if (file.size > fileLimit)
      throw new Error(
        l("Over 16 MiB. Export a shorter range.", "Über 16 MiB. Kürzeren Zeitraum wählen."),
      );
    const link = document.createElement("a");
    link.href = URL.createObjectURL(file);
    link.download = name + ".json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    status.value = l("Exported values", "Exportierte Werte") + " · " + data.length;
  } catch (error) {
    status.value = String(error);
  } finally {
    working.value = false;
  }
}
</script>
<template>
  <section class="panel">
    <details>
      <summary>{{ l("Transfer numeric readings", "Zahlenwerte übertragen") }}</summary>
      <fieldset :disabled="working || !!busy || offline">
        <p>
          {{
            l(
              "Export by key. For imports, select the destination and check the units. Each page writes separately and can replace existing values.",
              "Export nach Schlüssel. Für Importe Ziel wählen und Einheiten prüfen. Jede Seite wird einzeln geschrieben und kann Werte ersetzen.",
            )
          }}
        </p>
        <label
          >{{ l("Destination", "Ziel")
          }}<select v-model="target">
            <option value="">{{ l("Measurement", "Messwert") }}</option>
            <option v-for="name in destinations" :key="name">
              {{ name }}
            </option>
          </select></label
        >
        <label
          >{{ l("Column key", "Spaltenschlüssel") }}<input v-model="column" placeholder="load0_emr"
        /></label>
        <p v-if="runtime?.utc_fallback">
          {{
            l(
              "Using UTC days. No site zone configured.",
              "UTC-Tage, da keine Standortzeitzone gesetzt ist.",
            )
          }}
        </p>
        <label
          >{{ l("Start", "Beginn") }}<input v-model="start" placeholder="2026-03-01T00:00:00Z"
        /></label>
        <label
          >{{ l("End (excluded)", "Ende (exklusiv)")
          }}<input v-model="end" placeholder="2026-04-01T00:00:00Z"
        /></label>
        <Button variant="outline" @click="download">{{
          l("Export JSON", "JSON exportieren")
        }}</Button>
        <label
          >{{ l("Check JSON file", "JSON-Datei prüfen") }} · 16 MiB ·
          {{ l("200,000 rows", "200.000 Zeilen") }}
          <code>[["2026-03-01T00:00:00Z", 120]]</code>
          <input :key="column + target" type="file" accept=".json" @change="preview"
        /></label>
        <template v-if="ready.length">
          <p>{{ ready[0]?.[0]?.[0] }} – {{ ready.at(-1)?.at(-1)?.[0] }}</p>
          <Button @click="upload"
            >{{ l("Import pages", "Seiten importieren") }} ({{ ready.length }})</Button
          >
        </template>
      </fieldset>
      <p role="status" v-if="status">{{ status }}</p>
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
input,
select {
  min-width: 0;
  max-width: 100%;
  border: 1px solid var(--border);
  padding: 6px;
  border-radius: 6px;
  background: var(--card);
}
summary {
  cursor: pointer;
  font-weight: 600;
}
</style>
