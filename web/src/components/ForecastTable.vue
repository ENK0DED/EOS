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
    <div v-if="table" class="mt-4 max-h-110 overflow-auto" tabindex="0">
      <table class="data-table whitespace-nowrap">
        <caption class="sr-only">
          {{ t("ui.table") }}
        </caption>
        <thead class="sticky top-0 bg-muted">
          <tr>
            <th scope="col">{{ t("ui.interval") }}</th>
            <th v-for="k in tableKeys" :key="k" scope="col" class="num">{{ channelLabel(k) }}</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="slot in slots"
            :key="slot.start"
            :aria-current="slot.start === selected.start || undefined"
          >
            <th scope="row">{{ stamp(slot.start) }}</th>
            <td v-for="k in tableKeys" :key="k" class="num">
              {{ text(slot, k) }}
              <small v-if="value(slot, k) != null" class="hint block">{{
                t("ui." + origin(slot, k))
              }}</small>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>
