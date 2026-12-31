<script setup lang="ts">
import { computed, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Add01Icon,
  Airplane01Icon,
  Clock01Icon,
  Delete02Icon,
  Home01Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import CheckBox from "@/components/CheckBox.vue";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { api } from "@/api";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { absencesOf, type Absence } from "./model";
import { useRoomNames } from "./rooms";
import { fromLocalInput, toIso, toLocalInput } from "./zoned";

const props = defineProps<{ zones: readonly string[] }>();
const { t } = useI18n();
const { stamp } = useFormat();
const { execute, read, timezone, busy } = useHome();
const nameOf = useRoomNames();

const list = shallowRef<Absence[]>([]);
const active = shallowRef<string | null>(null);
const next = shallowRef<string | null>(null);
const failed = shallowRef(false);
const status = shallowRef<string | null>(null);
const invalid = shallowRef(false);
const hour = 3600000;
const start = shallowRef(toLocalInput(Date.now(), timezone.value));
const end = shallowRef(toLocalInput(Date.now() + 8 * hour, timezone.value));
const label = shallowRef("");
const chosen = shallowRef<string[]>([]);
const timeZoneOfDraft = shallowRef(timezone.value);
const unavailable = computed(() => chosen.value.filter((zone) => !props.zones.includes(zone)));
const needsReview = computed(
  () => unavailable.value.length > 0 || timeZoneOfDraft.value !== timezone.value,
);

function confirmZones() {
  chosen.value = chosen.value.filter((zone) => props.zones.includes(zone));
}

const shown = computed(() =>
  list.value.filter((item) => item.end === null || item.end > Date.now() - 86400000),
);

async function load() {
  try {
    const result = absencesOf(await read(api.absences()));
    list.value = result.absences;
    active.value = result.active;
    next.value = result.next;
    failed.value = false;
  } catch {
    failed.value = true;
  }
}
onMounted(load);

function toggleZone(zone: string, on: boolean) {
  chosen.value = on
    ? [...new Set([...chosen.value, zone])]
    : chosen.value.filter((item) => item !== zone);
}

async function add() {
  if (needsReview.value) return;
  status.value = null;
  const from = fromLocalInput(start.value, timezone.value);
  const until = end.value.trim() === "" ? null : fromLocalInput(end.value, timezone.value);
  if (
    from === null ||
    (end.value.trim() !== "" && until === null) ||
    (until !== null && until <= from) ||
    label.value.trim().length > 80
  ) {
    invalid.value = true;
    return;
  }
  invalid.value = false;
  const answer = await execute(
    api.addAbsence({
      start: toIso(from),
      end: until === null ? null : toIso(until),
      zone_ids: chosen.value,
      label: label.value.trim() === "" ? null : label.value.trim(),
    }),
    "absence",
  );
  if (answer === undefined) return;
  status.value = t("devices.absences.added");
  label.value = "";
  await load();
}

async function backHome() {
  status.value = null;
  const answer = await execute(api.back(), "absence");
  if (answer === undefined) return;
  status.value = t("devices.absences.backDone");
  await load();
}

async function revoke(item: Absence) {
  status.value = null;
  const answer = await execute(api.deleteAbsence(item.id), "absence");
  if (answer === undefined) return;
  status.value = t("devices.absences.revoked");
  await load();
}
</script>
<template>
  <section class="panel" aria-labelledby="absences-title">
    <h2 id="absences-title">{{ t("devices.absences.title") }}</h2>
    <p class="muted mt-1 mb-4">{{ t("devices.absences.hint") }}</p>
    <Message v-if="failed" class="mb-4" tone="error">{{ t("devices.absences.failed") }}</Message>
    <p v-else-if="shown.length === 0" class="muted mb-4">{{ t("devices.absences.empty") }}</p>
    <ul v-else class="absences">
      <li v-for="item in shown" :key="item.id">
        <HugeiconsIcon :icon="Airplane01Icon" :stroke-width="2" aria-hidden="true" />
        <span class="when">
          <strong>{{ stamp(item.start) }}</strong>
          {{
            item.end === null
              ? t("devices.absences.open")
              : t("devices.absences.until", { time: stamp(item.end) })
          }}
          <small class="hint block">
            {{
              item.zones.length ? item.zones.map(nameOf).join(", ") : t("devices.absences.allZones")
            }}
          </small>
          <small v-if="item.label" class="hint block">{{ item.label }}</small>
        </span>
        <Badge v-if="item.id === active" variant="secondary">{{
          t("devices.absences.active")
        }}</Badge>
        <Badge v-else-if="item.id === next" variant="neutral">{{
          t("devices.absences.next")
        }}</Badge>
        <Button
          v-if="item.end === null || item.end > Date.now()"
          variant="text"
          size="sm"
          :disabled="busy !== null"
          :aria-label="t('devices.absences.revokeLabel', { time: stamp(item.start) })"
          @click="revoke(item)"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("devices.absences.revoke")
          }}</Button
        >
      </li>
    </ul>
    <Button
      v-if="active"
      variant="secondary"
      class="mb-4.5"
      :disabled="busy !== null"
      @click="backHome"
      ><HugeiconsIcon :icon="Home01Icon" :stroke-width="2" aria-hidden="true" />{{
        t("devices.absences.back")
      }}</Button
    >
    <form class="form" novalidate @submit.prevent="add">
      <div class="fields">
        <Field :invalid="invalid ? true : undefined">
          <FieldLabel>{{ t("devices.absences.start") }}</FieldLabel>
          <Input
            v-model="start"
            type="datetime-local"
            name="start"
            required
            @value-change="invalid = false"
          />
        </Field>
        <Field :invalid="invalid ? true : undefined">
          <FieldLabel>{{ t("devices.absences.end") }}</FieldLabel>
          <Input v-model="end" type="datetime-local" name="end" @value-change="invalid = false" />
          <FieldDescription>{{ t("devices.absences.endHint") }}</FieldDescription>
          <FieldError v-if="invalid">{{ t("devices.absences.invalid") }}</FieldError>
        </Field>
        <Field>
          <FieldLabel>{{ t("devices.absences.label") }}</FieldLabel>
          <Input v-model="label" name="label" maxlength="80" autocomplete="off" placeholder=" " />
          <FieldDescription
            >{{ t("devices.absences.labelHint") }}
            {{ t("ui.tally", { n: label.length, limit: 80 }) }}</FieldDescription
          >
        </Field>
      </div>
      <fieldset class="zones">
        <legend class="legend">{{ t("devices.absences.zones") }}</legend>
        <label v-for="zone in zones" :key="zone" class="choice">
          <CheckBox
            :checked="chosen.includes(zone)"
            @update:checked="(on) => toggleZone(zone, on)"
          />
          {{ nameOf(zone) }}
        </label>
        <p class="hint">{{ t("devices.absences.zonesHint") }}</p>
      </fieldset>
      <Message v-if="unavailable.length" role="alert" tone="warning">
        {{ t("devices.absences.removed", { zones: unavailable.map(nameOf).join(", ") }) }}

        <template #actions
          ><Button variant="secondary" @click="confirmZones"
            ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />
            {{
              t(
                chosen.length === unavailable.length
                  ? "devices.absences.useAll"
                  : "devices.absences.keep",
              )
            }}
          </Button>
        </template></Message
      >
      <Message v-if="timeZoneOfDraft !== timezone" role="alert" tone="warning">
        {{ t("devices.absences.zoneChanged", { zone: timeZoneOfDraft }) }}

        <template #actions
          ><Button variant="secondary" @click="timeZoneOfDraft = timezone"
            ><HugeiconsIcon :icon="Clock01Icon" :stroke-width="2" aria-hidden="true" />
            {{ t("devices.absences.useTimes", { zone: timezone }) }}
          </Button>
        </template></Message
      >
      <div class="actions">
        <Button type="submit" variant="secondary" :disabled="busy !== null || needsReview"
          ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("devices.absences.add")
          }}</Button
        >
        <div role="status"><Message v-if="status" tone="success">{{ status }}</Message></div>
      </div>
    </form>
  </section>
</template>
<style scoped>
.absences {
  list-style: none;
  padding: 0;
  margin: 0 0 20px;
}
.absences li {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px 12px;
  padding: 10px 0;
  border-bottom: 1px solid var(--outline-variant);
  font-size: 0.875rem;
}
.absences li > svg {
  width: 20px;
  color: var(--on-surface-variant);
}
.when {
  flex: 1 1 180px;
}
.zones {
  min-width: 0;
  border: 0;
  padding: 0;
  margin: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 4px 20px;
}
.zones legend {
  margin-bottom: 4px;
}
.zones .hint {
  flex-basis: 100%;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}
</style>
