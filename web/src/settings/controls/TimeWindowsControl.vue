<script setup lang="ts">
/**
 * Times of the week, each as a sentence that opens to its days, times and value.
 *
 * The path is the list or the object with it. A tariff shows one amount for all times. Periods
 * with another amount stand above it, because the backend takes the first one that fits.
 */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Add01Icon,
  ArrowUp01Icon,
  Delete02Icon,
  PencilEdit02Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useCatalog } from "../catalog";
import { useSetting, useSettings } from "../context";
import { deepEqual } from "../draft";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import WindowEditor from "./WindowEditor.vue";
import {
  allDay,
  gapOf,
  isAlways,
  overruled,
  periodsOf,
  windowsOf,
  withCommon,
  type Period,
  type Stored,
} from "./windows";
import { listPath, storedWindows, useWords, windowKind, type WindowKind } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { update } = useSettings();
const { whenOf, valueOf, gapText, unitAt } = useWords();
const list = computed(() => listPath(props.path));
const inObject = computed(() => list.value !== props.path);
const { node, value: whole, disabled } = useSetting(() => props.path);
const { value } = useSetting(() => list.value);
const kind = computed(() => windowKind(list.value));
const windows = computed(() => storedWindows(value.value));
/** The sentences as somebody put them. Two that say the same for a moment stay two. */
const own = shallowRef<readonly Period[]>([]);
const periods = computed(() =>
  deepEqual(windowsOf(own.value), windows.value) ? own.value : periodsOf(windows.value),
);
const open = shallowRef<number | null>(null);
const tariff = computed(() => kind.value === "value");
/** The amount that applies when nothing above it does. */
const rest = computed(() => {
  const last = periods.value.at(-1);
  // One that is being changed stays where it is, whatever it says meanwhile.
  const editing = open.value === periods.value.length - 1;
  return tariff.value && last && isAlways(last) && !editing ? last : undefined;
});
const special = computed(() => (rest.value ? periods.value.slice(0, -1) : periods.value));
const valuePath = computed(() => [...list.value, "0", "value"]);
/** The unit stays while somebody types. */
const unit = unitAt(valuePath.value);
const gap = computed(() =>
  tariff.value && !rest.value && special.value.length ? gapOf(windows.value) : null,
);
const losing = computed(() =>
  tariff.value || kind.value === "reserve" ? overruled(periods.value) : [],
);

function write(next: readonly Period[]) {
  own.value = next;
  const stored = windowsOf(next);
  const items =
    kind.value === "pairs" ? stored.map((item) => [item.start_time, item.end_time]) : stored;
  if (!inObject.value) return update(list.value, items);
  // No entry at all brings back the preset times. An empty list would mean "never".
  if (items.length === 0 && node.value.nullable) return update(props.path, null);
  if (whole.value === null || whole.value === undefined)
    return update(props.path, { windows: items });
  update(list.value, items);
}
const tail = () => (rest.value ? [rest.value] : []);
const change = (index: number, period: Period) =>
  write([...special.value.map((item, at) => (at === index ? period : item)), ...tail()]);
function remove(index: number) {
  open.value = null;
  write([...special.value.filter((_, at) => at !== index), ...tail()]);
}
function earlier(index: number) {
  const next = [...special.value];
  next.splice(index - 1, 2, next[index]!, next[index - 1]!);
  open.value = index - 1;
  write([...next, ...tail()]);
}
/** Times to start from. The new period opens so that they get changed. */
const starts: Readonly<Record<WindowKind, Stored>> = {
  value: { start_time: "22:00", end_time: "06:00", value: null },
  reserve: { start_time: "06:00", end_time: "22:00", value: null },
  run: { start_time: "08:00", end_time: "20:00", value: 0 },
  plain: { start_time: "08:00", end_time: "20:00" },
  pairs: { start_time: "01:00", end_time: "03:00" },
};
function add() {
  const [period] = periodsOf([starts[kind.value]]);
  // A sentence of its own, also when it says the same as the one before.
  const place = special.value.length;
  write([...special.value, period!, ...tail()]);
  open.value = place;
}
/** Keeps everything the window for all times had while its amount is typed anew. */
let former: Period | undefined;
function setRest(next: number | null) {
  const before = rest.value ?? former;
  former = rest.value ?? former;
  const period = before ?? periodsOf([{ ...allDay, value: next }])[0]!;
  write(next === null ? special.value : [...special.value, withCommon(period, { value: next })]);
}
const sentence = (period: Period) =>
  (period.days.length ||
  kind.value === "pairs" ||
  typeof period.windows[0]?.day_of_week === "string"
    ? ""
    : `${t("settings.control.windows.everyDay")}, `) + whenOf(period);
const amountLabel = computed(() =>
  t(`settings.control.windows.${special.value.length ? "otherTimes" : "allTimes"}`, {
    name: labelOf(valuePath.value),
  }),
);
</script>
<template>
  <div class="windows">
    <p v-if="!tariff && special.length === 0" class="muted">
      {{ t("settings.control.windows.none") }}
    </p>
    <ul v-if="special.length" class="periods">
      <li v-for="(period, index) in special" :key="index" class="period">
        <div class="line">
          <p class="sentence">
            <span>{{ sentence(period) }}</span
            ><b v-if="valueOf(period, list)">{{ valueOf(period, list) }}</b>
          </p>
          <Button
            variant="text"
            size="sm"
            :aria-expanded="open === index"
            :aria-label="
              t(`settings.control.windows.${open === index ? 'done' : 'edit'}`) +
              ': ' +
              sentence(period)
            "
            @click="open = open === index ? null : index"
            ><HugeiconsIcon
              :icon="open === index ? Tick02Icon : PencilEdit02Icon"
              :stroke-width="2"
              aria-hidden="true"
            />{{ t(`settings.control.windows.${open === index ? "done" : "edit"}`) }}</Button
          >
        </div>
        <p v-if="losing.includes(index)" class="hint">
          {{ t("settings.control.windows.overruled") }}
        </p>
        <div v-if="open === index" class="body">
          <WindowEditor
            :period="period"
            :kind="kind"
            :list="list"
            :disabled="disabled"
            @change="(next: Period) => change(index, next)"
          />
          <div class="actions">
            <Button
              v-if="index > 0 && (tariff || kind === 'reserve')"
              variant="text"
              size="sm"
              :disabled="disabled"
              @click="earlier(index)"
              ><HugeiconsIcon :icon="ArrowUp01Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.control.windows.earlier")
              }}</Button
            >
            <Button variant="text" size="sm" :disabled="disabled" @click="remove(index)"
              ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.control.windows.remove")
              }}</Button
            >
          </div>
        </div>
      </li>
    </ul>
    <div v-if="tariff" class="rest">
      <span class="name">{{ amountLabel }}</span>
      <AmountInput
        :value="rest?.windows[0]?.value"
        :unit="unit"
        :label="amountLabel"
        :disabled="disabled"
        @change="setRest"
      />
    </div>
    <Message v-if="gap" tone="warning">
      {{ t("settings.control.windows.gap", { when: gapText(gap) }) }}
    </Message>
    <Button
      variant="secondary"
      size="sm"
      class="justify-self-start"
      :disabled="disabled"
      @click="add"
      ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
        t(`settings.control.windows.${tariff && special.length === 0 ? "split" : "add"}`)
      }}</Button
    >
    <p v-if="(tariff || kind === 'reserve') && special.length > 1" class="hint">
      {{ t("settings.control.windows.first") }}
    </p>
    <p v-else-if="(kind === 'plain' || kind === 'run') && special.length > 0" class="hint">
      {{ t("settings.control.windows.fits") }}
    </p>
  </div>
</template>
<style scoped>
.windows {
  display: grid;
  gap: 12px;
  min-width: 0;
}
.periods {
  display: grid;
  gap: 8px;
}
.period {
  display: grid;
  gap: 6px;
  min-width: 0;
  padding: 8px 8px 8px 14px;
  border: 1px solid var(--outline-variant);
  border-radius: 12px;
}
.line {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.sentence {
  display: flex;
  flex-wrap: wrap;
  gap: 0 12px;
  min-width: 0;
  font-size: 1rem;
  overflow-wrap: anywhere;
}
.body {
  display: grid;
  gap: 14px;
  padding: 10px 6px 6px 0;
  border-top: 1px solid var(--outline-variant);
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.rest {
  display: grid;
  gap: 6px;
}
.name {
  font-size: 0.875rem;
  font-weight: 600;
}
</style>
