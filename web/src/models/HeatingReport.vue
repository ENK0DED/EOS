<script setup lang="ts">
import { shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { api } from "@/api";
import type { Identification } from "@/api/runtime";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import { Button } from "@/components/ui/button";
const { zone } = defineProps<{ zone: string }>();
const { read, offline, busy, config } = useHome();
const { stamp } = useFormat();
const { locale } = useI18n();
const label = (en: string, de: string) => (locale.value === "de" ? de : en);
const show = (n?: number | null) =>
  n == null ? "–" : n.toLocaleString(locale.value, { maximumFractionDigits: 4 });
const result = shallowRef<typeof Identification.Type>();
const confirmed = shallowRef(false),
  working = shallowRef(false),
  failed = shallowRef(false);
let generation = 0;
watch(
  () =>
    [
      zone,
      JSON.stringify([config.value?.thermal, config.value?.devices, config.value?.measurement]),
      confirmed.value,
    ].join("/"),
  () => {
    generation++;
    result.value = undefined;
    failed.value = false;
  },
);
async function evaluate() {
  if (!confirmed.value || working.value) return;
  const request = ++generation;
  working.value = true;
  failed.value = false;
  result.value = undefined;
  try {
    const response = await read(api.identify(zone));
    if (request === generation && response.zone === zone) result.value = response;
  } catch {
    if (request === generation) failed.value = true;
  } finally {
    working.value = false;
  }
}
</script>
<template>
  <section class="panel grid gap-3">
    <h2>{{ label("Heating check", "Heizungsprüfung") }} · {{ zone }}</h2>
    <p>
      {{
        label(
          "Check up to seven days of measured room temperature, outdoor temperature and delivered heat. This report never changes your heating.",
          "Bis zu sieben Tage Raumtemperatur, Außentemperatur und abgegebene Wärme prüfen. Der Bericht ändert die Heizung nie.",
        )
      }}
    </p>
    <label
      ><input type="checkbox" v-model="confirmed" />
      {{
        label(
          "The meter measures only this room’s space heating, excluding hot water and electricity.",
          "Der Zähler misst nur die Heizwärme dieses Raums, ohne Warmwasser und Strom.",
        )
      }}</label
    >
    <Button
      class="justify-self-start"
      variant="outline"
      :disabled="!confirmed || !!busy || offline || working"
      @click="evaluate"
      >{{
        working ? label("Checking…", "Prüfe…") : label("Evaluate history", "Verlauf prüfen")
      }}</Button
    >
    <p v-if="failed" role="status">
      {{
        label(
          "Could not read the zone. Check the current configuration.",
          "Zone nicht lesbar. Konfiguration prüfen.",
        )
      }}
    </p>
    <div v-if="result" role="status" class="grid gap-2">
      <strong v-if="result.reason">{{ result.reason }}</strong>
      <p v-if="result.source">{{ result.source }} · {{ result.channels?.join(" · ") }}</p>
      <p v-if="result.start && result.end">
        {{ stamp(Date.parse(result.start)) }} – {{ stamp(Date.parse(result.end)) }}
      </p>
      <p v-if="result.examined">
        {{ label("Usable five-minute points", "Nutzbare Fünf-Minuten-Werte") }} ·
        {{ result.usable }} / {{ result.examined }} ·
        {{ label("Negative heat excluded", "Negative Wärme ausgeschlossen") }} ·
        {{ result.negative }}
      </p>
      <template v-if="result.validation">
        <p>
          {{ label("Training windows", "Trainingsfenster") }} · {{ result.training }} ·
          {{ label("Later test windows", "Spätere Testfenster") }} · {{ result.validation }}
        </p>
        <p>
          {{
            label(
              "Average absolute temperature error after 30 minutes using measured inputs. Lower is better. This does not predict energy savings.",
              "Mittlerer absoluter Temperaturfehler nach 30 Minuten mit gemessenen Eingaben. Kleiner ist besser. Keine Aussage zu Energieeinsparungen.",
            )
          }}
        </p>
        <dl>
          <div>
            <dt>{{ label("Fitted model", "Angepasstes Modell") }}</dt>
            <dd>{{ show(result.candidate) }} K</dd>
          </div>
          <div>
            <dt>{{ label("Configured model", "Konfiguriertes Modell") }}</dt>
            <dd>{{ result.configured == null ? "–" : show(result.configured) + " K" }}</dd>
          </div>
          <div>
            <dt>{{ label("Unchanged temperature", "Unveränderte Temperatur") }}</dt>
            <dd>{{ show(result.persistence) }} K</dd>
          </div>
        </dl>
      </template>
      <details v-if="result.parameters">
        <summary>{{ label("Estimated parameters", "Geschätzte Parameter") }}</summary>
        <dl>
          <div>
            <dt>{{ label("Heat loss", "Wärmeverlust") }}</dt>
            <dd>{{ show(result.parameters.loss) }} /h</dd>
          </div>
          <div>
            <dt>{{ label("Heat exchange", "Wärmeaustausch") }}</dt>
            <dd>{{ show(result.parameters.exchange) }} /h</dd>
          </div>
          <div>
            <dt>{{ label("Capacity ratio", "Kapazitätsverhältnis") }}</dt>
            <dd>{{ show(result.parameters.capacity_ratio) }}</dd>
          </div>
          <div>
            <dt>{{ label("Gain", "Erwärmung") }}</dt>
            <dd>{{ show(result.parameters.gain) }} K/kWh</dd>
          </div>
        </dl>
      </details>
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
}
dd {
  font-variant-numeric: tabular-nums;
}
</style>
