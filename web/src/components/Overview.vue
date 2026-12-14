<script setup lang="ts">
import { modeLabel } from "@/devices/modes";
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ArrowRight01Icon,
  CalendarDaysIcon,
  EnergyIcon,
  CalendarAdd01Icon,
} from "@hugeicons/core-free-icons";
import { Button } from "./ui/button";
import Flow from "./Flow.vue";
import Forecast from "./Forecast.vue";
import DeviceGlyph from "@/devices/DeviceGlyph.vue";
import RunDialog from "@/devices/RunDialog.vue";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import { segments } from "@/domain";
const { t, te } = useI18n();
const { model, now, busy, plan, offline } = useHome();
const { price, money, num, time, date, day, shortDate } = useFormat();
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
    <span
      ><HugeiconsIcon :icon="CalendarDaysIcon" :stroke-width="2" aria-hidden="true" />{{
        date(now)
      }}</span
    >
  </div>
  <div v-for="notice in model.warnings" :key="JSON.stringify(notice)" class="notice warning">
    <strong v-if="te('devices.warning.' + notice.code)">{{
      t("devices.warning." + notice.code)
    }}</strong>
    <span
      ><b v-if="notice.devices.length">{{ notice.devices.join(", ") }} · </b
      >{{ notice.message }}</span
    >
  </div>
  <div class="overview">
    <Flow />
    <section class="panel agenda">
      <div class="line">
        <h2>{{ t("ui.today") }}</h2>
        <Button variant="link" :disabled="!!busy || offline" @click="open = true"
          >{{ t("ui.start")
          }}<HugeiconsIcon
            :icon="CalendarAdd01Icon"
            :stroke-width="2"
            aria-hidden="true"
            data-icon="inline-end"
        /></Button>
      </div>
      <p v-if="!plan">{{ t("ui.noPlan") }}</p>
      <p v-else-if="!rows.some((r) => r.entry)">{{ t("ui.emptyAgenda") }}</p>
      <div class="plans">
        <RouterLink
          v-for="{ device, entry } in rows"
          :key="device.id"
          :to="{ name: 'device', params: { id: device.id } }"
          class="device-row"
        >
          <DeviceGlyph :kind="device.kind" />
          <span
            >{{ device.name || device.id }}
            <small v-if="entry"
              >{{ modeLabel(device.kind, entry.mode, t, te) }} · {{ time(entry.start) }} –
              {{ time(entry.end) }}
              {{ day(entry.start) === day(entry.end) ? "" : shortDate(entry.end) }}</small
            >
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
        <dl>
          <div v-for="(value, key) in today" :key="key">
            <dt>{{ t("ui." + key) }}</dt>
            <dd>{{ money(value) }}</dd>
          </div>
        </dl>
      </template>
      <h2>{{ t("ui.summary") }}</h2>
      <dl>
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
  font-size: 14px;
  color: var(--quiet);
  font-weight: 500;
}
.page-title svg {
  width: 17px;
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
.agenda p {
  color: var(--quiet);
  font-size: 14px;
  margin: 3px 0 11px;
}
.agenda .device-row {
  flex: 1;
  min-height: 77px;
  border-bottom: 1px solid var(--border);
}
.agenda .device-row:last-of-type {
  border: none;
}
.tariff {
  background: var(--muted);
  padding: 15px 13px;
  border-radius: 12px;
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 14px;
  margin-top: 18px;
}
.tariff b {
  margin-left: auto;
  font-size: 14px;
}
.tariff svg {
  width: 16px;
  height: 18px;
  color: var(--tariff);
}
.tariff svg:last-child {
  color: var(--quiet);
}
.tariff:hover {
  color: var(--primary);
}
.forecast {
  grid-column: 1/-1;
}
@media (max-width: 900px) {
  .overview {
    grid-template-columns: 1fr;
    gap: 14px;
  }
  .agenda .device-row {
    min-height: 65px;
  }
}
@media (max-width: 580px) {
  .page-title {
    align-items: flex-start;
    flex-direction: column;
    gap: 3px;
  }
  .page-title span {
    font-size: 12px;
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
.device-row span {
  overflow-wrap: anywhere;
}
.device-row > svg {
  flex: none;
}
.tariff {
  flex-wrap: wrap;
}
.totals {
  grid-column: 1/-1;
}
dl {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 15px;
  margin-top: 16px;
}
dl + h2 {
  border-top: 1px solid var(--border);
  padding-top: 18px;
  margin-top: 18px;
}
dt {
  color: var(--quiet);
  font-size: 13px;
}
dd {
  font-size: 22px;
  font-weight: 650;
  letter-spacing: -0.03em;
}
@media (max-width: 620px) {
  dl {
    grid-template-columns: 1fr 1fr;
  }
  dd {
    font-size: 18px;
  }
}
@media (max-width: 390px) {
  .agenda .line {
    flex-wrap: wrap;
  }
  .tariff {
    font-size: 12px;
    padding: 10px;
  }
  .tariff b {
    font-size: 12px;
  }
}
</style>
