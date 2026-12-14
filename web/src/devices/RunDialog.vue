<script setup lang="ts">
import "./form.css";
import { Effect, Exit } from "effect";
import { computed, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Tick02Icon, LoaderCircleIcon } from "@hugeicons/core-free-icons";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/vue/checkbox";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import { useHome } from "@/state";
import { api, type Workload } from "@/api";
import { useFormat } from "@/format";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  buildRunBody,
  deviceSettings,
  initialRunForm,
  lastPoint,
  runTargets,
  type RunField,
  type RunForm,
  type RunProblem,
} from "./model";
import { toLocalInput } from "./zoned";

const props = withDefaults(defineProps<{ changed?: readonly string[] }>(), { changed: () => [] });
const open = defineModel<boolean>("open", { required: true });
const { t } = useI18n();
const { num } = useFormat();
const { config, model, measurements, timezone, run, busy, error } = useHome();
const failure = shallowRef<string | null>(null);

const targets = computed(() => runTargets(config.value));
const form = ref<RunForm>(
  initialRunForm(targets.value, Date.now(), timezone.value, {}, toLocalInput),
);
const problems = shallowRef<RunProblem[]>([]);
const emit = defineEmits<{ planned: [] }>();
const running = shallowRef(false);
const slotFields = ["control_slots", "tail_slots", "forecast_slots", "cycle_slots"] as const;
// Undefined while checking, null when the server cannot provide a preview.
const workload = shallowRef<Workload | null>();
const canStart = computed(
  () =>
    open.value &&
    !running.value &&
    !busy.value &&
    workload.value !== undefined &&
    !workload.value?.errors.length,
);

watch([open, config, running], async ([isOpen, , isRunning], _, onCleanup) => {
  if (!isOpen || isRunning) return;
  workload.value = undefined;
  const request = new AbortController();
  onCleanup(() => request.abort());
  const result = await Effect.runPromiseExit(api.workload(), { signal: request.signal });
  if (!request.signal.aborted) workload.value = Exit.isSuccess(result) ? result.value : null;
});

const names = computed(
  () => new Map(model.value.devices.map((device) => [device.id, device.name])),
);
const nameOf = (id: string) => names.value.get(id) ?? id;

/** State of charge the server would use: the latest reading, else the plan for now. */
function knownSoc(): Record<string, number | null> {
  const result: Record<string, number | null> = {};
  for (const item of targets.value.batteries) {
    const key = deviceSettings(config.value, item.kind, item.id)?.measurement_key_soc_factor;
    const point = typeof key === "string" ? lastPoint(measurements.value[key]) : null;
    const planned = model.value.devices
      .find((device) => device.id === item.id)
      ?.entries.find((entry) => entry.start <= Date.now() && Date.now() < entry.end)?.soc;
    result[item.id] = point ? point.value * 100 : (planned ?? null);
  }
  return result;
}

watch(open, (isOpen) => {
  if (!isOpen || running.value) return;
  form.value = initialRunForm(
    targets.value,
    Date.now(),
    timezone.value,
    knownSoc(),
    toLocalInput,
    props.changed,
  );
  problems.value = [];
  failure.value = null;
});

const overrides = computed(() => {
  const value = form.value;
  return (
    Object.values(value.soc).filter((item) => item.enabled).length +
    Object.values(value.plugged).filter((item) => item.enabled).length +
    Object.values(value.blocks).filter((item) => item.enabled).length +
    (value.absence.enabled ? 1 : 0) +
    value.changed.length
  );
});

const problemOf = (field: RunField) => problems.value.find((item) => item.field === field);
const invalid = (field: RunField) => (problemOf(field) ? true : undefined);
const clear = (field: RunField) => {
  problems.value = problems.value.filter((item) => item.field !== field);
};

function toggle(list: string[], id: string, on: boolean): string[] {
  return on ? [...new Set([...list, id])] : list.filter((item) => item !== id);
}

async function submit() {
  if (!canStart.value) return;
  const { body, problems: found } = buildRunBody(
    form.value,
    targets.value,
    Date.now(),
    timezone.value,
  );
  problems.value = found;
  if (found.length > 0) return;
  failure.value = null;
  running.value = true;
  const ok = await run(body);
  running.value = false;
  if (ok) {
    open.value = false;
    emit("planned");
  } else {
    failure.value = error.value ?? t("ui.failed");
  }
}
</script>
<template>
  <Dialog
    :open="open"
    @update:open="
      (next) => {
        if (!running) open = next;
      }
    "
  >
    <DialogContent class="run p-6 sm:max-w-xl" :show-close-button="!running">
      <DialogHeader>
        <DialogTitle>{{ t("devices.run.title") }}</DialogTitle>
        <DialogDescription>{{ t("devices.run.description") }}</DialogDescription>
      </DialogHeader>
      <form id="run-form" class="form" novalidate @submit.prevent="submit">
        <fieldset :disabled="running" class="sections">
          <div class="preview" aria-live="polite" aria-atomic="true">
            <p class="hint">
              {{
                t(workload === null ? "devices.run.interval" : "devices.run.timing", {
                  zone: timezone,
                  slots: targets.controlSlots,
                  minutes: Math.round(targets.intervalSeconds / 60),
                })
              }}
            </p>
            <p v-if="workload === undefined">{{ t("devices.run.checking") }}</p>
            <template v-else-if="workload">
              <h3 id="run-workload">{{ t("devices.run.workload") }}</h3>
              <dl aria-labelledby="run-workload">
                <div v-for="field in slotFields" :key="field">
                  <dt>{{ t(`devices.run.${field}`) }}</dt>
                  <dd>
                    {{ workload[field] === null ? t("ui.unavailable") : num(workload[field], 0) }}
                  </dd>
                </div>
              </dl>
              <div v-if="workload.warnings.length" class="warning">
                <strong>{{ t("devices.run.warning") }}</strong>
                <p v-for="warning in workload.warnings" :key="warning">{{ warning }}</p>
              </div>
              <div v-if="workload.errors.length" id="run-settings-errors" class="problem">
                <strong>{{ t("devices.run.settingsErrors") }}</strong>
                <p v-for="message in workload.errors" :key="message">{{ message }}</p>
              </div>
            </template>
          </div>

          <section v-if="targets.batteries.length" aria-labelledby="run-soc">
            <h3 id="run-soc">{{ t("devices.run.socTitle") }}</h3>
            <p class="hint">{{ t("devices.run.socHint") }}</p>
            <div v-for="item in targets.batteries" :key="item.id" class="override">
              <label class="choice">
                <Switch
                  v-model:checked="form.soc[item.id]!.enabled"
                  @checked-change="clear(`soc.${item.id}`)"
                >
                  <SwitchThumb />
                </Switch>
                {{ t("devices.run.socFor", { name: nameOf(item.id) }) }}
              </label>
              <Field v-if="form.soc[item.id]!.enabled" :invalid="invalid(`soc.${item.id}`)">
                <FieldLabel class="sr-only">{{
                  t("devices.run.socFor", { name: nameOf(item.id) })
                }}</FieldLabel>
                <div class="unit">
                  <Input
                    v-model="form.soc[item.id]!.value"
                    inputmode="decimal"
                    autocomplete="off"
                    @value-change="clear(`soc.${item.id}`)"
                  />
                  <span aria-hidden="true">%</span>
                </div>
                <FieldDescription>{{
                  t("devices.run.socRange", { min: item.min, max: item.max })
                }}</FieldDescription>
                <FieldError v-if="problemOf(`soc.${item.id}`)">{{
                  t(`devices.run.problem.${problemOf(`soc.${item.id}`)!.code}`)
                }}</FieldError>
              </Field>
            </div>
          </section>

          <section v-if="targets.vehicles.length" aria-labelledby="run-plugged">
            <h3 id="run-plugged">{{ t("devices.run.pluggedTitle") }}</h3>
            <p class="hint">{{ t("devices.run.pluggedHint") }}</p>
            <div v-for="id in targets.vehicles" :key="id" class="override">
              <label class="choice">
                <Switch
                  v-model:checked="form.plugged[id]!.enabled"
                  @checked-change="clear(`plugged.${id}`)"
                >
                  <SwitchThumb />
                </Switch>
                {{ t("devices.run.pluggedFor", { name: nameOf(id) }) }}
              </label>
              <div v-if="form.plugged[id]!.enabled" class="fields">
                <Field :invalid="invalid(`plugged.${id}`)">
                  <FieldLabel>{{ t("devices.run.from") }}</FieldLabel>
                  <Input
                    v-model="form.plugged[id]!.start"
                    type="datetime-local"
                    @value-change="clear(`plugged.${id}`)"
                  />
                </Field>
                <Field :invalid="invalid(`plugged.${id}`)">
                  <FieldLabel>{{ t("devices.run.until") }}</FieldLabel>
                  <Input
                    v-model="form.plugged[id]!.end"
                    type="datetime-local"
                    @value-change="clear(`plugged.${id}`)"
                  />
                  <FieldError v-if="problemOf(`plugged.${id}`)">{{
                    t(`devices.run.problem.${problemOf(`plugged.${id}`)!.code}`)
                  }}</FieldError>
                </Field>
              </div>
            </div>
          </section>

          <section v-if="targets.heatSources.length" aria-labelledby="run-blocks">
            <h3 id="run-blocks">{{ t("devices.run.blockTitle") }}</h3>
            <p class="hint">{{ t("devices.run.blockHint") }}</p>
            <div v-for="id in targets.heatSources" :key="id" class="override">
              <label class="choice">
                <Switch
                  v-model:checked="form.blocks[id]!.enabled"
                  @checked-change="clear(`blocks.${id}`)"
                >
                  <SwitchThumb />
                </Switch>
                {{ t("devices.run.blockFor", { name: nameOf(id) }) }}
              </label>
              <div v-if="form.blocks[id]!.enabled" class="fields">
                <Field :invalid="invalid(`blocks.${id}`)">
                  <FieldLabel>{{ t("devices.run.from") }}</FieldLabel>
                  <Input
                    v-model="form.blocks[id]!.start"
                    type="datetime-local"
                    @value-change="clear(`blocks.${id}`)"
                  />
                </Field>
                <Field :invalid="invalid(`blocks.${id}`)">
                  <FieldLabel>{{ t("devices.run.until") }}</FieldLabel>
                  <Input
                    v-model="form.blocks[id]!.end"
                    type="datetime-local"
                    @value-change="clear(`blocks.${id}`)"
                  />
                  <FieldError v-if="problemOf(`blocks.${id}`)">{{
                    t(`devices.run.problem.${problemOf(`blocks.${id}`)!.code}`)
                  }}</FieldError>
                </Field>
              </div>
            </div>
          </section>

          <section v-if="targets.zones.length" aria-labelledby="run-absence">
            <h3 id="run-absence">{{ t("devices.run.absenceTitle") }}</h3>
            <p class="hint">{{ t("devices.run.absenceHint") }}</p>
            <div class="override">
              <label class="choice">
                <Switch v-model:checked="form.absence.enabled" @checked-change="clear('absence')">
                  <SwitchThumb />
                </Switch>
                {{ t("devices.run.absenceTitle") }}
              </label>
              <template v-if="form.absence.enabled">
                <div class="fields">
                  <Field :invalid="invalid('absence')">
                    <FieldLabel>{{ t("devices.run.from") }}</FieldLabel>
                    <Input
                      v-model="form.absence.start"
                      type="datetime-local"
                      @value-change="clear('absence')"
                    />
                  </Field>
                  <Field :invalid="invalid('absence')">
                    <FieldLabel>{{ t("devices.run.until") }}</FieldLabel>
                    <Input
                      v-model="form.absence.end"
                      type="datetime-local"
                      @value-change="clear('absence')"
                    />
                    <FieldDescription>{{ t("devices.run.absenceEnd") }}</FieldDescription>
                    <FieldError v-if="problemOf('absence')">{{
                      t(`devices.run.problem.${problemOf("absence")!.code}`)
                    }}</FieldError>
                  </Field>
                  <Field :invalid="invalid('absence.label')">
                    <FieldLabel>{{ t("devices.run.absenceLabel") }}</FieldLabel>
                    <Input
                      v-model="form.absence.label"
                      maxlength="80"
                      autocomplete="off"
                      @value-change="clear('absence.label')"
                    />
                    <FieldError v-if="problemOf('absence.label')">{{
                      t("devices.run.problem.label")
                    }}</FieldError>
                  </Field>
                </div>
                <fieldset v-if="targets.zones.length > 1" class="checks">
                  <legend class="legend">{{ t("devices.run.absenceZones") }}</legend>
                  <label v-for="zone in targets.zones" :key="zone" class="choice">
                    <Checkbox
                      :checked="form.absence.zones.includes(zone)"
                      @checked-change="
                        (on) => (form.absence.zones = toggle(form.absence.zones, zone, on === true))
                      "
                    >
                      <CheckboxIndicator
                        ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true"
                      /></CheckboxIndicator>
                    </Checkbox>
                    {{ zone }}
                  </label>
                </fieldset>
              </template>
            </div>
          </section>

          <section v-if="targets.changeable.length" aria-labelledby="run-changed">
            <h3 id="run-changed">{{ t("devices.run.changedTitle") }}</h3>
            <p class="hint">{{ t("devices.run.changedHint") }}</p>
            <fieldset class="checks">
              <legend class="sr-only">{{ t("devices.run.changedTitle") }}</legend>
              <label v-for="device in targets.changeable" :key="device.id" class="choice">
                <Checkbox
                  :checked="form.changed.includes(device.id)"
                  @checked-change="
                    (on) => (form.changed = toggle(form.changed, device.id, on === true))
                  "
                >
                  <CheckboxIndicator
                    ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true"
                  /></CheckboxIndicator>
                </Checkbox>
                {{ nameOf(device.id) }}
              </label>
            </fieldset>
          </section>
        </fieldset>
      </form>
      <p v-if="failure" class="problem failure" role="alert">{{ failure }}</p>
      <DialogFooter class="footer">
        <p class="hint" role="status" aria-live="polite">
          <template v-if="running"
            ><HugeiconsIcon
              :icon="LoaderCircleIcon"
              :stroke-width="2"
              aria-hidden="true"
              class="spin"
            />{{ t("devices.run.running") }}</template
          >
          <template v-else-if="overrides === 0">{{ t("devices.run.stored") }}</template>
          <template v-else>{{ t("devices.run.overrides", { count: overrides }) }}</template>
        </p>
        <Button
          type="submit"
          form="run-form"
          size="lg"
          :disabled="!canStart"
          :aria-describedby="workload?.errors.length ? 'run-settings-errors' : undefined"
          >{{ t("devices.run.submit") }}</Button
        >
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
<style scoped>
.sections {
  border: 0;
  padding: 0;
  margin: 0;
  display: grid;
  gap: 18px;
  min-width: 0;
}
.preview {
  display: grid;
  gap: 6px;
  font-size: 13px;
}
.preview dl > div {
  display: flex;
  justify-content: space-between;
  gap: 12px;
}
.preview dd {
  font-weight: 650;
}
.warning {
  border-inline-start: 3px solid var(--sun);
  padding-inline-start: 10px;
}
section {
  display: grid;
  gap: 8px;
  padding-top: 14px;
  border-top: 1px solid var(--border);
}
h3 {
  font-size: 15px;
  font-weight: 650;
  letter-spacing: -0.02em;
}
.override {
  display: grid;
  gap: 8px;
}
.unit {
  display: flex;
  align-items: center;
  gap: 8px;
  max-width: 160px;
}
.checks {
  border: 0;
  padding: 0;
  margin: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 2px 18px;
}
.checks legend {
  margin-bottom: 4px;
}
.failure {
  margin: 0;
  font-size: 13px;
}
.footer {
  align-items: center;
  gap: 12px;
}
.footer .hint {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-right: auto;
}
.footer [data-slot="button"] {
  border-radius: 24px;
  padding: 0 18px;
  height: 40px;
}
.spin {
  width: 16px;
  animation: spin 1s linear infinite;
}
@keyframes spin {
  to {
    transform: rotate(1turn);
  }
}
</style>
