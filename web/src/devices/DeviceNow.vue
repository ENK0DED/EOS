<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { HugeiconsIcon } from "@hugeicons/vue";
import type { Device } from "@/domain";
import type { DeviceKind } from "./model";

import { CalendarClockIcon } from "@hugeicons/core-free-icons";
import DeviceGlyph from "./DeviceGlyph.vue";
import { Badge } from "@/components/ui/badge";
import { modeLabel } from "./modes";
const props = defineProps<{ id: string; kind: DeviceKind; name: string; device: Device | null }>();
const { t, te } = useI18n();
const { now } = useHome();
const { num, stamp, power } = useFormat();
const current = computed(() => {
  const entries = props.device?.entries ?? [];
  return entries.find((entry) => entry.start <= now.value && now.value < entry.end) ?? null;
});
const reading = computed(() => props.device?.reading);
const measured = computed(() => (reading.value?.powerFresh ? reading.value : null));
const reported = computed(() => (reading.value?.mode ? reading.value : null));
const differs = computed(() => {
  const active = reported.value;
  const planned = current.value?.code;
  if (!active?.modeFresh || !active.code || !planned) return false;
  return !active.code.endsWith(".other") && !planned.endsWith(".other") && active.code !== planned;
});
</script>
<template>
  <div class="line head">
    <div class="name">
      <DeviceGlyph :kind="kind" />
      <div>
        <h2 id="device-title">{{ name }}</h2>
        <small>{{ t(`devices.kind.${kind}`) }} · <span class="id">{{ id }}</span></small>
      </div>
    </div>
    <Badge v-if="measured" variant="secondary">{{ t("devices.now.powerMeasured") }}</Badge>
    <Badge v-else-if="current" variant="secondary">{{ t("devices.plannedNow") }}</Badge>
    <Badge v-else variant="secondary">{{ t("devices.notPlanned") }}</Badge>
  </div>

  <div class="window">
    <HugeiconsIcon :icon="CalendarClockIcon" :stroke-width="2" aria-hidden="true" />{{
      current ? t("devices.now.modePlanned") : t("devices.now.title")
    }}
    <strong>{{ current ? modeLabel(kind, current.mode, t, te) : "–" }}</strong>
  </div>
  <dl v-if="reported?.mode" class="now">
    <div>
      <dt>{{ t("devices.now.reported") }}</dt>
      <dd>{{ modeLabel(kind, reported.mode, t, te) }}</dd>
    </div>
    <div v-if="reported.at !== null">
      <dt>{{ t("devices.now.transition") }}</dt>
      <dd>{{ stamp(reported.at) }}</dd>
    </div>
  </dl>
  <p v-if="differs" role="status" class="difference">{{ t("devices.now.differs") }}</p>
  <p v-else-if="reported && !reported.modeFresh">{{ t("devices.now.unconfirmed") }}</p>
  <dl v-if="measured" class="now">
    <div v-if="measured.power !== null">
      <dt>{{ t("devices.now.powerMeasured") }}</dt>
      <dd>{{ power(measured.power) }}</dd>
    </div>
    <div v-if="measured.at !== null">
      <dt>{{ t("devices.now.measuredAt") }}</dt>
      <dd>{{ stamp(measured.at) }}</dd>
    </div>
    <div v-if="current?.power != null">
      <dt>{{ t("devices.now.powerPlanned") }}</dt>
      <dd>{{ power(current!.power) }}</dd>
    </div>
    <div v-if="current?.soc != null">
      <dt>{{ t("devices.now.socPlanned") }}</dt>
      <dd>{{ num(current!.soc, 0) }} %</dd>
    </div>
  </dl>
  <dl v-else-if="current" class="now">
    <div v-if="current.soc !== null">
      <dt>{{ t("devices.now.soc") }}</dt>
      <dd>{{ num(current.soc, 0) }} %</dd>
    </div>
    <div v-if="current.power !== null">
      <dt>{{ t("devices.now.power") }}</dt>
      <dd>{{ power(current.power) }}</dd>
    </div>
    <div v-if="current.heat !== null">
      <dt>{{ t("devices.now.heat") }}</dt>
      <dd>{{ power(current.heat) }}</dd>
    </div>
    <div v-if="current.factor !== null && current.factor !== 1">
      <dt>{{ t("devices.now.factor") }}</dt>
      <dd>{{ num(current.factor * 100, 0) }} %</dd>
    </div>
  </dl>
</template>
<style scoped>
.head {
  align-items: flex-start;
}
.name {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}
.name .device-icon {
  --icon: #d9ee95;
  background: #ffffff1c;
}
.head h2 {
  font-size: 23px;
  overflow-wrap: anywhere;
}
.name small {
  color: var(--quiet);
  font-size: 13px;
}
.id {
  font-family: ui-monospace, monospace;
  font-size: 12px;
}
.window {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-top: 28px;
  font-size: 14px;
  color: var(--quiet);
}
.window svg {
  width: 17px;
}
.window strong {
  display: block;
  width: 100%;
  font-size: clamp(30px, 3.8vw, 48px);
  font-weight: 500;
  line-height: 1.15;
  letter-spacing: -0.045em;
  color: var(--on-feature);
  overflow-wrap: anywhere;
}
.now {
  display: flex;
  flex-wrap: wrap;
  gap: 10px 28px;
  margin: 14px 0 0;
}
.difference {
  margin-top: 12px;
  padding-left: 10px;
  border-left: 3px solid var(--sun);
  font-weight: 600;
}
.now dt {
  font-size: 12px;
  color: var(--quiet);
}
.now dd {
  overflow-wrap: anywhere;
  margin: 0;
  font-size: 18px;
  font-weight: 600;
}
@media (max-width: 790px) {
  .window {
    margin-top: 16px;
  }
}
</style>
