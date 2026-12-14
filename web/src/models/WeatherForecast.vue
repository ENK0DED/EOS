<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Settings01Icon, SunCloud01Icon } from "@hugeicons/core-free-icons";
import type { Models } from "@/api";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { useFormat } from "@/format";

const props = defineProps<{ weather: NonNullable<Models["weather"]> }>();
const { t, locale } = useI18n();
const { fullStamp } = useFormat();
const settings = computed(() => t("models.settings", { section: t("settings.section.weather") }));
const remaining = computed(() => {
  const hours = props.weather.remaining_hours;
  if (hours === null) return "–";
  return hours.toLocaleString(locale.value, {
    style: "unit",
    unit: "hour",
    unitDisplay: "long",
    maximumFractionDigits: 2,
  });
});
</script>

<template>
  <section class="panel grid gap-4 text-sm wrap-anywhere" aria-labelledby="weather-forecast">
    <header class="line">
      <div class="flex items-center gap-3">
        <span class="device-icon">
          <HugeiconsIcon :icon="SunCloud01Icon" :stroke-width="2" aria-hidden="true" />
        </span>
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
          <h2 id="weather-forecast">{{ t("models.weather.title") }}</h2>
          <Badge variant="secondary" :class="weather.state">
            {{ t("models.weather.state." + weather.state) }}
          </Badge>
        </div>
      </div>
      <Button as-child variant="ghost" size="icon-lg">
        <RouterLink to="/settings/weather" :aria-label="settings" :title="settings">
          <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
        </RouterLink>
      </Button>
    </header>
    <p v-if="weather.reason" lang="en" :class="weather.state">{{ weather.reason }}</p>
    <dl class="grid gap-3 border-t pt-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-5">
      <div>
        <dt>{{ t("models.weather.active") }}</dt>
        <dd>{{ weather.active_provider ?? "–" }}</dd>
      </div>
      <div>
        <dt>{{ t("models.weather.primary") }}</dt>
        <dd>{{ weather.provider ?? t("settings.unset") }}</dd>
      </div>
      <div>
        <dt>{{ t("models.weather.success") }}</dt>
        <dd>
          <time v-if="weather.last_success_at" :datetime="weather.last_success_at">
            {{ fullStamp(Date.parse(weather.last_success_at)) }}
          </time>
          <template v-else>–</template>
        </dd>
      </div>
      <div>
        <dt>{{ t("models.weather.coverage") }}</dt>
        <dd>{{ remaining }}</dd>
      </div>
      <div v-if="weather.coverage_end">
        <dt>{{ t("models.weather.end") }}</dt>
        <dd>
          <time :datetime="weather.coverage_end">{{
            fullStamp(Date.parse(weather.coverage_end))
          }}</time>
        </dd>
      </div>
    </dl>
  </section>
</template>

<style scoped>
dt {
  color: var(--quiet);
  font-size: 13px;
}
dd {
  font-weight: 600;
}
.ready {
  color: var(--good);
}
.error {
  color: var(--danger);
}
p.fallback,
p.stale {
  border-inline-start: 3px solid var(--sun);
  padding-inline-start: 10px;
}
</style>
