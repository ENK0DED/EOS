<script setup lang="ts">
/** A table of points, for example from a data sheet, with a chart of it. */
import { computed, defineAsyncComponent, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon, ArrowDown01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
import IconButton from "@/components/IconButton.vue";
import { Button } from "@/components/ui/button";
import { useCatalog } from "../catalog";
import { useSetting } from "../context";
import { rowsOf } from "../rows";
import type { Path } from "../schema";
import { toShown } from "../units";
import AmountInput from "./AmountInput.vue";
import LineChart from "./LineChart.vue";
import {
  cell,
  columnsOf,
  linesOf,
  newPoint,
  pointProblem,
  sorted,
  withCell,
  type Point,
} from "./points";
import { columnReference, useWords } from "./words";

const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { amount, unitAt } = useWords();
const { node, value, base, error, disabled, set } = useSetting(() => props.path);
const pointsIn = (stored: unknown) => (Array.isArray(stored) ? (stored as readonly Point[]) : []);
const points = computed(() => pointsIn(value.value));
const at = (index: number): Path => [...props.path, String(index)];
/** The unit of a column comes from the stored table, so that it stays while somebody types. */
const columns = computed(() =>
  columnsOf(node.value).map((key) => ({
    key,
    label: labelOf([...at(0), key]),
    unit: unitAt([...at(0), key], columnReference(pointsIn(base.value), key)),
  })),
);
const keys = computed(() => columns.value.map(({ key }) => key));
/** The texts of a point, which only some tables have. */
const others = (index: number) =>
  rowsOf(
    at(index),
    (path) => path.length === props.path.length + 2 && keys.value.includes(path.at(-1)!),
  );
const hasOthers = computed(
  () => !node.value.items?.tuple && points.value.length > 0 && others(0).length > 0,
);
const open = shallowRef<number | null>(null);
const problem = computed(() => pointProblem(props.path, points.value, keys.value));

let edited = false;
const change = (index: number, key: string, next: number | null) => {
  edited = true;
  set(points.value.map((point, row) => (row === index ? withCell(point, key, next) : point)));
};
/** Bring the lines in order once somebody is done with them, not under their hands. */
function settle(event: FocusEvent) {
  const table = event.currentTarget as HTMLElement;
  if (!edited || table.contains(event.relatedTarget as Node | null)) return;
  edited = false;
  const next = sorted(points.value, keys.value);
  if (next !== points.value) set(next);
}
const add = () =>
  set([...points.value, newPoint(node.value, points.value, t("settings.control.points.source"))]);
function remove(index: number) {
  open.value = null;
  const next = points.value.filter((_, row) => row !== index);
  set(next.length === 0 && node.value.nullable ? null : next);
}

const chart = computed(() => {
  const [x, second, third] = columns.value;
  const y = third ?? second;
  if (!x || !y) return null;
  const lines = linesOf(points.value, keys.value);
  const all = lines.flatMap(({ points: list }) => list);
  if (new Set(all.map((point) => point.x)).size < 2) return null;
  const xs = all.map((point) => point.x);
  const ys = all.map((point) => point.y);
  const [left, right] = [Math.min(...xs), Math.max(...xs)];
  const [lowest, highest] = [Math.min(...ys), Math.max(...ys)];
  // Heights start at zero, except shares close together, whose difference would vanish.
  const bottom = lowest > highest * 0.7 ? lowest - (highest - lowest || highest * 0.1) : 0;
  return {
    label: t("settings.control.points.chart", { x: x.label, y: y.label }),
    lines: lines.map(({ group, points: list }) => ({
      name: third && group !== null ? `${second!.label} ${amount(group, second!.unit)}` : undefined,
      points: list,
    })),
    ticks: [left, right].map((value) => ({ x: value, label: amount(value, x.unit) })),
    low: amount(bottom, y.unit),
    high: amount(highest, y.unit),
    range: [bottom, highest] as const,
  };
});
const shownUnit = (index: number) => columns.value[index]!.unit;
const caption = (index: number, column: { label: string }) =>
  `${column.label}, ${t("settings.control.points.line", { n: index + 1 })}`;
const empty = (point: Point, key: string, index: number) => {
  const stored = cell(point, key);
  return typeof stored !== "number" || Number.isNaN(toShown(stored, shownUnit(index)));
};
</script>
<template>
  <LineChart v-if="chart" v-bind="chart" />
  <p v-if="points.length === 0" class="muted">{{ t("settings.control.points.none") }}</p>
  <ul v-else class="points" @focusout="settle">
    <li
      v-for="(point, index) in points"
      :key="index"
      class="point"
      :class="{ pairs: columns.length > 3 }"
    >
      <div class="cells" :data-columns="columns.length" :style="{ '--columns': columns.length }">
        <div v-for="(column, place) in columns" :key="column.key" class="cell">
          <span class="name" :class="{ later: index > 0 }" aria-hidden="true">{{
            column.unit.unit ? `${column.label} (${column.unit.unit})` : column.label
          }}</span>
          <AmountInput
            :value="cell(point, column.key)"
            :unit="column.unit"
            short
            :label="caption(index, column)"
            :invalid="empty(point, column.key, place)"
            :disabled="disabled"
            @change="(next) => change(index, column.key, next)"
          />
        </div>
      </div>
      <div class="actions">
        <IconButton
          v-if="hasOthers"
          variant="ghost"
          size="icon"
          :aria-expanded="open === index"
          :label="t('settings.control.points.details', { n: index + 1 })"
          @click="open = open === index ? null : index"
          ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
        <IconButton
          variant="ghost"
          size="icon"
          :disabled="disabled"
          :label="
            t('settings.control.remove', {
              name: t('settings.control.points.line', { n: index + 1 }),
            })
          "
          @click="remove(index)"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
      </div>
      <div v-if="open === index" class="others"><SettingRows :rows="others(index)" /></div>
    </li>
  </ul>
  <!-- The row says it as soon as the table has changed. -->
  <p v-if="problem && !error" class="problem" role="alert">
    {{ t(`settings.control.points.${problem}`) }}
  </p>
  <Button
    v-if="node.maxItems === undefined || points.length < node.maxItems"
    variant="secondary"
    size="sm"
    class="justify-self-start"
    :disabled="disabled"
    @click="add"
    ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
      t("settings.control.points.add")
    }}</Button
  >
</template>
<style scoped>
.points {
  display: grid;
  container: points / inline-size;
  gap: 8px;
  min-width: 0;
}
.point {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: end;
  gap: 8px;
}
.cells {
  display: grid;
  grid-template-columns: repeat(var(--columns), minmax(0, 1fr));
  align-items: end;
  gap: 8px;
  max-width: 720px;
}
.cell {
  display: grid;
  gap: 4px;
}
/* The name of the column has the unit, so that narrow fields keep their room for the number. */
.cell :deep(.box > span) {
  display: none;
}
.cell :deep(.box > input) {
  padding-inline-end: 0;
}
.name {
  color: var(--on-surface-variant);
  font-size: 0.875rem;
  hyphens: auto;
  overflow-wrap: anywhere;
}
.actions {
  display: flex;
  align-items: center;
  /* As high as a field. */
  height: 56px;
}
.others {
  grid-column: 1 / -1;
}
/* The names stand above the first line only, unless a line has to wrap. */
.name.later {
  display: none;
}
@container points (width < 36rem) {
  .pairs .cells {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .pairs .name.later {
    display: block;
  }
  .pairs + .pairs {
    margin-top: 16px;
  }
}
@container points (width < 24rem) {
  .point {
    gap: 4px;
  }
  .cells {
    gap: 6px;
  }
  .cells[data-columns="3"] :deep(.box) {
    --field-side: 7px;
  }
  .pairs :deep(.box) {
    --field-side: 11px;
  }
}
/* With little room for the numbers, the buttons go below them. */
@container points (width < 14rem) {
  .point {
    grid-template-columns: minmax(0, 1fr);
  }
  .actions {
    justify-self: end;
    height: 40px;
  }
}
</style>
