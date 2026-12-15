<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { computed } from "vue";
import { modeLabel } from "@/devices/modes";
import { useFormat } from "@/format";
import { segments, type Device, type Slot } from "@/domain";

const props = defineProps<{
  devices: readonly Device[];
  selected: Slot;
  x: (instant: number) => number;
}>();
const { t, te } = useI18n();
const { stamp } = useFormat();
const tracks = computed(() =>
  props.devices
    .filter((d) => d.entries.length)
    .map((d) => ({ ...d, entries: segments(d.entries, true) })),
);
</script>
<template>
  <div v-if="tracks.length" class="schedule">
    <h3>{{ t("ui.schedule") }}</h3>
    <RouterLink
      v-for="device in tracks"
      :key="device.id"
      :to="{ name: 'device', params: { id: device.id } }"
    >
      <span>{{ device.name || device.id }}</span>
      <template v-for="entry in device.entries" :key="entry.start">
        <small v-if="entry.start <= selected.start && entry.end > selected.start">{{
          modeLabel(device.kind, entry.mode, t, te)
        }}</small>
      </template>
      <div class="track">
        <b
          v-for="e in device.entries"
          :key="e.start"
          :style="{
            left: x(e.start) + '%',
            width: x(e.end) - x(e.start) + '%',
          }"
          :class="{
            idle: ['OFF', 'IDLE', 'DEFER', 'PAUSE'].includes(e.mode),
            discharge: (e.peak ?? 0) < 0,
          }"
          :title="stamp(e.start) + ' · ' + modeLabel(device.kind, e.mode, t, te)"
        />
        <i class="cursor" />
      </div>
    </RouterLink>
  </div>
</template>
<style scoped>
.schedule {
  font-size: 14px;
}
.schedule h3 {
  font-size: 17px;
  font-weight: 650;
  margin-bottom: 12px;
}
.schedule a {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 5px;
  flex-wrap: wrap;
  margin-bottom: 12px;
  overflow-wrap: anywhere;
}
.schedule small {
  color: var(--quiet);
}
.schedule a:hover {
  color: var(--primary);
}
.track {
  position: relative;
  width: 100%;
  height: 17px;
  background: var(--muted);
  overflow: hidden;
  border-radius: 5px;
}
.track b {
  position: absolute;
  inset-block: 0;
  background: var(--usage);
  border-right: 1px solid var(--card);
}
.track b.discharge {
  background: var(--charge);
}
.track b.idle {
  opacity: 0.16;
}
.track .cursor {
  border-color: var(--foreground);
  background: var(--card);
  width: 2px;
}
</style>
