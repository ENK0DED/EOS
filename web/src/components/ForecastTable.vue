<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import type { Slot } from "@/domain";
import { Button } from "./ui/button";
import { metrics, origin, value } from "./chart";
import { useForecastFormat } from "./forecastformat";

defineProps<{ slots: readonly Slot[]; selected: Slot }>();
const { t } = useI18n();
const { text, channelLabel, stamp } = useForecastFormat();
const tableKeys = Object.values(metrics).flat();
</script>
<template>
  <Collapsible class="table-wrap">
    <div class="flex flex-wrap gap-2">
      <slot />
      <Button as-child variant="text"
        ><CollapsibleTrigger
          ><HugeiconsIcon
            :icon="ArrowDown01Icon"
            :stroke-width="2"
            aria-hidden="true"
            class="transition-transform in-aria-expanded:rotate-180"
          />{{ t("ui.table") }}</CollapsibleTrigger
        ></Button
      >
    </div>
    <CollapsiblePanel class="mt-4 max-h-110 overflow-auto" tabindex="0">
      <table class="data-table whitespace-nowrap">
        <caption class="sr-only">
          {{ t("ui.table") }}
        </caption>
        <thead class="sticky top-0 bg-surface-container">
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
    </CollapsiblePanel>
  </Collapsible>
</template>
