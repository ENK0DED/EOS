<script setup lang="ts">
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { RouterLink, useRoute } from "vue-router";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ArrowRight01Icon,
  PlayIcon,
  SlidersHorizontalIcon,
  Alert02Icon,
} from "@hugeicons/core-free-icons";
import type { Device } from "@/domain";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import AbsencesPanel from "./AbsencesPanel.vue";
import DeviceDetail from "./DeviceDetail.vue";
import DeviceGlyph from "./DeviceGlyph.vue";
import RunDialog from "./RunDialog.vue";
import { kindOrder, segments, thermalZones, type DeviceKind } from "./model";
import { modeLabel, type Warning } from "./modes";

interface Item {
  id: string;
  kind: DeviceKind;
  name: string;
  device: Device | null;
  warnings: Warning[];
}

const { t, te } = useI18n();
const { stamp } = useFormat();
const route = useRoute();
const { config, model, plan, now, loading, expired, busy } = useHome();

const selectedId = computed(() => {
  const id = route.params.id;
  return typeof id === "string" && id.length > 0 ? id : null;
});

const items = computed<Item[]>(() =>
  model.value.devices.map((device) => ({
    id: device.id,
    kind: device.kind,
    name: device.name,
    device,
    warnings: [...device.notices],
  })),
);

const groups = computed(() =>
  kindOrder
    .map((kind) => ({ kind, items: items.value.filter((item) => item.kind === kind) }))
    .filter((group) => group.items.length > 0),
);
const selected = computed(() => items.value.find((item) => item.id === selectedId.value) ?? null);
const zones = computed(() => thermalZones(config.value));
const hasHeat = computed(() => items.value.some((item) => item.kind === "heat"));

function summary(item: Item): string {
  const parts = segments(item.device?.entries ?? []);
  const current = parts.find((part) => part.start <= now.value && now.value < part.end);
  if (!current) return t("devices.notPlanned");
  const next = parts.find((part) => part.start >= current.end && part.mode !== current.mode);
  const label = modeLabel(item.kind, current.mode, t, te);
  return next
    ? `${label} · ${t("devices.nextChange", { mode: modeLabel(item.kind, next.mode, t, te), time: stamp(next.start) })}`
    : label;
}

const runOpen = shallowRef(false);
const runChanged = shallowRef<string[]>([]);
function openRun(ids: string[] = []) {
  runChanged.value = ids;
  runOpen.value = true;
}
</script>
<template>
  <div class="devices" :class="{ chosen: selectedId !== null }">
    <div class="line top">
      <div>
        <h1 class="page-title">{{ t("devices.title") }}</h1>
        <p class="intro">{{ t("devices.intro") }}</p>
      </div>
      <Button
        v-if="items.length"
        size="lg"
        class="plan"
        :disabled="busy !== null"
        @click="openRun()"
      >
        <HugeiconsIcon
          :icon="PlayIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-start"
        />{{ t("devices.run.open") }}
      </Button>
    </div>

    <p v-if="loading && !config" class="panel state" role="status">{{ t("devices.loading") }}</p>
    <section v-else-if="items.length === 0" class="panel state">
      <h2>{{ t("devices.none") }}</h2>
      <p>{{ t("devices.noneHint") }}</p>
      <RouterLink class="edit" :to="{ name: 'settings', params: { section: 'devices' } }">
        <HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
          t("devices.openSettings")
        }}
      </RouterLink>
    </section>
    <template v-else>
      <p v-if="!plan" class="notice" role="status">{{ t("devices.noPlan") }}</p>
      <p v-else-if="expired" class="notice" role="status">{{ t("devices.expired") }}</p>
      <div class="equipment">
        <nav class="list" :aria-label="t('devices.title')">
          <section
            v-for="group in groups"
            :key="group.kind"
            :aria-labelledby="`group-${group.kind}`"
          >
            <h2 :id="`group-${group.kind}`">{{ t(`devices.group.${group.kind}`) }}</h2>
            <RouterLink
              v-for="item in group.items"
              :key="item.id"
              :to="{ name: 'device', params: { id: item.id } }"
              class="device-row"
              :aria-current="item.id === selectedId ? 'page' : undefined"
            >
              <DeviceGlyph :kind="item.kind" />
              <span class="row-text">
                {{ item.name }}
                <small>{{ summary(item) }}</small>
              </span>
              <Badge v-if="item.warnings.length" variant="outline" class="warn">
                <HugeiconsIcon :icon="Alert02Icon" :stroke-width="2" aria-hidden="true" /><span
                  class="sr-only"
                  >{{ t("devices.warningCount", { count: item.warnings.length }) }}</span
                >{{ item.warnings.length }}
              </Badge>
              <HugeiconsIcon :icon="ArrowRight01Icon" :stroke-width="2" aria-hidden="true" />
            </RouterLink>
          </section>
        </nav>
        <div class="main">
          <DeviceDetail
            v-if="selected"
            :id="selected.id"
            :key="selected.id"
            :kind="selected.kind"
            :name="selected.name"
            :device="selected.device"
            :warnings="selected.warnings"
            @plan="openRun"
          />
          <section v-else-if="selectedId" class="panel state" role="status">
            <p>{{ t("devices.notFound", { id: selectedId }) }}</p>
            <RouterLink class="edit" :to="{ name: 'devices' }">{{ t("devices.back") }}</RouterLink>
          </section>
          <AbsencesPanel v-else-if="hasHeat && zones.length" :zones="zones" class="aside" />
          <p v-else class="panel pick">{{ t("devices.pick") }}</p>
        </div>
      </div>
    </template>
    <RunDialog v-model:open="runOpen" :changed="runChanged" />
  </div>
</template>
<style scoped>
.top {
  align-items: flex-start;
  flex-wrap: wrap;
}
.page-title {
  margin-bottom: 4px;
}
.intro {
  color: var(--quiet);
  font-size: 14px;
  margin: 0 0 20px;
}
.plan {
  border-radius: 24px;
  padding: 0 20px;
  height: 42px;
}
.state {
  display: grid;
  gap: 8px;
  justify-items: start;
}
.state p {
  margin: 0;
  color: var(--quiet);
  font-size: 14px;
}
.notice {
  margin: 0 0 14px;
  padding: 12px 16px;
  border-radius: 14px;
  background: var(--muted);
  font-size: 14px;
}
.equipment {
  display: grid;
  grid-template-columns: minmax(270px, 0.87fr) 1.3fr;
  gap: 32px;
  align-items: start;
}
.list section + section {
  margin-top: 18px;
}
.list h2 {
  font-size: 13px;
  font-weight: 650;
  letter-spacing: 0;
  color: var(--quiet);
  text-transform: uppercase;
  margin: 0 0 4px 14px;
}
.device-row {
  padding: 14px;
  border-radius: 16px;
  margin-bottom: 4px;
  color: inherit;
  text-decoration: none;
}
.device-row[aria-current="page"] {
  background: var(--card);
  box-shadow: 0 3px 12px #16372b09;
}
.row-text {
  min-width: 0;
  overflow-wrap: anywhere;
}
.warn {
  gap: 3px;
  color: var(--foreground);
  border-color: color-mix(in srgb, var(--sun) 60%, var(--border));
}
.warn svg {
  width: 13px;
  color: var(--sun);
}
.main {
  min-width: 0;
}
.pick {
  margin: 0;
  color: var(--quiet);
  font-size: 14px;
}
.edit {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  color: var(--primary);
}
.edit svg {
  width: 16px;
}
@media (max-width: 790px) {
  .equipment {
    grid-template-columns: 1fr;
    gap: 6px;
  }
  .chosen .list,
  .chosen .top,
  .chosen .notice {
    display: none;
  }
  .device-row {
    padding: 10px;
    margin-bottom: 0;
  }
  .main:empty,
  .pick {
    display: none;
  }
}
@media (max-width: 380px) {
  .plan {
    width: 100%;
  }
}
</style>
