<script setup lang="ts">
import { useI18n } from "vue-i18n";
import type { Runtime } from "@/api/runtime";
import { useFormat } from "@/format";
const { info } = defineProps<{ info: Runtime }>();
const { locale } = useI18n();
const label = (en: string, de: string) => (locale.value === "de" ? de : en);
const { stamp } = useFormat();
const time = (s?: string | null) => (s ? stamp(Date.parse(s)) : "–");
const secs = (s: number | null) =>
  s == null ? "–" : s.toLocaleString(locale.value, { maximumFractionDigits: 2 }) + " s";
function remedy(reason: string) {
  switch (reason) {
    case "timeout":
    case "connection":
      return label("Check the connection and retry.", "Verbindung prüfen und erneut versuchen.");
    case "http":
      return label("Check service availability and access.", "Dienst und Zugang prüfen.");
    case "limit":
      return label("Try a shorter range.", "Kürzeren Zeitraum versuchen.");
    case "invalid":
      return label("Check values, units and coverage.", "Werte, Einheiten und Abdeckung prüfen.");
    default:
      return label(
        "Check provider settings and logs.",
        "Anbietereinstellungen und Protokoll prüfen.",
      );
  }
}
</script>
<template>
  <section class="panel">
    <h2>{{ label("Readiness", "Betriebsbereitschaft") }}</h2>
    <p v-if="info.draining">
      {{ label("Stopping after current work", "Wird nach dem aktuellen Vorgang beendet") }}
    </p>
    <p v-if="info.writable === false || info.save_failed">
      {{
        label(
          "Save failed or folder inaccessible. Check permissions and free space.",
          "Speicherfehler oder kein Zugriff. Rechte und freien Speicher prüfen.",
        )
      }}
    </p>
    <p v-if="info.settings_unreadable">
      {{
        label(
          "Settings could not be read. Check the original file before saving.",
          "Einstellungen nicht lesbar. Vor dem Speichern die Originaldatei prüfen.",
        )
      }}
    </p>
    <p v-if="info.storage_imported">
      {{
        label(
          "The EOS storage setting was mapped to SQLite. Existing LMDB history was left in place.",
          "EOS-Speicher auf SQLite umgestellt. Der bisherige LMDB-Verlauf bleibt am alten Ort.",
        )
      }}
    </p>
    <p v-if="info.network_unsupported">
      {{
        label(
          "Online feeds require direct access. Check proxy, custom CA and automatic credential settings.",
          "Online-Anbieter brauchen direkten Zugriff. Proxy, eigene Zertifikate und automatische Anmeldung prüfen.",
        )
      }}
    </p>
    <p v-if="info.database_failed">
      {{
        label(
          "Database unavailable. Check the data folder before restarting.",
          "Datenbank nicht verfügbar. Datenordner vor dem Neustart prüfen.",
        )
      }}
    </p>
    <p v-if="info.storage.restart_required">
      {{
        label("Restart to apply storage changes.", "Neustart für Speicheränderungen erforderlich.")
      }}
    </p>
    <p v-if="info.utc_fallback">
      {{
        label(
          "No site time zone. Check UTC day boundaries before export.",
          "Keine Standortzeitzone. UTC-Tagesgrenzen vor dem Export prüfen.",
        )
      }}
    </p>
    <p v-if="info.probe_bound === false">
      {{
        label(
          "Health probe cannot reach the bound address. Check the host setting.",
          "Prüfadresse nicht erreichbar. Host-Einstellung prüfen.",
        )
      }}
    </p>
    <p v-if="info.solar === false || info.dashboard === false">
      {{
        label(
          "Check packaged solar data and dashboard files.",
          "Solardaten und Dashboard-Dateien prüfen.",
        )
      }}
    </p>
    <dl>
      <div>
        <dt>{{ label("Active storage", "Aktiver Speicher") }}</dt>
        <dd>{{ info.storage.active }}</dd>
      </div>
      <div>
        <dt>{{ label("Requested storage", "Gewählter Speicher") }}</dt>
        <dd>{{ info.storage.requested }}</dd>
      </div>
      <div>
        <dt>{{ label("Pending writes", "Offene Schreibvorgänge") }}</dt>
        <dd>{{ info.storage.pending }}</dd>
      </div>
      <div>
        <dt>{{ label("Last successful save", "Zuletzt gespeichert") }}</dt>
        <dd>{{ time(info.last_save_at) }}</dd>
      </div>
      <div>
        <dt>{{ label("Revision", "Revision") }}</dt>
        <dd>{{ info.revision }}</dd>
      </div>
      <div>
        <dt>{{ label("Queued", "Wartend") }}</dt>
        <dd>{{ info.queued }}</dd>
      </div>
    </dl>
    <details v-if="info.operations.length">
      <summary>{{ label("Recent operations", "Letzte Vorgänge") }}</summary>
      <p v-for="op in info.operations" :key="op.id">
        {{ op.operation }} · <code>{{ op.id }}</code> · {{ op.state }} ·
        {{ time(op.finished_at ?? op.accepted_at) }}
      </p>
    </details>
    <details v-for="job in info.jobs" :key="job.name">
      <summary>
        {{ job.name }} ·
        {{
          job.failed
            ? label("Failed", "Fehler")
            : job.running
              ? label("Running", "Läuft")
              : job.runs
        }}
      </summary>
      <dl>
        <div>
          <dt>{{ label("Interval", "Intervall") }}</dt>
          <dd>{{ secs(job.interval_s) }}</dd>
        </div>
        <div>
          <dt>{{ label("Last run ago", "Zeit seit letztem Lauf") }}</dt>
          <dd>{{ secs(job.last_seen_s) }}</dd>
        </div>
        <div>
          <dt>{{ label("Duration", "Dauer") }}</dt>
          <dd>{{ job.runs ? secs(job.last_duration_s) : "–" }}</dd>
        </div>
        <div>
          <dt>{{ label("Due in", "Fällig in") }}</dt>
          <dd>{{ secs(job.due_in_s) }}</dd>
        </div>
      </dl>
    </details>
  </section>
  <section class="panel">
    <h2>{{ label("Data and delivery", "Daten und Übertragung") }}</h2>
    <dl>
      <div>
        <dt>{{ label("Last acquisition", "Letzter Abruf") }}</dt>
        <dd>{{ time(info.last_acquisition_at) }}</dd>
      </div>
      <div>
        <dt>{{ label("Mapping errors", "Zuordnungsfehler") }}</dt>
        <dd>{{ info.mapping_errors ?? "–" }}</dd>
      </div>
      <div>
        <dt>{{ label("Last dispatch", "Zuletzt gesendet") }}</dt>
        <dd>{{ time(info.last_dispatch_at) }}</dd>
      </div>
      <div>
        <dt>{{ label("Dispatch errors", "Sendefehler") }}</dt>
        <dd>{{ info.dispatch_errors ?? "–" }}</dd>
      </div>
      <div>
        <dt>{{ label("Last notification", "Letzte Nachricht") }}</dt>
        <dd>{{ time(info.last_notification_at) }}</dd>
      </div>
      <div>
        <dt>{{ label("Missed notifications", "Verpasste Nachrichten") }}</dt>
        <dd>{{ info.missed_notifications ?? 0 }}</dd>
      </div>
    </dl>
    <p>
      {{
        label(
          "Dispatch does not confirm a physical device change. Check sensor uploads in Home Assistant.",
          "Versand bestätigt keine Geräteaktion. Sensorübertragung in Home Assistant prüfen.",
        )
      }}
    </p>
    <div v-for="source in info.providers" :key="source.id">
      <strong>{{ source.id }}</strong> · {{ time(source.updated_at) }}
      <p v-if="source.failure">{{ source.failure }} · {{ remedy(source.failure) }}</p>
    </div>
  </section>
</template>
<style scoped>
section {
  min-width: 0;
  overflow-wrap: anywhere;
}
dl > div {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  margin-block: 8px;
}
dt,
p {
  color: var(--quiet);
}
dd {
  text-align: end;
  font-weight: 600;
}
summary {
  cursor: pointer;
}
</style>
