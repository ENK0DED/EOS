<script setup lang="ts">
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { RouterLink, useRoute } from "vue-router";
import { useMediaQuery } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ArrowRight01Icon,
  PlayIcon,
  SlidersHorizontalIcon,
  Alert02Icon,
} from "@hugeicons/core-free-icons";
import type { Device } from "@/domain";
import type { Notice } from "@/domain/types";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Badge } from "@/components/ui/badge";
import { Message } from "@/components/ui/message";
import AbsencesPanel from "./AbsencesPanel.vue";
import DeviceDetail from "./DeviceDetail.vue";
import DeviceGlyph from "./DeviceGlyph.vue";
import PlanButton from "./PlanButton.vue";
import RunDialog from "./RunDialog.vue";
import { kindOrder, segments, thermalZones, type DeviceKind } from "./model";
import { modeLabel } from "./modes";

interface Item {
  id: string;
  kind: DeviceKind;
  name: string;
  device: Device | null;
  warnings: Notice[];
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
/** Beside the list there is room for a device, so the first one is open until another is chosen. */
const wide = useMediaQuery("(width >= 840px)");
/** A narrower window does not close it again, since a form in it can have entries. */
const beside = shallowRef(wide.value);
watch([wide, selectedId], ([now, id], [, before]) => {
  beside.value = now || (id === before && beside.value);
});
/** It stays open when a refresh brings the devices in another order. */
const opened = shallowRef<string>();
watch(
  items,
  (list) => {
    if (!list.some((item) => item.id === opened.value))
      opened.value = groups.value[0]?.items[0]?.id;
  },
  { immediate: true },
);
const selected = computed(() => {
  const id = selectedId.value ?? (beside.value ? opened.value : null);
  return items.value.find((item) => item.id === id) ?? null;
});
const zones = computed(() => thermalZones(config.value));
const hasHeat = computed(() => items.value.some((item) => item.kind === "heat"));

function summary(item: Item): string {
  const parts = segments(item.device?.entries ?? []);
  const current = parts.find((part) => part.start <= now.value && now.value < part.end);
  if (!current) return t("devices.notPlanned");
  const next = parts.find((part) => part.start >= current.end && part.mode !== current.mode);
  const label = t("devices.currentMode", { mode: modeLabel(item.kind, current.mode, t, te) });
  return next
    ? `${label}\n${t("devices.nextChange", { mode: modeLabel(item.kind, next.mode, t, te), time: stamp(next.start) })}`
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
        <p class="muted">{{ t("devices.intro") }}</p>
      </div>
      <PlanButton
        v-if="items.length"
        variant="secondary"
        :disabled="busy !== null"
        @plan="openRun()"
      >
        <HugeiconsIcon
          :icon="PlayIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-start"
        />{{ t("devices.run.open") }}
      </PlanButton>
    </div>

    <div v-if="loading && !config" role="status">
      <span class="sr-only">{{ t("devices.loading") }}</span>
      <div class="page-skeleton" aria-hidden="true"><i /><i /></div>
    </div>
    <section v-else-if="items.length === 0" class="panel state">
      <h2>{{ t("devices.none") }}</h2>
      <p class="muted">{{ t("devices.noneHint") }}</p>
      <RouterLink class="edit" :to="{ name: 'settings', params: { section: 'devices' } }">
        <HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
          t("devices.openSettings")
        }}
      </RouterLink>
    </section>
    <template v-else>
      <Message v-if="!plan" role="status" page>{{ t("devices.noPlan") }}</Message>
      <Message v-else-if="expired" role="status" tone="warning" page>{{
        t("devices.expired")
      }}</Message>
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
              :aria-current="item.id === selected?.id ? 'page' : undefined"
            >
              <DeviceGlyph :kind="item.kind" />
              <span class="row-text">
                {{ item.name }}
                <small class="whitespace-pre-line">{{ summary(item) }}</small>
              </span>
              <Badge v-if="item.warnings.length" variant="warning">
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
            :shares-absences="selectedId === null"
            @plan="openRun"
          />
          <section v-else-if="selectedId" class="panel state" role="status">
            <p class="muted">{{ t("devices.notFound", { id: selectedId }) }}</p>
            <RouterLink class="edit" :to="{ name: 'devices' }">{{ t("devices.back") }}</RouterLink>
          </section>
          <AbsencesPanel v-if="selectedId === null && hasHeat && zones.length" :zones="zones" />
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
  margin-bottom: 24px;
}
.page-title {
  margin-bottom: 4px;
}
.state {
  display: grid;
  gap: 8px;
  justify-items: start;
}
.equipment {
  display: grid;
  grid-template-columns: minmax(270px, 0.87fr) minmax(0, 1.3fr);
  gap: 24px;
  align-items: start;
}
.list section + section {
  margin-top: 20px;
}
.list h2 {
  font-size: 0.875rem;
  font-weight: 600;
  color: var(--on-surface-variant);
  margin: 0 0 4px 14px;
}
.device-row {
  padding: 14px;
  border: 1px solid transparent;
  border-radius: 12px;
  margin-bottom: 4px;
  color: inherit;
  text-decoration: none;
}
.device-row:hover {
  background: color-mix(in oklab, var(--primary) 6%, transparent);
}
.device-row:active {
  background: color-mix(in oklab, var(--primary) 12%, transparent);
}
.device-row[aria-current="page"] {
  background: var(--surface);
  border-color: var(--outline-variant);
}
.main {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 20px;
  min-width: 0;
}
.edit {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 0.875rem;
  font-weight: 600;
  color: var(--primary);
}
.edit svg {
  width: 16px;
}
@media (width < 840px) {
  .equipment {
    grid-template-columns: 1fr;
    gap: 6px;
  }
  .chosen .list,
  .chosen .top,
  .chosen .message {
    display: none;
  }
  .device-row {
    padding: 10px;
    margin-bottom: 0;
  }
  .main:empty {
    display: none;
  }
}
</style>
