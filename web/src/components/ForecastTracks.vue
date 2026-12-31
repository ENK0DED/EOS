<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { computed } from "vue";
import { bandClass, modeLabel } from "@/devices/modes";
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
      <span>{{ device.name }}</span>
      <template v-for="entry in device.entries" :key="entry.start">
        <small class="hint" v-if="entry.start <= selected.start && entry.end > selected.start">{{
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
          :class="bandClass(e.mode)"
          :title="stamp(e.start) + ', ' + modeLabel(device.kind, e.mode, t, te)"
        />
        <i class="cursor" />
      </div>
    </RouterLink>
  </div>
</template>
<style scoped>
.schedule {
  font-size: 0.875rem;
}
.schedule h3 {
  font-size: 1rem;
  font-weight: 600;
  margin-bottom: 12px;
}
.schedule a {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px;
  flex-wrap: wrap;
  margin-bottom: 12px;
  overflow-wrap: anywhere;
}
@media (pointer: coarse) {
  .schedule a {
    min-height: 44px;
  }
}
.schedule a:hover {
  color: var(--primary);
}
.track {
  position: relative;
  width: 100%;
  height: 17px;
  background: var(--surface-container);
  overflow: hidden;
  border-radius: 6px;
}
.track b {
  position: absolute;
  inset-block: 0;
  border-right: 1px solid var(--surface);
}
.track .cursor {
  border-color: var(--on-surface);
  background: var(--surface);
  width: 2px;
}
</style>
