<script setup lang="ts">
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { HugeiconsIcon } from "@hugeicons/vue";
import { RouterLink } from "vue-router";
import { Button } from "@/components/ui/button";
import { SlidersHorizontalIcon, UnfoldLessIcon, UnfoldMoreIcon } from "@hugeicons/core-free-icons";

import { roomBands } from "./model";
import { useRoomNames } from "./rooms";
const props = defineProps<{ id: string; zones: readonly string[] }>();
const { t } = useI18n();
const nameOf = useRoomNames();
const { num, stamp, time } = useFormat();
const { thermal, now } = useHome();
const roomPlans = computed(() =>
  (thermal.value ?? [])
    .filter((item) => item.source === props.id || props.zones.includes(item.zone_id))
    .map((item) => {
      const bands = roomBands(item.intervals);
      return {
        zone: item.zone_id,
        name: nameOf(item.zone_id),
        validUntil: Date.parse(item.valid_until),
        bands,
        current: bands.find((band) => band.start <= now.value && now.value < band.end) ?? null,
      };
    }),
);
const expanded = shallowRef<Record<string, boolean>>({});
const bandLimit = 8;
</script>
<template>
  <section class="panel" aria-labelledby="rooms-title">
    <h2 id="rooms-title">{{ t("devices.thermal.title") }}</h2>
    <p class="muted mt-1 mb-4">{{ t("devices.thermal.hint") }}</p>
    <p v-if="roomPlans.length === 0" class="muted">{{ t("devices.thermal.none") }}</p>
    <div v-for="room in roomPlans" :key="room.zone" class="room">
      <div class="line">
        <h3>{{ room.name }}</h3>
        <small v-if="Number.isFinite(room.validUntil)" class="hint">{{
          t("devices.thermal.validUntil", { time: stamp(room.validUntil) })
        }}</small>
      </div>
      <p v-if="room.current" class="room-now">
        {{
          t("devices.thermal.current", {
            target: num(room.current.target, 1),
            min: num(room.current.min, 1),
            max: num(room.current.max, 1),
          })
        }}
      </p>
      <div class="overflow-x-auto">
        <table class="data-table whitespace-nowrap">
          <caption class="sr-only">
            {{ t("devices.thermal.caption", { zone: room.name }) }}
          </caption>
          <thead>
            <tr>
              <th scope="col">{{ t("devices.thermal.from") }}</th>
              <th scope="col">{{ t("devices.thermal.until") }}</th>
              <th scope="col" class="num">{{ t("devices.thermal.target") }}</th>
              <th scope="col" class="num">{{ t("devices.thermal.range") }}</th>
              <th scope="col">{{ t("devices.thermal.heating") }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="band in expanded[room.zone] ? room.bands : room.bands.slice(0, bandLimit)"
              :key="band.start"
            >
              <td>{{ stamp(band.start) }}</td>
              <td>{{ time(band.end) }}</td>
              <td class="num">{{ num(band.target, 1) }} °C</td>
              <td class="num">{{ num(band.min, 1) }}–{{ num(band.max, 1) }} °C</td>
              <td>
                {{ band.heating ? t("devices.thermal.allowed") : t("devices.thermal.blocked") }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <Button
        v-if="room.bands.length > bandLimit"
        variant="text"
        size="sm"
        :aria-expanded="expanded[room.zone] ? 'true' : 'false'"
        @click="expanded = { ...expanded, [room.zone]: !expanded[room.zone] }"
        ><HugeiconsIcon
          :icon="expanded[room.zone] ? UnfoldLessIcon : UnfoldMoreIcon"
          :stroke-width="2"
          aria-hidden="true"
        />{{
          expanded[room.zone]
            ? t("devices.thermal.showLess")
            : t("devices.thermal.showAll", { count: room.bands.length })
        }}</Button
      >
      <RouterLink
        class="edit"
        :to="{
          name: 'settings',
          params: { section: 'heating' },
          query: { path: `thermal/zones/${room.zone}` },
        }"
      >
        <HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
          t("devices.settings.edit")
        }}
      </RouterLink>
    </div>
  </section>
</template>
<style scoped>
.room + .room {
  margin-top: 20px;
  padding-top: 14px;
  border-top: 1px solid var(--outline-variant);
}
.room h3 {
  font-size: 1rem;
  font-weight: 600;
}
.room-now {
  font-size: 1rem;
  font-weight: 600;
  margin: 6px 0 10px;
}
.room .edit {
  margin-top: 8px;
}
</style>
