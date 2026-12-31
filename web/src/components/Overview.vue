<script setup lang="ts">
import { modeLabel } from "@/devices/modes";
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ArrowRight01Icon,
  CalendarDaysIcon,
  EnergyIcon,
  PlayIcon,
} from "@hugeicons/core-free-icons";
import { Button } from "./ui/button";
import Flow from "./Flow.vue";
import Forecast from "./Forecast.vue";
import DeviceGlyph from "@/devices/DeviceGlyph.vue";
import PlanNotice from "@/devices/PlanNotice.vue";
import PlanButton from "@/devices/PlanButton.vue";
import RunDialog from "@/devices/RunDialog.vue";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import { segments } from "@/domain";
import type { DeviceKind, Entry } from "@/domain/types";
import { Message } from "@/components/ui/message";
const { t, te } = useI18n();
const { model, now, busy, plan, offline } = useHome();
const { price, money, num, time, date, day, endTime } = useFormat();
const open = shallowRef(false);
const rows = computed(() =>
  model.value.devices
    .filter((d) => d.kind !== "inverter" || d.entries.length)
    .map((device) => {
      const entries = segments(device.entries).filter(
        (e) => e.end > now.value && (e.start <= now.value || day(e.start) === day(now.value)),
      );
      const entry = entries.find((e) => e.mode !== "OFF" && e.mode !== "IDLE") ?? entries[0];
      return { device, entry };
    }),
);
/** What the plan does and when. */
const planOf = (kind: DeviceKind, { mode, start, end }: Pick<Entry, "mode" | "start" | "end">) =>
  t("ui.modeSpan", {
    mode: modeLabel(kind, mode, t, te),
    start: time(start),
    end: endTime(start, end),
  });
const today = computed(() => {
  const slots = model.value.slots.filter(
    (s) => day(s.start) === day(now.value) && s.cost != null && s.revenue != null,
  );
  if (!slots.length) return null;
  const cost = slots.reduce((sum, s) => sum + (s.cost ?? 0), 0);
  const revenue = slots.reduce((sum, s) => sum + (s.revenue ?? 0), 0);
  return { cost, revenue, net: cost - revenue };
});
</script>
<template>
  <div class="page-title line">
    <h1>{{ t("ui.title") }}</h1>
    <span class="muted"
      ><HugeiconsIcon :icon="CalendarDaysIcon" :stroke-width="2" aria-hidden="true" />{{
        date(now)
      }}</span
    >
  </div>
  <Message v-for="notice in model.warnings" :key="JSON.stringify(notice)" tone="warning" page>
    <PlanNotice :notice="notice" named />
  </Message>
  <div class="overview">
    <Flow />
    <section class="panel agenda">
      <div class="line">
        <h2>{{ t("ui.today") }}</h2>
        <PlanButton :disabled="!!busy || offline" @plan="open = true"
          ><HugeiconsIcon
            :icon="PlayIcon"
            :stroke-width="2"
            aria-hidden="true"
            data-icon="inline-start"
          />{{ t("ui.start") }}</PlanButton
        >
      </div>
      <p v-if="!plan" class="muted mt-1 mb-3">{{ t("ui.noPlan") }}</p>
      <p v-else-if="!rows.some((r) => r.entry)" class="muted mt-1 mb-3">
        {{ t("ui.emptyAgenda") }}
      </p>
      <div class="plans">
        <RouterLink
          v-for="{ device, entry } in rows"
          :key="device.id"
          :to="{ name: 'device', params: { id: device.id } }"
          class="device-row"
        >
          <DeviceGlyph :kind="device.kind" />
          <span class="row-text"
            >{{ device.name }}
            <small v-if="entry">{{ planOf(device.kind, entry) }}</small>
            <small v-else>{{ t(plan ? "ui.emptyAgenda" : "ui.noPlan") }}</small>
          </span>
          <HugeiconsIcon :icon="ArrowRight01Icon" :stroke-width="2" aria-hidden="true" />
        </RouterLink>
      </div>
      <RouterLink class="tariff" to="/forecast?metric=prices"
        ><HugeiconsIcon :icon="EnergyIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.price")
        }}
        <b>{{ price(model.current?.price) }}</b
        ><HugeiconsIcon :icon="ArrowRight01Icon" :stroke-width="2" aria-hidden="true"
      /></RouterLink>
    </section>
    <Forecast class="panel" />
    <section v-if="model.totals.cost != null || model.totals.revenue != null" class="panel totals">
      <template v-if="today">
        <h2>{{ t("ui.todayCost") }}</h2>
        <dl class="facts figures">
          <div v-for="(value, key) in today" :key="key">
            <dt>{{ t("ui." + key) }}</dt>
            <dd>{{ money(value) }}</dd>
          </div>
        </dl>
      </template>
      <h2>{{ t("ui.summary") }}</h2>
      <dl class="facts figures">
        <div
          v-for="(value, key) in {
            cost: money(model.totals.cost),
            revenue: money(model.totals.revenue),
            losses: num(model.totals.lossKwh) + ' kWh',
          }"
          :key="key"
        >
          <dt>{{ t("ui." + key) }}</dt>
          <dd>{{ value }}</dd>
        </div>
      </dl>
    </section>
  </div>
  <RunDialog v-model:open="open" />
</template>
<style scoped>
.page-title span {
  display: flex;
  align-items: center;
  gap: 8px;
}
.page-title svg {
  width: 20px;
}
.overview {
  display: grid;
  grid-template-columns: 1.75fr 1fr;
  gap: 20px;
}
.agenda {
  display: flex;
  flex-direction: column;
}
.agenda .device-row {
  flex: 1 0 auto;
  min-height: 77px;
  padding-block: 8px;
  border-bottom: 1px solid var(--outline-variant);
}
.agenda .device-row:last-of-type {
  border: none;
}
.tariff {
  background: var(--surface-container);
  padding: 16px 12px;
  border-radius: 12px;
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 0.875rem;
  margin-top: 20px;
}
.tariff b {
  margin-left: auto;
  text-align: end;
}
.tariff svg {
  flex: none;
  width: 20px;
  height: 20px;
  color: var(--tariff);
}
.tariff svg:last-child {
  color: var(--on-surface-variant);
}
.tariff:hover {
  color: var(--primary);
}
.forecast {
  grid-column: 1/-1;
}
@media (width < 840px) {
  .overview {
    grid-template-columns: 1fr;
    gap: 16px;
  }
  .agenda .device-row {
    min-height: 65px;
  }
}
@media (width < 600px) {
  .page-title {
    align-items: flex-start;
    flex-direction: column;
    gap: 4px;
  }
  .page-title svg {
    display: none;
  }
}
.plans {
  display: flex;
  flex: 1;
  flex-direction: column;
  max-height: 355px;
  overflow: auto;
}
.totals {
  grid-column: 1/-1;
}
dl {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 16px;
  margin-top: 16px;
}
dl + h2 {
  border-top: 1px solid var(--outline-variant);
  padding-top: 20px;
  margin-top: 20px;
}
@media (width < 600px) {
  dl {
    grid-template-columns: 1fr 1fr;
  }
}
@media (width < 600px) {
  .agenda .line {
    flex-wrap: wrap;
  }
  /* On a phone nothing stands beside the list, and the page scrolls already. */
  .plans {
    max-height: none;
  }
}
</style>
