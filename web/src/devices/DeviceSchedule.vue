<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useFormat } from "@/format";
import type { Device } from "@/domain";

import type { DeviceKind, Segment } from "./model";
import { bandClass, modeLabel } from "./modes";
const props = defineProps<{
  kind: DeviceKind;
  name: string;
  device: Device | null;
  parts: readonly Segment[];
  currentStart?: number;
}>();
const { t, te } = useI18n();
const { num, stamp, time, power } = useFormat();
const hasHeat = computed(() => (props.device?.entries ?? []).some((entry) => entry.heat !== null));
const hasSoc = computed(() => (props.device?.entries ?? []).some((entry) => entry.soc !== null));
const hasEnergy = computed(
  () =>
    props.kind === "appliance" &&
    (props.device?.entries ?? []).some((entry) => entry.energy !== null),
);
const hasSolarLimit = computed(() => props.parts.some((part) => part.solarLimit !== null));
const hasPower = computed(() =>
  (props.device?.entries ?? []).some((entry) => entry.power !== null),
);
</script>
<template>
  <section class="panel" aria-labelledby="schedule-title">
    <h2 id="schedule-title">{{ t("devices.schedule.title") }}</h2>
    <p class="muted mt-1 mb-4">{{ t("devices.schedule.hint") }}</p>
    <p v-if="parts.length === 0" class="muted">{{ t("devices.schedule.empty") }}</p>
    <div v-else class="overflow-x-auto">
      <table class="data-table whitespace-nowrap">
        <caption class="sr-only">
          {{ t("devices.schedule.caption", { name }) }}
        </caption>
        <thead>
          <tr>
            <th scope="col">{{ t("devices.schedule.start") }}</th>
            <th scope="col">{{ t("devices.schedule.end") }}</th>
            <th scope="col">{{ t("devices.schedule.mode") }}</th>
            <th v-if="hasPower" scope="col" class="num">{{ t("devices.schedule.power") }}</th>
            <th v-if="hasSolarLimit" scope="col" class="num">
              {{ t("devices.schedule.solarLimit") }}
            </th>
            <th v-if="hasHeat" scope="col" class="num">{{ t("devices.now.heat") }}</th>
            <th v-if="hasEnergy" scope="col" class="num">{{ t("devices.schedule.energy") }}</th>
            <th v-if="hasSoc" scope="col" class="num whitespace-normal">
              {{ t("devices.schedule.soc") }}
            </th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="part in parts"
            :key="part.start"
            :aria-current="currentStart === part.start ? 'true' : undefined"
          >
            <td>{{ stamp(part.start) }}</td>
            <td>{{ time(part.end) }}</td>
            <td>
              <i :class="['dot', bandClass(part.mode)]" aria-hidden="true" />{{
                modeLabel(kind, part.mode, t, te)
              }}
            </td>
            <td v-if="hasPower" class="num">{{ power(part.power) }}</td>
            <td v-if="hasSolarLimit" class="num">{{ power(part.solarLimit) }}</td>
            <td v-if="hasHeat" class="num">{{ power(part.heat) }}</td>
            <td v-if="hasEnergy" class="num">
              {{ part.energy === null ? "–" : `${num(part.energy, 2)} kWh` }}
            </td>
            <td v-if="hasSoc" class="num">
              {{ part.soc === null ? "–" : `${num(part.soc, 0)} %` }}
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>
<style scoped>
.dot {
  display: inline-block;
  width: 9px;
  height: 9px;
  border-radius: 6px;
  margin-right: 8px;
  vertical-align: 0;
}
</style>
