<script setup lang="ts">
/** The cheapest and dearest hour of each day, and the range of a price that is not set yet. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import type { Overview } from "@/api";
import { useFormat } from "@/format";
import { Button } from "./ui/button";
import { ChartContainer } from "./ui/chart";
import { dayRange, outlookChart } from "./outlook";

const props = defineProps<{ price: NonNullable<Overview["price"]> }>();
const { t } = useI18n();
const { day, num, tick: mark, shortDate, stamp, exactTime } = useFormat();
const chart = computed(() =>
  outlookChart(
    props.price,
    props.price.daily.map(({ day }) => day),
  ),
);
const rows = computed(() =>
  props.price.daily.map((row) => ({
    ...row,
    range: dayRange(props.price.band, (at) => day(at) === day(row.day)),
  })),
);
const span = (key: "fromTo" | "outlookEnds", low: number, high: number) =>
  t(`ui.${key}`, { low: num(low, 1), high: num(high, 1) });
const legend = [
  { key: "price", look: "h-0.5 bg-on-surface" },
  { key: "narrow", look: "h-3 border border-tariff bg-tariff/35" },
  { key: "wide", look: "h-3 border border-tariff bg-tariff/10" },
] as const;
</script>

<template>
  <section class="panel grid min-w-0 gap-4">
    <div class="grid gap-1">
      <h2>{{ t("ui.priceOutlook") }}</h2>
      <p class="muted">{{ t("ui.priceOutlookHint", { unit: price.unit }) }}</p>
    </div>
    <figure v-if="chart" class="grid min-w-0 gap-3">
      <div class="h-48 ps-10 pb-6">
        <ChartContainer
          :config="{ price: { label: t('ui.price'), color: 'var(--tariff)' } }"
          class="relative aspect-auto"
        >
          <div
            v-for="tick in chart.ticks"
            :key="tick.value"
            class="absolute w-full border-t border-dashed"
            :style="{ bottom: tick.at + '%' }"
          >
            <span class="absolute end-full -translate-y-1/2 pe-2 tabular-nums">{{
              mark(tick.value, chart.step)
            }}</span>
          </div>
          <svg
            viewBox="0 0 100 100"
            preserveAspectRatio="none"
            aria-hidden="true"
            class="absolute inset-0 size-full text-tariff"
          >
            <path
              v-for="{ part, opacity } in [
                { part: 'wide', opacity: 0.1 },
                { part: 'narrow', opacity: 0.25 },
              ] as const"
              :key="part"
              :d="chart[part]"
              fill="currentColor"
              :fill-opacity="opacity"
              stroke="currentColor"
              vector-effect="non-scaling-stroke"
            />
            <path
              v-for="part in ['known', 'estimated'] as const"
              :key="part"
              :d="chart[part]"
              fill="none"
              class="stroke-on-surface"
              stroke-width="2.2"
              :stroke-dasharray="part === 'estimated' ? '5 3' : undefined"
              vector-effect="non-scaling-stroke"
            />
          </svg>
          <span
            v-for="{ day: start, at } in chart.days"
            :key="start"
            class="absolute top-full border-s ps-1 pt-1 whitespace-nowrap"
            :style="{ left: at + '%' }"
            >{{ shortDate(start) }}</span
          >
        </ChartContainer>
      </div>
      <figcaption class="grid gap-2">
        <ul class="flex flex-wrap gap-x-4 gap-y-1">
          <li v-for="{ key, look } in legend" :key="key" class="hint flex items-center gap-1.5">
            <i aria-hidden="true" class="w-4 rounded-md" :class="look" />{{
              t(`ui.outlook_${key}`)
            }}
          </li>
        </ul>
        <p v-if="price.estimated_from" class="hint">
          {{ t("ui.outlookFrom", { time: stamp(price.estimated_from) }) }}
        </p>
      </figcaption>
    </figure>
    <div v-if="price.daily.length" class="overflow-x-auto" tabindex="0">
      <table class="data-table whitespace-nowrap">
        <caption class="sr-only">
          {{ t("ui.priceOutlook") }}
        </caption>
        <thead>
          <tr>
            <th scope="col">{{ t("ui.day") }}</th>
            <th scope="col" class="num">{{ t("ui.lowest") }}</th>
            <th scope="col" class="num">{{ t("ui.highest") }}</th>
            <th scope="col" class="num">{{ t("ui.average") }}</th>
          </tr>
        </thead>
        <tbody>
          <template v-for="row in rows" :key="row.day">
            <tr>
              <th scope="row" :rowspan="row.range ? 2 : 1">{{ shortDate(row.day) }}</th>
              <td class="num">
                {{ num(row.lowest, 1) }} <small class="hint">{{ exactTime(row.lowest_at) }}</small>
              </td>
              <td class="num">
                {{ num(row.highest, 1) }}
                <small class="hint">{{ exactTime(row.highest_at) }}</small>
              </td>
              <td class="num">{{ num(row.mean, 1) }}</td>
            </tr>
            <tr v-if="row.range">
              <td colspan="3" class="hint num whitespace-normal">
                {{
                  t("ui.outlookRange", {
                    narrow: span("outlookEnds", row.range.narrow.low, row.range.narrow.high),
                    wide: span("outlookEnds", row.range.wide.low, row.range.wide.high),
                  })
                }}
              </td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
    <Collapsible v-if="price.band?.length">
      <Button as-child variant="text"
        ><CollapsibleTrigger
          ><HugeiconsIcon
            :icon="ArrowDown01Icon"
            :stroke-width="2"
            aria-hidden="true"
            class="transition-transform in-aria-expanded:rotate-180"
          />{{ t("ui.outlookByHour") }}</CollapsibleTrigger
        ></Button
      >
      <CollapsiblePanel class="mt-4 md:max-h-110 md:overflow-auto" tabindex="0">
        <table class="data-table">
          <caption class="sr-only">
            {{ t("ui.outlookByHour") }}
          </caption>
          <thead class="sticky top-0 bg-surface-container">
            <tr>
              <th scope="col">{{ t("ui.outlookHour") }}</th>
              <th scope="col" class="num">{{ t("ui.outlook_narrow") }}</th>
              <th scope="col" class="num">{{ t("ui.outlook_wide") }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in price.band" :key="row.time">
              <th scope="row">{{ stamp(row.time) }}</th>
              <td class="num">{{ span("fromTo", row.p25, row.p75) }}</td>
              <td class="num">{{ span("fromTo", row.p10, row.p90) }}</td>
            </tr>
          </tbody>
        </table>
      </CollapsiblePanel>
    </Collapsible>
  </section>
</template>
