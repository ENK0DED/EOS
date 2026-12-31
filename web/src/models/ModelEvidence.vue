<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";

import type { Model } from "@/api";
import { useAreaNames } from "@/devices/rooms";
import { useFormat } from "@/format";
import { Message } from "@/components/ui/message";
import { diagnosticLabel, modelLabel, modelUnit } from "./messages";
import PvAccuracy from "./PvAccuracy.vue";

const props = defineProps<{ model: Model }>();
const { t, locale } = useI18n();
const { fullStamp } = useFormat();
const areaName = useAreaNames();
const gaps = computed(() => {
  const { id, diagnostics } = props.model;
  return id === "presence" && diagnostics
    ? Object.entries(diagnostics).filter(([, areas]) => areas.length > 0)
    : [];
});

const history = computed(() =>
  props.model.id === "adaptive-pv" ? props.model.accuracy_history : undefined,
);
const accuracy = computed(() => t(history.value ? "models.pv.recent" : "models.accuracy"));
const hasAllocation = computed(() =>
  props.model.coverage.some((item) => item.code === "archive_allocation"),
);
const hasEvidence = computed(
  () =>
    props.model.last_trained_at ||
    props.model.progress ||
    props.model.coverage.length ||
    props.model.metrics.length ||
    history.value?.length,
);
const hasMae = computed(() =>
  props.model.metrics.some((metric) => ["plant_mae", "residual_load_mae"].includes(metric.code)),
);
const label = (text: string) => modelLabel(text, locale.value);
const numbers = computed(
  () => new Intl.NumberFormat(locale.value, { maximumSignificantDigits: 6 }),
);
const progressLabel = computed(() =>
  t(props.model.id === "residual-load" ? "models.savedFits" : "models.progress"),
);
function amount(value: number, unit: string) {
  const formatted = Number.isInteger(value)
    ? value.toLocaleString(locale.value)
    : numbers.value.format(value);
  return [formatted, modelUnit(unit, value, locale.value)].filter(Boolean).join(" ");
}
const progress = computed(() => {
  const p = props.model.progress;
  return p && p.total > 0
    ? t("models.count", {
        completed: numbers.value.format(p.completed),
        total: numbers.value.format(p.total),
        unit: modelUnit(p.unit, p.total, locale.value, true),
      })
    : null;
});
</script>
<template>
  <Message v-if="gaps.length" tone="warning"
    ><ul>
      <li v-for="[key, areas] in gaps" :key="key">
        <strong class="me-2">{{ t("models.gaps." + key) }}</strong>
        {{ areas.map(areaName).join(", ") }}
      </li>
    </ul></Message
  >
  <Message v-if="model.fallback">
    <strong class="me-2">{{ t("models.fallback") }}</strong> {{ label(model.fallback) }}
  </Message>
  <p v-if="!hasEvidence" class="muted">{{ t("models.noEvidence") }}</p>
  <div v-else class="details" :class="{ archive: hasAllocation }">
    <div>
      <h3>{{ t("models.trained") }}</h3>
      <time v-if="model.last_trained_at" :datetime="model.last_trained_at">
        {{ fullStamp(Date.parse(model.last_trained_at)) }}
      </time>
      <span v-else class="muted">{{ t("ui.unavailable") }}</span>
      <template v-if="progress && model.progress">
        <div class="line flex-wrap mt-3">
          <span class="muted">{{ progressLabel }}</span>
          <span>{{ progress }}</span>
        </div>
        <progress
          :max="model.progress.total"
          :value="model.progress.completed"
          :aria-label="progressLabel"
          :aria-valuetext="progress"
        />
      </template>
    </div>
    <div>
      <h3>{{ t("models.history") }}</h3>
      <dl v-if="model.coverage.length" class="facts rows">
        <div v-for="item in model.coverage" :key="item.code">
          <dt>{{ diagnosticLabel(item, locale) }}</dt>
          <dd>{{ amount(item.value, item.unit) }}</dd>
        </div>
      </dl>
      <span v-else class="muted">{{ t("ui.unavailable") }}</span>
      <p v-if="hasAllocation" class="hint mt-1">
        {{ t("models.pv.allocation") }}
      </p>
    </div>
    <table v-if="model.metrics.length" class="data-table" :aria-label="accuracy">
      <caption v-if="hasMae">
        {{ t("models.mae") }}
        <template v-if="model.id === 'adaptive-pv'">{{ t("models.pvBaseline") }}</template>
      </caption>
      <thead>
        <tr>
          <th scope="col">{{ accuracy }}</th>
          <th scope="col" class="num">{{ t("models.model") }}</th>
          <th scope="col" class="num">{{ t("models.baseline") }}</th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="metric in model.metrics"
          :key="[metric.code, metric.scope, metric.horizon_minutes].join(':')"
        >
          <th scope="row">{{ diagnosticLabel(metric, locale) }}</th>
          <td class="num">{{ amount(metric.value, metric.unit) }}</td>
          <td class="num" :class="{ 'text-on-surface-variant': metric.baseline === null }">
            {{
              metric.baseline === null ? t("ui.unavailable") : amount(metric.baseline, metric.unit)
            }}
          </td>
        </tr>
      </tbody>
    </table>
    <div v-else>
      <h3>{{ accuracy }}</h3>
      <span class="muted">{{ t("ui.unavailable") }}</span>
    </div>
  </div>
  <PvAccuracy v-if="history?.length" :history="history" />
</template>
<style scoped>
.details {
  display: grid;
  grid-template-columns: 1fr 1fr 1.45fr;
  gap: 32px;
  border-top: 1px solid var(--outline-variant);
  padding-top: 14px;
  margin-top: 4px;
  align-items: start;
}
h3 {
  color: var(--on-surface-variant);
  font-size: 0.875rem;
  font-weight: 600;
  padding-block: 8px;
}
time {
  font-weight: 600;
}
progress {
  display: block;
  width: 100%;
  height: 7px;
  margin-top: 4px;
  appearance: none;
  border: none;
  border-radius: 6px;
  overflow: hidden;
  /* A dot marks the end, as the track itself is pale. */
  background:
    radial-gradient(circle at calc(100% - 3.5px) 50%, var(--primary) 2px, transparent 2.5px),
    color-mix(in oklab, var(--primary) 20%, var(--surface));
}
progress::-webkit-progress-bar {
  background: none;
}
progress::-webkit-progress-value {
  border-radius: 6px;
  background: var(--primary);
  box-shadow: 4px 0 var(--surface);
}
progress::-moz-progress-bar {
  background: var(--primary);
}
.details dd {
  overflow-wrap: normal;
}
@media (width >= 840px) {
  .details.archive {
    grid-template-columns: 0.8fr 1.4fr 1.3fr;
  }
}
@media (width < 840px) {
  .details {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 16px;
  }
  .details > :last-child {
    grid-column: 1/-1;
  }
}
.details .num {
  white-space: nowrap;
}
@media (width < 600px) {
  .details {
    grid-template-columns: minmax(0, 1fr);
  }
  .details .data-table :is(th, td, caption) {
    padding-inline: 4px;
  }
  /* With large text the unit goes below its number. */
  .details .num {
    white-space: normal;
    overflow-wrap: normal;
  }
}
</style>
