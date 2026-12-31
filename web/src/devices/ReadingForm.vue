<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import { FloppyDiskIcon } from "@hugeicons/core-free-icons";
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { Input } from "@ui-sdk/vue/input";
import { api } from "@/api";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { lastPoint, readingValue, type ReadingKey, type ReadingProblem } from "./model";
import { fromLocalInput, toIso, toLocalInput } from "./zoned";

const props = defineProps<{ readings: readonly ReadingKey[] }>();
const { t } = useI18n();
const { num, stamp } = useFormat();
const { execute, read, timezone, busy, refresh } = useHome();

const options = computed(() =>
  props.readings.map((item) => ({
    value: item.key,
    label: t("devices.reading." + item.label) + " (" + item.key + ")",
  })),
);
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

watch(
  [
    timezone,
    () => reading.value?.key,
    () => reading.value?.unit,
    () => reading.value?.scale,
    () => reading.value?.label,
  ],
  ([zone], [oldZone]) => {
    if (zone !== oldZone) {
      time.value = "";
      cleared.value = "zoneChanged";
    } else if (value.value !== "") {
      cleared.value = "measurementChanged";
    }
    value.value = "";
    saved.value = null;
    problem.value = null;
  },
);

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
    <p class="muted mt-1 mb-4">{{ t("devices.reading.hint") }}</p>
    <p v-if="readings.length === 0" class="muted">{{ t("devices.reading.none") }}</p>
    <template v-else>
      <dl class="facts rows mb-4">
        <div v-for="item in readings" :key="item.key">
          <dt>{{ t(`devices.reading.${item.label}`) }}</dt>
          <dd v-if="latest[item.key]">
            {{
              t("devices.reading.latest", {
                value: shown(item, latest[item.key]!.value),
                time: stamp(latest[item.key]!.at),
              })
            }}
          </dd>
          <dd v-else class="hint font-normal!">{{ t("devices.reading.noLatest") }}</dd>
        </div>
      </dl>
      <form class="form" novalidate @submit.prevent="submit">
        <Message v-if="cleared" role="alert" tone="error">{{
          t(`devices.reading.${cleared}`)
        }}</Message>
        <Field>
          <FieldLabel>{{ t("devices.reading.key") }}</FieldLabel>
          <Select
            v-model="selected"
            name="key"
            :disabled="busy === 'reading'"
            @value-change="problem = null"
            ><SelectOptions :options="options"
          /></Select>
        </Field>
        <div class="fields">
          <Field :invalid="problem === 'value' || problem === 'range' ? true : undefined">
            <FieldLabel
              >{{ t("devices.reading.value")
              }}<span v-if="reading && unit(reading)" class="sr-only"
                >{{ " " }}({{ unit(reading) }})</span
              ></FieldLabel
            >
            <div class="control">
              <Input
                v-model="value"
                class="bare"
                :disabled="busy === 'reading'"
                name="value"
                inputmode="decimal"
                autocomplete="off"
                placeholder=" "
                :min="reading?.min"
                :max="reading?.max ?? undefined"
                @value-change="problem = null"
              />
              <span v-if="reading && unit(reading)" aria-hidden="true">{{ unit(reading) }}</span>
            </div>
            <FieldError v-if="problem === 'value' || problem === 'range'">{{
              t(
                `devices.reading.problem.${problem === "range" && reading?.max == null ? "least" : problem}`,
                { min: reading?.min, max: reading?.max },
              )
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
          <Button type="submit" variant="secondary" :disabled="busy !== null"
            ><HugeiconsIcon :icon="FloppyDiskIcon" :stroke-width="2" aria-hidden="true" />{{
              t("devices.reading.submit")
            }}</Button
          >
          <div role="status"><Message v-if="saved" tone="success">{{ saved }}</Message></div>
        </div>
      </form>
    </template>
  </section>
</template>
<style scoped>
.actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}
</style>
