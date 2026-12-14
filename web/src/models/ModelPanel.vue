<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ChartLineIcon,
  RefreshCwIcon,
  RotateLeft01Icon,
  Settings01Icon,
  SolarPanel01Icon,
  ThermometerIcon,
  UserGroupIcon,
} from "@hugeicons/core-free-icons";
import type { Model, ModelAction } from "@/api";
import { useFormat } from "@/format";
import { diagnosticLabel, modelLabel, modelUnit } from "./messages";
import PvAccuracy from "./PvAccuracy.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";

const props = defineProps<{
  model: Model;
  disabled: boolean;
  pending?: ModelAction;
  completed?: ModelAction;
}>();
defineEmits<{ confirm: [action: ModelAction] }>();
const { t, locale } = useI18n();
const { fullStamp } = useFormat();
const name = computed(() => t("models.name." + props.model.id));
const details = {
  "adaptive-pv": { icon: SolarPanel01Icon, section: "solar" },
  "residual-load": { icon: ChartLineIcon, section: "prices" },
  presence: { icon: UserGroupIcon, section: "advanced?part=presence" },
  thermal: { icon: ThermometerIcon, section: "heating" },
};
const detail = computed(() => details[props.model.id]);
const gaps = computed(() => {
  const { id, diagnostics } = props.model;
  return id === "presence" && diagnostics
    ? Object.entries(diagnostics).filter(([, areas]) => areas.length > 0)
    : [];
});
const settingsLabel = computed(() =>
  t("models.settings", {
    section: t(
      props.model.id === "presence"
        ? "settings.part.presence"
        : "settings.section." + detail.value.section,
    ),
  }),
);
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
  <section class="panel" :aria-labelledby="'model-' + model.id">
    <header class="line">
      <div class="identity">
        <span class="device-icon" :class="model.id">
          <HugeiconsIcon :icon="detail.icon" :stroke-width="2" aria-hidden="true" />
        </span>
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
          <h2 :id="'model-' + model.id">{{ name }}</h2>
          <Badge variant="secondary" :class="model.state">{{
            t("models.state." + model.state)
          }}</Badge>
        </div>
      </div>
      <Button
        as-child
        :variant="model.state === 'disabled' ? 'outline' : 'ghost'"
        :size="model.state === 'disabled' ? 'lg' : 'icon-lg'"
      >
        <RouterLink
          :to="'/settings/' + detail.section"
          :aria-label="settingsLabel"
          :title="settingsLabel"
        >
          <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
          <span v-if="model.state === 'disabled'" class="hidden sm:inline">{{
            t("ui.settings")
          }}</span>
        </RouterLink>
      </Button>
      <div v-if="model.actions.length" class="actions">
        <Dialog v-for="action in model.actions" :key="action">
          <DialogTrigger as-child>
            <Button variant="outline" size="lg" :disabled="disabled">
              <HugeiconsIcon
                :icon="action === 'reset' ? RotateLeft01Icon : RefreshCwIcon"
                :stroke-width="2"
                aria-hidden="true"
              />
              {{ t("models." + action + ".label") }}
            </Button>
          </DialogTrigger>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{{ t("models." + action + ".title", { name }) }}</DialogTitle>
              <DialogDescription>{{
                t(
                  action === "reset" && model.id === "residual-load"
                    ? "models.reset.month"
                    : "models." + action + ".hint",
                )
              }}</DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <DialogClose as-child
                ><Button variant="outline">{{ t("ui.cancel") }}</Button></DialogClose
              >
              <DialogClose as-child>
                <Button
                  :disabled="disabled"
                  :variant="action === 'reset' ? 'destructive' : 'default'"
                  @click="$emit('confirm', action)"
                >
                  {{ t("models." + action + ".label") }}
                </Button>
              </DialogClose>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </div>
    </header>
    <p v-if="pending || completed" role="status" class="status">
      {{
        pending
          ? t("models." + pending + ".pending")
          : completed === "retrain" && model.state === "training"
            ? t("models.retrain.started")
            : t("models." + completed + ".done")
      }}
    </p>
    <p v-if="model.reason" lang="en" :class="{ error: model.state === 'error' }">
      {{ model.reason }}
    </p>
    <ul v-if="gaps.length" class="fallback">
      <li v-for="[key, areas] in gaps" :key="key">
        <strong>{{ t("models.gaps." + key) }}</strong> {{ areas.join(", ") }}
      </li>
    </ul>
    <p v-if="model.fallback" class="fallback">
      <strong>{{ t("models.fallback") }}</strong> {{ label(model.fallback) }}
    </p>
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
        <dl v-if="model.coverage.length">
          <div v-for="item in model.coverage" :key="item.code" class="line">
            <dt>{{ diagnosticLabel(item, locale) }}</dt>
            <dd>{{ amount(item.value, item.unit) }}</dd>
          </div>
        </dl>
        <span v-else class="muted">{{ t("ui.unavailable") }}</span>
        <p v-if="hasAllocation" class="mt-1 text-[13px] text-muted-foreground">
          {{ t("models.pv.allocation") }}
        </p>
      </div>
      <table v-if="model.metrics.length" :aria-label="accuracy">
        <caption v-if="hasMae">
          {{ t("models.mae") }}
          <template v-if="model.id === 'adaptive-pv'">{{ t("models.pvBaseline") }}</template>
        </caption>
        <thead>
          <tr>
            <th scope="col">{{ accuracy }}</th>
            <th scope="col">{{ t("models.model") }}</th>
            <th scope="col">{{ t("models.baseline") }}</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="metric in model.metrics"
            :key="[metric.code, metric.scope, metric.horizon_minutes].join(':')"
          >
            <th scope="row">{{ diagnosticLabel(metric, locale) }}</th>
            <td>{{ amount(metric.value, metric.unit) }}</td>
            <td :class="{ muted: metric.baseline === null }">
              {{
                metric.baseline === null
                  ? t("ui.unavailable")
                  : amount(metric.baseline, metric.unit)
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
  </section>
</template>

<style scoped>
.panel {
  display: grid;
  gap: 12px;
  font-size: 14px;
  overflow-wrap: anywhere;
}
.identity,
.actions {
  display: flex;
  align-items: center;
  gap: 12px;
}
.identity {
  flex: 1;
}
.actions {
  flex-wrap: wrap;
  gap: 8px;
}
.adaptive-pv {
  --icon: var(--good);
}
.residual-load {
  --icon: var(--tariff);
}
.thermal {
  --icon: var(--danger);
}
.ready,
.status {
  color: var(--good);
}
.ready {
  background: color-mix(in srgb, var(--good) 10%, var(--card));
}
.error {
  color: var(--danger);
}
.learning,
.training {
  color: var(--primary);
}
.fallback {
  border-inline-start: 3px solid var(--sun);
  padding-inline-start: 10px;
}
.fallback strong {
  margin-inline-end: 8px;
}
.details {
  display: grid;
  grid-template-columns: 1fr 1fr 1.45fr;
  gap: 32px;
  border-top: 1px solid var(--border);
  padding-top: 14px;
  margin-top: 4px;
  align-items: start;
}
h3,
thead th {
  color: var(--quiet);
  font-size: 13px;
  font-weight: 550;
  padding-bottom: 5px;
}
time,
dd,
td {
  font-weight: 600;
}
dt,
tbody th {
  font-weight: 400;
}
progress {
  display: block;
  width: 100%;
  height: 7px;
  margin-top: 5px;
  appearance: none;
  border: none;
  border-radius: 4px;
  overflow: hidden;
  background: var(--muted);
}
progress::-webkit-progress-bar {
  background: var(--muted);
}
progress::-webkit-progress-value {
  background: var(--primary);
}
progress::-moz-progress-bar {
  background: var(--primary);
}
table {
  width: 100%;
}
caption {
  caption-side: bottom;
  margin-top: 6px;
  font-size: 13px;
  text-align: left;
  color: var(--quiet);
}
th {
  text-align: left;
}
td,
dd,
thead th:not(:first-child) {
  text-align: right;
}
td,
thead th:not(:first-child) {
  padding-inline-start: 10px;
}
tbody th,
td,
dl > div {
  padding-block: 2px;
}
.archive dd {
  overflow-wrap: normal;
}
@media (min-width: 881px) {
  .details.archive {
    grid-template-columns: 0.8fr 1.4fr 1.3fr;
  }
}
@media (max-width: 880px) {
  header {
    flex-wrap: wrap;
  }
  .actions {
    flex-basis: 100%;
  }
  .details {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 16px;
  }
  .details > :last-child {
    grid-column: 1/-1;
  }
}
@media (max-width: 570px) {
  .details {
    grid-template-columns: minmax(0, 1fr);
  }
  .actions button {
    flex: 1;
  }
  table {
    table-layout: fixed;
  }
  thead th:first-child {
    width: 40%;
  }
}
@media (max-width: 350px) {
  .actions svg {
    display: none;
  }
  td,
  thead th:not(:first-child) {
    padding-inline-start: 4px;
  }
}
</style>
