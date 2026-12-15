<script setup lang="ts">
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Field, FieldControl, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { api } from "@/api";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Button } from "@/components/ui/button";
import { lastPoint, readingValue, type ReadingKey, type ReadingProblem } from "./model";
import { fromLocalInput, toIso, toLocalInput } from "./zoned";

const props = defineProps<{ readings: readonly ReadingKey[] }>();
const { t } = useI18n();
const { num, stamp } = useFormat();
const { execute, read, timezone, busy, refresh } = useHome();

const selected = shallowRef(props.readings[0]?.key ?? "");
const value = shallowRef("");
const time = shallowRef(toLocalInput(Date.now(), timezone.value));
const problem = shallowRef<ReadingProblem | null>(null);
const saved = shallowRef<string | null>(null);
const cleared = shallowRef<"measurementChanged" | "zoneChanged" | null>(null);
const latest = shallowRef<Record<string, { at: number; value: number } | null>>({});
let latestRequest = 0;

const reading = computed(() => props.readings.find((item) => item.key === selected.value) ?? null);
const unit = (item: ReadingKey) => t(`devices.unit.${item.unit}`);
const shown = (item: ReadingKey, stored: number) =>
  `${num(stored / item.scale, item.unit === "count" ? 0 : 1)} ${unit(item)}`.trim();

async function loadLatest() {
  const request = ++latestRequest;
  const since = toIso(Date.now() - 7 * 86400000);
  const entries = await Promise.all(
    props.readings.map(async (item) => {
      try {
        return [item.key, lastPoint(await read(api.measurement(item.key, since)))] as const;
      } catch {
        return [item.key, null] as const;
      }
    }),
  );
  if (request === latestRequest) latest.value = Object.fromEntries(entries);
}

watch(
  () => JSON.stringify(props.readings.map((item) => item.key)),
  () => {
    if (!props.readings.some((item) => item.key === selected.value))
      selected.value = props.readings[0]?.key ?? "";
    latest.value = {};
    void loadLatest();
  },
  { immediate: true },
);

watch([reading, timezone], ([item, zone], [previous, oldZone]) => {
  if (
    zone === oldZone &&
    item?.key === previous?.key &&
    item?.unit === previous?.unit &&
    item?.scale === previous?.scale &&
    item?.label === previous?.label
  )
    return;
  if (zone !== oldZone) {
    time.value = "";
    cleared.value = "zoneChanged";
  } else if (value.value !== "") {
    cleared.value = "measurementChanged";
  }
  value.value = "";
  saved.value = null;
  problem.value = null;
});

async function submit() {
  saved.value = null;
  const item = reading.value;
  if (!item) return;
  const result = readingValue(item, value.value);
  if ("problem" in result) {
    problem.value = result.problem;
    return;
  }
  const at = fromLocalInput(time.value, timezone.value);
  if (at === null) {
    problem.value = "time";
    return;
  }
  if (at > Date.now() + 60000) {
    problem.value = "future";
    return;
  }
  problem.value = null;
  const answer = await execute(api.setMeasurement(item.key, toIso(at), result.value), "reading");
  if (answer === undefined) return;
  cleared.value = null;
  saved.value = t("devices.reading.saved", { time: stamp(at) });
  value.value = "";
  void refresh();
  void loadLatest();
}
</script>
<template>
  <section class="panel" aria-labelledby="reading-title">
    <h2 id="reading-title">{{ t("devices.reading.title") }}</h2>
    <p class="hint lead">{{ t("devices.reading.hint") }}</p>
    <p v-if="readings.length === 0" class="hint">{{ t("devices.reading.none") }}</p>
    <template v-else>
      <ul class="latest">
        <li v-for="item in readings" :key="item.key">
          <span>{{ t(`devices.reading.${item.label}`) }}</span>
          <strong v-if="latest[item.key]">{{
            t("devices.reading.latest", {
              value: shown(item, latest[item.key]!.value),
              time: stamp(latest[item.key]!.at),
            })
          }}</strong>
          <span v-else class="hint">{{ t("devices.reading.noLatest") }}</span>
        </li>
      </ul>
      <form class="form" novalidate @submit.prevent="submit">
        <p v-if="cleared" role="alert" class="problem">{{ t(`devices.reading.${cleared}`) }}</p>
        <div class="fields">
          <Field>
            <FieldLabel>{{ t("devices.reading.key") }}</FieldLabel>
            <FieldControl name="key">
              <template #render="{ props: control }">
                <select
                  v-bind="control"
                  v-model="selected"
                  :disabled="busy === 'reading'"
                  class="control"
                  @change="problem = null"
                >
                  <option v-for="item in readings" :key="item.key" :value="item.key">
                    {{ t(`devices.reading.${item.label}`) }} ({{ item.key }})
                  </option>
                </select>
              </template>
            </FieldControl>
          </Field>
          <Field :invalid="problem === 'value' || problem === 'range' ? true : undefined">
            <FieldLabel
              >{{ t("devices.reading.value")
              }}{{ reading && unit(reading) ? ` (${unit(reading)})` : "" }}</FieldLabel
            >
            <Input
              v-model="value"
              :disabled="busy === 'reading'"
              name="value"
              inputmode="decimal"
              autocomplete="off"
              :min="reading?.min"
              :max="reading?.max ?? undefined"
              @value-change="problem = null"
            />
            <FieldError v-if="problem === 'value' || problem === 'range'">{{
              t(`devices.reading.problem.${problem}`)
            }}</FieldError>
          </Field>
          <Field :invalid="problem === 'time' || problem === 'future' ? true : undefined">
            <FieldLabel>{{ t("devices.reading.time") }}</FieldLabel>
            <Input
              v-model="time"
              :disabled="busy === 'reading'"
              type="datetime-local"
              name="time"
              @value-change="problem = null"
            />
            <FieldDescription>{{
              t("devices.reading.timeHint", { zone: timezone })
            }}</FieldDescription>
            <FieldError v-if="problem === 'time' || problem === 'future'">{{
              t(`devices.reading.problem.${problem}`)
            }}</FieldError>
          </Field>
        </div>
        <div class="actions">
          <Button type="submit" size="lg" :disabled="busy !== null">{{
            t("devices.reading.submit")
          }}</Button>
          <p class="status" role="status">{{ saved }}</p>
        </div>
      </form>
    </template>
  </section>
</template>
<style scoped>
.lead {
  margin: 4px 0 16px;
}
.latest {
  list-style: none;
  padding: 0;
  margin: 0 0 18px;
  display: grid;
  gap: 2px;
}
.latest li {
  display: flex;
  flex-wrap: wrap;
  justify-content: space-between;
  gap: 2px 12px;
  font-size: 14px;
  padding: 7px 0;
  border-bottom: 1px solid var(--border);
}
.latest strong {
  font-weight: 600;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}
.actions [data-slot="button"] {
  border-radius: 24px;
  padding: 0 18px;
  height: 40px;
}
</style>
