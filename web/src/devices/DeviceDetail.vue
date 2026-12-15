<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { RouterLink } from "vue-router";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  CalendarClockIcon,
  ArrowLeft01Icon,
  RefreshCwIcon,
  Alert02Icon,
} from "@hugeicons/core-free-icons";
import type { Device } from "@/domain";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Button } from "@/components/ui/button";
import AbsencesPanel from "./AbsencesPanel.vue";

import DeviceNow from "./DeviceNow.vue";
import DeviceSchedule from "./DeviceSchedule.vue";
import DeviceRooms from "./DeviceRooms.vue";
import DeviceFacts from "./DeviceFacts.vue";
import ReadingForm from "./ReadingForm.vue";
import { readingKeys, segments, zonesOf, type DeviceKind } from "./model";
import { bandClass, modeLabel, type Warning } from "./modes";

const props = defineProps<{
  id: string;
  kind: DeviceKind;
  name: string;
  device: Device | null;
  warnings: readonly Warning[];
}>();
const emit = defineEmits<{ plan: [ids: string[]] }>();
const { t, te } = useI18n();
const { stamp, time } = useFormat();
const { config, plan, now, expired } = useHome();

const label = (mode: string) => modeLabel(props.kind, mode, t, te);
const parts = computed(() => segments(props.device?.entries ?? []));
const currentSegment = computed(
  () => parts.value.find((part) => part.start <= now.value && now.value < part.end) ?? null,
);
const next = computed(() => {
  const from = currentSegment.value?.end ?? now.value;
  return (
    parts.value.find((part) => part.start >= from && part.mode !== currentSegment.value?.mode) ??
    null
  );
});
const span = computed(() => {
  const first = parts.value[0];
  const last = parts.value.at(-1);
  return first && last ? { start: first.start, end: last.end } : null;
});
const nowAt = computed(() => {
  const range = span.value;
  if (!range || now.value < range.start || now.value >= range.end) return null;
  return ((now.value - range.start) / (range.end - range.start)) * 100;
});
const bandSummary = computed(() =>
  parts.value
    .slice(0, 12)
    .map((part) => `${time(part.start)}–${time(part.end)} ${label(part.mode)}`)
    .join(", "),
);

const readings = computed(() => readingKeys(config.value, props.kind, props.id));
const zones = computed(() =>
  props.kind === "heat" ? zonesOf(config.value, props.id).map((zone) => zone.id) : [],
);
</script>
<template>
  <div class="detail">
    <RouterLink :to="{ name: 'devices' }" class="back"
      ><HugeiconsIcon :icon="ArrowLeft01Icon" :stroke-width="2" aria-hidden="true" />{{
        t("devices.back")
      }}</RouterLink
    >

    <article class="feature" aria-labelledby="device-title">
      <DeviceNow :id="id" :kind="kind" :name="name" :device="device" />
      <template v-if="span">
        <div
          class="bands"
          role="img"
          :aria-label="t('devices.schedule.caption', { name }) + ': ' + bandSummary"
        >
          <i
            v-for="part in parts"
            :key="part.start"
            :class="bandClass(part.mode)"
            :style="{ flexGrow: part.end - part.start }"
            :title="`${time(part.start)}–${time(part.end)} ${label(part.mode)}`"
          />
          <b v-if="nowAt !== null" class="now-mark" :style="{ left: `${nowAt}%` }" />
        </div>
        <div class="line ticks" aria-hidden="true">
          <span>{{ stamp(span.start) }}</span><span>{{ stamp(span.end) }}</span>
        </div>
      </template>
      <p class="note">
        <template v-if="!plan">{{ t("devices.noPlan") }}</template>
        <template v-else-if="expired">{{ t("devices.expired") }}</template>
        <template v-else-if="next">{{
          t("devices.nextChange", { mode: label(next.mode), time: stamp(next.start) })
        }}</template>
        <template v-else-if="device">{{ t("devices.noChange") }}</template>
        <template v-else>{{ t("devices.notPlanned") }}</template>
      </p>
      <Button v-if="kind !== 'inverter'" size="lg" @click="emit('plan', [id])">
        <HugeiconsIcon
          :icon="RefreshCwIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-start"
        />{{ t("devices.run.openFor") }}
      </Button>
    </article>

    <section v-if="warnings.length" class="panel warnings" aria-labelledby="warnings-title">
      <h2 id="warnings-title">
        <HugeiconsIcon :icon="Alert02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("devices.warnings")
        }}
      </h2>
      <ul>
        <li v-for="warning in warnings" :key="`${warning.code}\n${warning.message}`">
          <strong>{{
            te(`devices.warning.${warning.code}`)
              ? t(`devices.warning.${warning.code}`)
              : warning.code
          }}</strong>
          <span>{{ warning.message }}</span>
        </li>
      </ul>
    </section>

    <DeviceSchedule
      class="detail-panel"
      :kind="kind"
      :name="name"
      :device="device"
      :parts="parts"
      :current-start="currentSegment?.start"
    />
    <section v-if="kind === 'vehicle'" class="panel" aria-labelledby="plugged-title">
      <h2 id="plugged-title">{{ t("devices.plugged.title") }}</h2>
      <p class="hint">{{ t("devices.plugged.hint") }}</p>
      <Button variant="outline" @click="emit('plan', [id])">
        <HugeiconsIcon
          :icon="CalendarClockIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-start"
        />{{ t("devices.plugged.action") }}
      </Button>
    </section>

    <DeviceRooms v-if="kind === 'heat'" class="detail-panel" :id="id" :zones="zones" />
    <AbsencesPanel v-if="kind === 'heat' && zones.length" :zones="zones" />

    <DeviceFacts class="detail-panel" :kind="kind" :id="id" />
    <ReadingForm :key="kind" :readings="readings" />
  </div>
</template>
<style scoped>
.detail {
  display: grid;
  gap: 18px;
  min-width: 0;
}
.back {
  display: none;
  align-items: center;
  gap: 4px;
  font-size: 14px;
  font-weight: 600;
  color: var(--primary);
}
.back svg {
  width: 17px;
}
.feature {
  border-radius: 24px;
  padding: 30px;
  background: var(--feature);
  color: var(--on-feature);
  --secondary: #d9ee95;
  --secondary-foreground: #204425;
  --primary: #d9ee95;
  --primary-foreground: #14362f;
  --quiet: #d0e4db;
  min-width: 0;
}
.bands {
  position: relative;
  display: flex;
  gap: 3px;
  margin-top: 24px;
}
.bands i {
  flex: 1 1 0;
  min-width: 3px;
  height: 42px;
  border-radius: 5px;
}
.now-mark {
  position: absolute;
  top: -5px;
  bottom: -5px;
  width: 2px;
  margin-left: -1px;
  background: var(--on-feature);
  border-radius: 1px;
}
.band-charge {
  background: #d9ee95;
}
.band-discharge {
  background: #ffbd62;
}
.band-auto {
  background: #8fd3bd;
}
.band-run {
  background: #c9b5ff;
}
.band-off {
  background: #ffffff31;
}
.ticks {
  font-size: 12px;
  color: var(--quiet);
  margin-top: 6px;
}
.note {
  margin: 20px 0 14px;
  font-size: 14px;
  color: var(--quiet);
}
.feature [data-slot="button"] {
  padding: 0 20px;
  height: 42px;
  border-radius: 24px;
}
.panel h2,
.detail-panel :deep(h2) {
  display: flex;
  align-items: center;
  gap: 8px;
}
.hint,
.detail-panel :deep(.hint) {
  color: var(--quiet);
  font-size: 13px;
  margin: 4px 0 12px;
  line-height: 1.5;
}
.warnings {
  border-color: color-mix(in srgb, var(--sun) 55%, var(--border));
  background: color-mix(in srgb, var(--sun) 9%, var(--card));
}
.warnings h2 svg {
  width: 20px;
  color: var(--sun);
}
.warnings ul {
  margin: 8px 0 0;
  padding: 0;
  list-style: none;
  display: grid;
  gap: 10px;
  font-size: 14px;
  line-height: 1.5;
}
.warnings li span {
  display: block;
  color: var(--quiet);
  font-size: 13px;
}
.detail-panel :deep(.scroll) {
  overflow-x: auto;
  margin: 0 -4px;
  padding: 0 4px;
}
.detail-panel :deep(table) {
  width: 100%;
  border-collapse: collapse;
  font-size: 13px;
}
.detail-panel :deep(th) {
  text-align: left;
  font-weight: 600;
  color: var(--quiet);
  padding: 6px 10px 6px 0;
  white-space: nowrap;
}
.detail-panel :deep(td) {
  padding: 7px 10px 7px 0;
  border-top: 1px solid var(--border);
  white-space: nowrap;
}
.detail-panel :deep(.num) {
  text-align: right;
  font-variant-numeric: tabular-nums;
}
.detail-panel :deep(tr[aria-current] td) {
  background: var(--muted);
  font-weight: 600;
}
.detail-panel :deep(.edit),
.detail-panel :deep(.field-link) {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  font-weight: 600;
}
.detail-panel :deep(.edit) {
  color: var(--primary);
}
.detail-panel :deep(.edit svg),
.detail-panel :deep(.field-link svg) {
  width: 15px;
  height: 15px;
}
@media (max-width: 790px) {
  .back {
    display: inline-flex;
  }
  .feature {
    padding: 20px;
  }
}
</style>
