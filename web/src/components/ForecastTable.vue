<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { shallowRef } from "vue";
import type { Slot } from "@/domain";
import { Button } from "./ui/button";
import { metrics, origin, value } from "./chart";
import { useForecastFormat } from "./forecastformat";

defineProps<{ slots: readonly Slot[]; selected: Slot }>();
const { t } = useI18n();
const { text, channelLabel, stamp } = useForecastFormat();
const table = shallowRef(false);
const tableKeys = Object.values(metrics).flat();
</script>
<template>
  <div class="table-wrap">
    <Button variant="outline" :aria-expanded="table" @click="table = !table">{{
      t("ui.table")
    }}</Button>
    <div v-if="table" class="scroll" tabindex="0">
      <table>
        <caption class="sr-only">
          {{ t("ui.table") }}
        </caption>
        <thead>
          <tr>
            <th>{{ t("ui.interval") }}</th>
            <th v-for="k in tableKeys" :key="k">{{ channelLabel(k) }}</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="slot in slots"
            :key="slot.start"
            :aria-current="slot.start === selected.start || undefined"
          >
            <th scope="row">{{ stamp(slot.start) }}</th>
            <td v-for="k in tableKeys" :key="k">
              {{ text(slot, k) }}
              <small v-if="value(slot, k) != null">{{ t("ui." + origin(slot, k)) }}</small>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>
<style scoped>
td small {
  display: block;
  color: var(--quiet);
}

.scroll {
  overflow: auto;
  max-height: 440px;
  margin-top: 15px;
}
table {
  width: 100%;
  white-space: nowrap;
  text-align: right;
  font-size: 13px;
}
th,
td {
  padding: 10px;
  border-bottom: 1px solid var(--border);
}
thead {
  position: sticky;
  top: 0;
  background: var(--muted);
}
</style>
