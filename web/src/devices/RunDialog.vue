<script setup lang="ts">
import "./form.css";
import { Effect, Exit } from "effect";
import { computed, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Tick02Icon, LoaderCircleIcon } from "@hugeicons/core-free-icons";
import { Checkbox, CheckboxIndicator } from "@ui-sdk/vue/checkbox";
import { Field, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import RunCharge from "./RunCharge.vue";
import RunPeriod from "./RunPeriod.vue";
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
  initialRunForm,
  reconcileRunForm,
  suggestCharge,
  type RunField,
  type RunForm,
  type RunProblem,
} from "./run";
import { runTargets, type RunTargets } from "./model";
import { toLocalInput } from "./zoned";

const props = withDefaults(defineProps<{ changed?: readonly string[] }>(), { changed: () => [] });
const open = defineModel<boolean>("open", { required: true });
const { t } = useI18n();
const { num } = useFormat();
const { config, model, measurements, timezone, run, busy, error, pendingRun, recoveryMessage } =
  useHome();
const failure = shallowRef<string | null>(null);

const targets = computed(() => runTargets(config.value));
const form = ref<RunForm>(initialRunForm(targets.value, Date.now(), timezone.value, toLocalInput));
const problems = shallowRef<RunProblem[]>([]);
const emit = defineEmits<{ planned: [] }>();
const running = shallowRef(false);
// Show a recovered result only in a dialog that observed the outstanding request.
const tracking = shallowRef(false);
const slotFields = ["control_slots", "tail_slots", "forecast_slots", "cycle_slots"] as const;
// Undefined while checking, null when the server cannot provide a preview.
const workload = shallowRef<Workload | null>();
const canStart = computed(
  () =>
    open.value &&
    !running.value &&
    !busy.value &&
    !pendingRun.value &&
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

const devicesById = computed(
  () => new Map(model.value.devices.map((device) => [device.id, device])),
);
const nameOf = (id: string) => devicesById.value.get(id)?.name ?? id;

function enableCharge(item: RunTargets["batteries"][number], enabled: boolean) {
  const entry = form.value.soc[item.id]!;
  if (enabled && (entry.suggestion || !entry.value)) {
    const series = item.socKey ? measurements.value[item.socKey] : undefined;
    form.value.soc[item.id] = suggestCharge(
      item.socKey,
      series,
      Date.now(),
      targets.value.measurementMaxAgeSeconds,
    );
  } else {
    entry.enabled = enabled;
  }
  clear(`soc.${item.id}`);
}

function enterCharge(id: string, value: string) {
  form.value.soc[id] = { enabled: true, value };
  clear(`soc.${id}`);
}

const removed = shallowRef<string[]>([]);
const absenceChanged = shallowRef(false);
watch([targets, timezone], ([next, zone], [before, previousZone]) => {
  if (!open.value) return;
  const result = reconcileRunForm(form.value, before, next, Date.now(), zone, previousZone);
  form.value = result.form;
  removed.value = [...new Set([...removed.value, ...result.removed])];
  absenceChanged.value ||= result.absenceChanged;
  if (problems.value.length)
    problems.value = buildRunBody(form.value, next, Date.now(), zone).problems;
});

watch(open, (isOpen) => {
  removed.value = [];
  absenceChanged.value = false;
  if (!isOpen || running.value) return;
  form.value = initialRunForm(
    targets.value,
    Date.now(),
    timezone.value,
    toLocalInput,
    props.changed,
  );
  tracking.value = !!pendingRun.value;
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
  tracking.value = true;
  running.value = true;
  const ok = await run(body);
  running.value = false;
  if (ok) {
    open.value = false;
    emit("planned");
  } else if (!recoveryMessage.value) {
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

          <div v-if="removed.length || absenceChanged" class="warning" role="alert">
            <p v-if="removed.length">
              {{ t("devices.run.removed", { names: removed.join(", ") }) }}
            </p>
            <p v-if="absenceChanged">{{ t("devices.run.absenceChanged") }}</p>
          </div>
          <section v-if="targets.batteries.length" aria-labelledby="run-soc">
            <h3 id="run-soc">{{ t("devices.run.socTitle") }}</h3>
            <p class="hint">{{ t("devices.run.socHint") }}</p>
            <RunCharge
              v-for="item in targets.batteries"
              :key="item.id"
              :item="item"
              :name="nameOf(item.id)"
              :enabled="form.soc[item.id]!.enabled"
              :value="form.soc[item.id]!.value"
              :problem="problemOf(`soc.${item.id}`)"
              @update:enabled="enableCharge(item, $event)"
              @update:value="enterCharge(item.id, $event)"
            />
          </section>

          <section v-if="targets.vehicles.length" aria-labelledby="run-plugged">
            <h3 id="run-plugged">{{ t("devices.run.pluggedTitle") }}</h3>
            <p class="hint">{{ t("devices.run.pluggedHint") }}</p>
            <RunPeriod
              v-for="id in targets.vehicles"
              :key="id"
              :label="t('devices.run.pluggedFor', { name: nameOf(id) })"
              v-model:enabled="form.plugged[id]!.enabled"
              v-model:start="form.plugged[id]!.start"
              v-model:end="form.plugged[id]!.end"
              :problem="problemOf(`plugged.${id}`)"
              @clear="clear(`plugged.${id}`)"
            />
          </section>

          <section v-if="targets.heatSources.length" aria-labelledby="run-blocks">
            <h3 id="run-blocks">{{ t("devices.run.blockTitle") }}</h3>
            <p class="hint">{{ t("devices.run.blockHint") }}</p>
            <RunPeriod
              v-for="id in targets.heatSources"
              :key="id"
              :label="t('devices.run.blockFor', { name: nameOf(id) })"
              v-model:enabled="form.blocks[id]!.enabled"
              v-model:start="form.blocks[id]!.start"
              v-model:end="form.blocks[id]!.end"
              :problem="problemOf(`blocks.${id}`)"
              @clear="clear(`blocks.${id}`)"
            />
          </section>

          <section v-if="targets.zones.length" aria-labelledby="run-absence">
            <h3 id="run-absence">{{ t("devices.run.absenceTitle") }}</h3>
            <p class="hint">{{ t("devices.run.absenceHint") }}</p>
            <RunPeriod
              :label="t('devices.run.absenceTitle')"
              :end-hint="t('devices.run.absenceEnd')"
              v-model:enabled="form.absence.enabled"
              v-model:start="form.absence.start"
              v-model:end="form.absence.end"
              :problem="problemOf('absence')"
              @clear="clear('absence')"
            >
              <template #fields>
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
              </template>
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
            </RunPeriod>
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
          <template v-else-if="tracking && recoveryMessage">{{ recoveryMessage }}</template>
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
