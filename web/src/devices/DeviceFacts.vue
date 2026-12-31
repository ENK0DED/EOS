<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { useRoomNames } from "./rooms";
import { HugeiconsIcon } from "@hugeicons/vue";
import { RouterLink } from "vue-router";
import { SlidersHorizontalIcon } from "@hugeicons/core-free-icons";

import {
  deviceFacts,
  configPath,
  deviceKey,
  type DeviceKind,
  type Fact,
  type WindowGroup,
  type WindowInfo,
} from "./model";
const props = defineProps<{ id: string; kind: DeviceKind }>();
const { t, te, locale } = useI18n();
const { num, money, stamp } = useFormat();
const { config, model } = useHome();
const roomOf = useRoomNames();
const deviceOf = (id: string) => model.value.devices.find((item) => item.id === id)?.name ?? id;
const facts = computed(() => deviceFacts(config.value, props.kind, props.id));
const settingsSection = computed(() => (props.kind === "heat" ? "heating" : "devices"));

function weekdayName(day: number | string): string {
  if (typeof day === "string") return day;
  // 2024-01-01 was a Monday; EOS counts 0 as Monday.
  return new Intl.DateTimeFormat(locale.value, { weekday: "long", timeZone: "UTC" }).format(
    Date.UTC(2024, 0, 1 + day),
  );
}

function windowLine(window: WindowInfo): string {
  const when: string[] = [];
  if (window.weekday !== null) when.push(weekdayName(window.weekday));
  if (window.date !== null) {
    const ms = Date.parse(`${window.date}T00:00:00Z`);
    const date = Number.isFinite(ms)
      ? new Intl.DateTimeFormat(locale.value, { dateStyle: "medium", timeZone: "UTC" }).format(ms)
      : window.date;
    when.push(t("devices.window.on", { date }));
  }
  if (window.month !== null && window.month >= 1 && window.month <= 12) {
    const month = new Intl.DateTimeFormat(locale.value, { month: "long", timeZone: "UTC" }).format(
      Date.UTC(2024, window.month - 1, 1),
    );
    when.push(t("devices.window.inMonth", { month }));
  }
  const times = { start: window.start, end: window.end, days: window.days };
  const range =
    window.end === null
      ? t("devices.window.from", times)
      : window.days === 0
        ? t("devices.window.range", times)
        : window.days === 1
          ? t("devices.window.nextDay", times)
          : t("devices.window.laterDay", times);
  return [...when, range].join(", ");
}

function windowLines(groups: readonly WindowGroup[]): string[] {
  return groups.map((group) => {
    const windows = group.windows.map(windowLine).join("; ");
    return group.cycle === null
      ? windows
      : t("devices.window.cycle", { n: group.cycle + 1, windows });
  });
}

function factValue(fact: Fact): string {
  const value = fact.value;
  if (value === null) return "–";
  if (fact.unit === "windows") return windowLines(value as readonly WindowGroup[]).join("\n");
  if (fact.key === "zones" && Array.isArray(value)) return value.map(roomOf).join(", ");
  if (fact.key === "battery" && typeof value === "string") return deviceOf(value);
  if (Array.isArray(value)) return value.join(", ");
  if (typeof value === "string") {
    if (fact.unit === "datetime") {
      const ms = Date.parse(value);
      return Number.isFinite(ms) ? stamp(ms) : value;
    }
    return te(`devices.value.${value}`) ? t(`devices.value.${value}`) : value;
  }
  const amount = value as number;
  switch (fact.unit) {
    case "wh":
      return `${num(amount / 1000, amount % 1000 === 0 ? 0 : 1)} kWh`;
    case "w":
      return amount >= 1000 ? `${num(amount / 1000, 1)} kW` : `${num(amount, 0)} W`;
    case "percent":
      return `${num(amount, 0)} %`;
    case "h":
      return t("devices.value.hours", { value: num(amount, Number.isInteger(amount) ? 0 : 1) });
    case "money_kwh":
      return `${money(amount, 3)}/kWh`;
    default:
      return num(amount, 0);
  }
}

function settingsLink(path: string) {
  return { name: "settings", params: { section: settingsSection.value }, query: { path } };
}
</script>
<template>
  <section class="panel" aria-labelledby="facts-title">
    <div class="line flex-wrap">
      <h2 id="facts-title">{{ t("devices.settings.title") }}</h2>
      <RouterLink class="edit" :to="settingsLink(configPath(kind, deviceKey(config, kind, id)))">
        <HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
          t("devices.settings.edit")
        }}
      </RouterLink>
    </div>
    <p class="muted mt-1 mb-4">{{ t("devices.settings.hint") }}</p>
    <p v-if="facts.length === 0" class="muted">{{ t("devices.settings.none") }}</p>
    <dl class="facts rows columns">
      <div v-for="fact in facts" :key="fact.key">
        <dt>{{ t(`devices.fact.${fact.key}`) }}</dt>
        <dd>
          {{ factValue(fact) }}
          <RouterLink
            :to="settingsLink(fact.path)"
            :aria-label="t('devices.settings.editField', { field: t(`devices.fact.${fact.key}`) })"
            class="field-link"
            ><HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true"
          /></RouterLink>
        </dd>
      </div>
      <div>
        <dt>{{ t("settings.page.technicalName") }}</dt>
        <dd class="font-mono">{{ id }}</dd>
      </div>
    </dl>
  </section>
</template>
<style scoped>
.field-link {
  padding: 6px;
  margin: -6px -6px -6px 0;
  vertical-align: -2px;
  color: var(--on-surface-variant);
}
.field-link:hover {
  color: var(--primary);
}
.columns {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 220px), 1fr));
  gap: 0 24px;
}
.columns dd {
  white-space: pre-line;
}
</style>
