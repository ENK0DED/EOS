<script setup lang="ts">
/** One period: its days, its times, and what applies in it. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon, CalendarDaysIcon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import CheckBox from "@/components/CheckBox.vue";
import { Button } from "@/components/ui/button";
import { useCatalog } from "../catalog";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import ToggleRow from "./ToggleRow.vue";
import {
  clockOf,
  clockText,
  isAllDay,
  lengthOf,
  withCommon,
  withDays,
  withEnd,
  withStart,
  type Period,
} from "./windows";
import { useWords, type WindowKind } from "./words";

const props = defineProps<{
  period: Period;
  kind: WindowKind;
  /** The list the period is in. */
  list: Path;
  disabled?: boolean;
}>();
const emit = defineEmits<{ change: [period: Period] }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { names, unitAt, length } = useWords();
const first = computed(() => props.period.windows[0] ?? {});
const start = computed(() => clockOf(first.value.start_time));
const seconds = computed(() => lengthOf(first.value));
const until = computed(() =>
  start.value === null || !seconds.value || seconds.value > 86_400
    ? ""
    : clockText(start.value + seconds.value),
);
const whole = computed(() => isAllDay(props.period));
const night = computed(
  () =>
    !whole.value &&
    start.value !== null &&
    seconds.value !== null &&
    seconds.value <= 86_400 &&
    start.value + seconds.value > 86_400,
);
const every = ["0", "1", "2", "3", "4", "5", "6"];
const dayOptions = computed(() =>
  every.map((value, index) => ({
    value,
    label: names.value.day[index]!,
    name: names.value.longDay[index]!,
  })),
);
const monthOptions = computed(() =>
  names.value.month.map((label, index) => ({
    value: String(index + 1),
    label,
    name: names.value.longMonth[index]!,
  })),
);
const days = computed(() => (props.period.days.length ? props.period.days.map(String) : every));
const presets = [
  { id: "everyDay", days: [] },
  { id: "workdays", days: [0, 1, 2, 3, 4] },
  { id: "weekend", days: [5, 6] },
];
const valuePath = computed(() => [...props.list, "0", "value"]);
/** The unit stays while somebody types. */
const unit = unitAt(valuePath.value);
const run = { factor: 1, unit: "", digits: 0 };
const value = computed(() => first.value.value);

const change = (period: Period) => emit("change", period);
const setDays = (next: readonly number[]) => change(withDays(props.period, next));
/** At least one day stays: a period on no day would mean every day. */
const chooseDays = (next: readonly string[]) => next.length && setDays(next.map(Number));
const chooseMonths = (next: readonly string[]) =>
  change(withDays(props.period, props.period.days, next.length === 12 ? [] : next.map(Number)));
const setWhole = (on: boolean) =>
  // The other way there is no time to go back to, so the day gets a start to change.
  change(on ? withEnd(withStart(props.period, 0), 0) : withStart(withEnd(props.period, 0), 21_600));
function setTime(at: "from" | "until", text: string) {
  const clock = clockOf(text);
  if (clock !== null) change((at === "from" ? withStart : withEnd)(props.period, clock));
}
const limited = props.period.months.length > 0 || Boolean(first.value.date);
const more = shallowRef(limited);
</script>
<template>
  <div class="editor">
    <fieldset v-if="kind !== 'pairs'" class="part">
      <legend>{{ t("settings.control.windows.days") }}</legend>
      <div class="presets">
        <Button
          v-for="preset in presets"
          :key="preset.id"
          variant="secondary"
          size="sm"
          :disabled="disabled"
          @click="setDays(preset.days)"
          ><HugeiconsIcon :icon="CalendarDaysIcon" :stroke-width="2" aria-hidden="true" />{{
            t(`settings.control.windows.${preset.id}`)
          }}</Button
        >
      </div>
      <ToggleRow
        :label="t('settings.control.windows.days')"
        :options="dayOptions"
        :chosen="days"
        :disabled="disabled"
        @choose="chooseDays"
      />
    </fieldset>
    <div class="part">
      <label class="choice"
        ><CheckBox
          :checked="whole"
          :disabled="disabled"
          @update:checked="(on: boolean) => setWhole(on)"
        />{{ t("settings.control.windows.wholeDay") }}</label
      >
      <div v-if="!whole" class="times">
        <Field>
          <FieldLabel>{{ t("settings.control.windows.from") }}</FieldLabel>
          <Input
            type="time"
            :value="start === null ? '' : clockText(start)"
            :disabled="disabled"
            @value-change="(next: string) => setTime('from', next)"
          />
        </Field>
        <Field :invalid="seconds === 0 || undefined">
          <FieldLabel>{{ t("settings.control.windows.until") }}</FieldLabel>
          <Input
            type="time"
            :value="until"
            :disabled="disabled"
            @value-change="(next: string) => setTime('until', next)"
          />
        </Field>
      </div>
      <p v-if="seconds === 0" class="problem" role="alert">
        {{ t("settings.control.windows.noEnd") }}
      </p>
      <p v-else-if="seconds !== null && seconds > 86_400" class="hint">
        {{ t("settings.control.windows.lasts", { length: length(seconds) }) }}
      </p>
      <p v-else-if="night && period.days.length > 0" class="hint">
        {{ t("settings.control.windows.night") }}
      </p>
    </div>
    <div v-if="kind === 'run'" class="part">
      <span class="name">{{ t("settings.control.windows.runLabel") }}</span>
      <AmountInput
        :value="typeof value === 'number' ? Math.floor(value) + 1 : null"
        :unit="run"
        :label="t('settings.control.windows.runLabel')"
        whole
        :invalid="typeof value !== 'number'"
        :disabled="disabled"
        @change="
          (next) =>
            change(withCommon(period, { value: next === null || next < 1 ? null : next - 1 }))
        "
      />
      <p v-if="typeof value !== 'number'" class="problem" role="alert">
        {{ t("settings.control.windows.noRun") }}
      </p>
    </div>
    <div v-else-if="kind === 'value' || kind === 'reserve'" class="part">
      <span class="name">{{ labelOf(valuePath) }}</span>
      <AmountInput
        :value="value"
        :unit="unit"
        :label="labelOf(valuePath)"
        :placeholder="kind === 'reserve' ? t('settings.control.windows.general') : undefined"
        :invalid="kind === 'value' && typeof value !== 'number'"
        :disabled="disabled"
        @change="(next) => change(withCommon(period, { value: next }))"
      />
      <p v-if="kind === 'value' && typeof value !== 'number'" class="problem" role="alert">
        {{ t("settings.problem.required") }}
      </p>
    </div>
    <Collapsible
      v-if="kind !== 'pairs'"
      :open="more"
      @update:open="(next: boolean) => (more = next)"
    >
      <CollapsibleTrigger
        ><template #render="{ props: trigger }"
          ><Button variant="text" size="wrap" v-bind="trigger"
            ><HugeiconsIcon
              :icon="ArrowDown01Icon"
              :stroke-width="2"
              aria-hidden="true"
              class="transition-transform group-data-open/button:rotate-180"
            />{{ t("settings.control.windows.limits") }}</Button
          ></template
        ></CollapsibleTrigger
      >
      <CollapsiblePanel class="limits">
        <fieldset class="part">
          <legend>{{ t("settings.control.windows.months") }}</legend>
          <div class="presets">
            <Button
              variant="secondary"
              size="sm"
              :disabled="disabled || period.months.length === 0"
              @click="chooseMonths([])"
              ><HugeiconsIcon :icon="CalendarDaysIcon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.control.windows.allYear")
              }}</Button
            >
          </div>
          <ToggleRow
            :label="t('settings.control.windows.months')"
            :options="monthOptions"
            :chosen="period.months.map(String)"
            :disabled="disabled"
            @choose="chooseMonths"
          />
        </fieldset>
        <Field class="date">
          <FieldLabel>{{ t("settings.control.windows.date") }}</FieldLabel>
          <Input
            type="date"
            :value="String(first.date ?? '').slice(0, 10)"
            :disabled="disabled"
            @value-change="(next: string) => change(withCommon(period, { date: next || null }))"
          />
          <p class="hint">{{ t("settings.control.windows.dateHint") }}</p>
        </Field>
      </CollapsiblePanel>
    </Collapsible>
  </div>
</template>
<style scoped>
.editor,
.part,
.limits {
  display: grid;
  gap: 16px;
  min-width: 0;
}
.part {
  gap: 8px;
}
.limits {
  padding-top: 12px;
}
.presets {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.part legend,
.name {
  margin-bottom: 6px;
  font-size: 0.875rem;
  font-weight: 600;
}
.name {
  margin-bottom: 0;
}
.times {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
  max-width: 340px;
}
.date {
  max-width: 260px;
}
</style>
