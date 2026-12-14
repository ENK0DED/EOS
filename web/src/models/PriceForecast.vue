<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { EuroIcon, Settings01Icon } from "@hugeicons/core-free-icons";
import type { Models } from "@/api";
import { Button } from "@/components/ui/button";
import { modelUnit } from "./messages";

defineProps<{ forecast: NonNullable<Models["price_forecast"]> }>();
const etsProviders = new Set([
  "ElecPriceAkkudoktor",
  "ElecPriceEnergyCharts",
  "ElecPriceSMARD",
  "ElecPriceTibber",
  "ElecPriceResidualLoad",
]);
const { t, locale } = useI18n();
const numbers = computed(
  () => new Intl.NumberFormat(locale.value, { maximumSignificantDigits: 6 }),
);
const days = (count: number) => `${count} ${modelUnit("days", count, locale.value)}`;
const settings = computed(() => t("models.settings", { section: t("settings.section.prices") }));
</script>

<template>
  <section class="panel grid gap-4 text-sm wrap-anywhere" aria-labelledby="price-forecast">
    <header class="line">
      <div class="flex items-center gap-3">
        <span class="device-icon">
          <HugeiconsIcon :icon="EuroIcon" :stroke-width="2" aria-hidden="true" />
        </span>
        <h2 id="price-forecast">{{ t("models.price.title") }}</h2>
      </div>
      <Button as-child variant="ghost" size="icon-lg">
        <RouterLink to="/settings/prices" :aria-label="settings" :title="settings">
          <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
        </RouterLink>
      </Button>
    </header>
    <div class="grid gap-4 border-t pt-4 sm:grid-cols-2 sm:gap-8">
      <dl class="grid content-start gap-3">
        <div>
          <dt>{{ t("models.price.provider") }}</dt>
          <dd>
            {{ forecast.provider ?? t("models.price.none") }}
            <span v-if="forecast.provider" class="block muted font-normal">
              {{
                t(etsProviders.has(forecast.provider) ? "models.price.ets" : "models.price.unused")
              }}
            </span>
          </dd>
        </div>
        <div>
          <dt>{{ t("models.price.window") }}</dt>
          <dd>{{ days(forecast.lookback_days) }}</dd>
        </div>
        <div v-if="forecast.last_fit">
          <dt>{{ t("models.price.fit") }}</dt>
          <dd>
            {{
              t("models.price.inputs", {
                samples: numbers.format(forecast.last_fit.samples),
                minutes: numbers.format(forecast.last_fit.interval_seconds / 60),
                slots: numbers.format(forecast.last_fit.forecast_slots),
              })
            }}
          </dd>
        </div>
        <div>
          <dt>{{ t("models.price.history") }}</dt>
          <dd>{{ t(forecast.keep_history ? "models.price.keep" : "models.price.cleanup") }}</dd>
        </div>
      </dl>
      <table v-if="forecast.benchmark.length" :aria-label="t('models.price.benchmark')">
        <caption>
          {{ t("models.price.sample") }}
          {{ t("models.mae") }}
        </caption>
        <thead>
          <tr>
            <th scope="col">{{ t("models.price.window") }}</th>
            <th scope="col" class="text-right">MAE (€/MWh)</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in forecast.benchmark"
            :key="row.days"
            :class="{ selected: row.days === forecast.lookback_days }"
          >
            <th scope="row" class="font-normal">{{ days(row.days) }}</th>
            <td class="text-right tabular-nums">{{ numbers.format(row.mae_eur_mwh) }}</td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.device-icon {
  --icon: var(--tariff);
}
dt,
thead th,
caption {
  color: var(--quiet);
  font-size: 13px;
}
dd,
td,
.selected th {
  font-weight: 600;
}
table {
  text-align: left;
  align-self: start;
}
th,
td {
  padding: 2px 6px;
}
.selected {
  background: var(--muted);
}
caption {
  caption-side: bottom;
  margin-top: 6px;
  text-align: left;
}
</style>
