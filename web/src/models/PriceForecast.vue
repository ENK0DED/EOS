<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { EuroIcon, Settings01Icon } from "@hugeicons/core-free-icons";
import type { Models } from "@/api";
import { Button } from "@/components/ui/button";
import { useProviders } from "@/settings/providernames";
import { modelUnit } from "./messages";

defineProps<{ forecast: Models["price_forecast"] }>();
const { t, locale } = useI18n();
const { nameOf } = useProviders();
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
      <dl class="facts grid content-start gap-3">
        <div>
          <dt>{{ t("models.price.provider") }}</dt>
          <dd>
            {{ forecast.provider ? nameOf(forecast.provider) : t("models.price.none") }}
            <span v-if="forecast.provider" class="hint block font-normal">
              {{ t(forecast.uses_price_history ? "models.price.ets" : "models.price.unused") }}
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
      <table
        v-if="forecast.benchmark.length"
        class="data-table self-start"
        :aria-label="t('models.price.benchmark')"
      >
        <caption>
          {{ t("models.price.sample") }}
          {{ t("models.mae") }}
        </caption>
        <thead>
          <tr>
            <th scope="col">{{ t("models.price.window") }}</th>
            <th scope="col" class="num">{{ t("models.averageError") }} (€/MWh)</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="row in forecast.benchmark"
            :key="row.days"
            :aria-current="row.days === forecast.lookback_days || undefined"
          >
            <th scope="row">{{ days(row.days) }}</th>
            <td class="num">{{ numbers.format(row.mae_eur_mwh) }}</td>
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
</style>
