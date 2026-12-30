<script setup lang="ts">
/**
 * What Home Assistant knows about the home, as a list to check. Each suggestion names its source,
 * can be changed and becomes an open edit only with the button at the end.
 */
import { computed, reactive, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Radio, RadioGroup, RadioIndicator } from "@ui-sdk/vue/radio";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowRightIcon, Delete02Icon } from "@hugeicons/core-free-icons";
import type { HomeAssistantEntity, HomeAssistantHome } from "@/api";
import CheckBox from "@/components/CheckBox.vue";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import SearchSelect, { type Choice } from "./controls/SearchSelect.vue";
import { useCurrency, useSettings } from "./context";
import { getAt } from "./draft";
import {
  asSuggested,
  readEnergy,
  roofOf,
  solarInputs,
  suggest,
  take,
  type Answer,
  type Kind,
  type Suggestion,
} from "./suggest";
import { hasOwnForecast } from "./sources";
import { toShown, toStored, unitOf } from "./units";

const props = defineProps<{
  home: HomeAssistantHome | null;
  state: "loading" | "failed" | "absent" | "ready";
}>();
const emit = defineEmits<{ next: []; retry: [] }>();
const { t, locale } = useI18n();
const { draft, base, disabled, update } = useSettings();

/** What is set meanwhile, for example in another window, is no suggestion any more. */
const items = computed(() => (props.state === "loading" ? [] : suggest(props.home, draft.value)));
const answers = reactive(new Map<Kind, Answer>());
const ticked = reactive(new Set<Kind>());
const editing = shallowRef<Kind | null>(null);
const sides = shallowRef<string | null>(null);
// The answers stay while the list changes, and start anew with another answer of Home Assistant.
watch(
  [items, () => props.home, () => props.state],
  ([, home, state], [, homeBefore, stateBefore]) => {
    if (home !== homeBefore || state !== stateBefore) {
      answers.clear();
      ticked.clear();
    }
    for (const item of items.value) {
      if (answers.has(item.kind)) continue;
      answers.set(item.kind, asSuggested(item));
      if (item.sure !== "ask") ticked.add(item.kind);
    }
  },
  { immediate: true },
);
/** A price without a number is no answer. */
const isAnswered = (item: Suggestion) =>
  item.unit !== "price" || answerOf(item.kind).amount !== null;
const chosen = computed(() =>
  items.value.filter((item) => ticked.has(item.kind) && isAnswered(item)),
);

const known = computed(
  () => new Map((props.home?.entities ?? []).map((entity) => [entity.entity_id, entity])),
);
const nameOf = (id: string) => known.value.get(id)?.name ?? id;
function reading(entity: HomeAssistantEntity) {
  const { state } = entity;
  let { unit } = entity;
  let number = state.trim() === "" ? Number.NaN : Number(state);
  // A meter of many years in Wh is easier to compare in kWh.
  if ((unit === "Wh" || unit === "W") && Math.abs(number) >= 1000) {
    number /= 1000;
    unit = `k${unit}`;
  }
  const value = Number.isNaN(number)
    ? state
    : number.toLocaleString(locale.value, { maximumFractionDigits: unit?.includes("/") ? 3 : 1 });
  return [value, unit].filter(Boolean).join(" ");
}
const choicesOf = ({ choices = [] }: Suggestion, chosen: readonly string[], own?: string) =>
  choices
    .filter(({ entity_id }) => entity_id === own || !chosen.includes(entity_id))
    .map((entity): Choice => ({
      value: entity.entity_id,
      label: entity.name,
      help: [entity.device, entity.area].filter(Boolean).join(", "),
      detail: reading(entity),
    }));
const currency = useCurrency();
const unitFor = ({ unit, amount }: Suggestion) =>
  unitOf({ input: unit }, {}, unit === "energy" ? 10_000 : amount, currency.value);
const canChange = (item: Suggestion) => Boolean(item.choices || item.unit);
const answerOf = (kind: Kind) => answers.get(kind) ?? { entities: [], amount: null };
const change = (kind: Kind, next: Partial<Answer>) =>
  answers.set(kind, { ...answerOf(kind), ...next });
const replace = (kind: Kind, index: number, id: string | null) =>
  change(kind, {
    entities: answerOf(kind).entities.flatMap((own, at) => (at !== index ? [own] : id ? [id] : [])),
  });

/** What a suggestion would enter, in one line. */
function valueOf(item: Suggestion): string {
  const { entities, amount } = answerOf(item.kind);
  const unit = unitFor(item);
  const number =
    item.unit &&
    (amount === null
      ? t(`settings.setup.found.${item.unit === "price" ? "noPrice" : "noSize"}`)
      : `${toShown(amount, unit).toLocaleString(locale.value, { maximumFractionDigits: 2 })} ${unit.unit}`);
  const sensors = entities.map((id) => {
    const entity = known.value.get(id);
    return entity
      ? `${entity.name} (${t("settings.setup.found.now", { value: reading(entity) })})`
      : id;
  });
  if (item.kind === "battery")
    return [
      number,
      sensors[0]
        ? t("settings.setup.found.level", { name: sensors[0] })
        : t("settings.setup.found.noLevel"),
    ].join(", ");
  return [number, ...sensors].filter(Boolean).join(", ");
}
const whyOf = ({ kind, from }: Suggestion) =>
  t(`settings.setup.found.why.${kind === "battery" && from === "sensors" ? "batteryGuess" : kind}`);
const certaintyOf = ({ sure, from }: Suggestion) => (from === "advice" ? "advice" : sure);

const energy = computed(() => (props.home ? readEnergy(props.home) : null));
const inputs = computed(() => (props.home ? solarInputs(props.home) : []));
const list = (names: readonly string[]) =>
  new Intl.ListFormat(locale.value, { type: "conjunction" }).format(names);
const hints = computed(() => {
  const of = (use: "panels" | "battery") => inputs.value.filter((input) => input.use === use);
  const systems = energy.value?.solar.length ?? 0;
  const [panels, battery] = [of("panels"), of("battery")];
  return [
    ...(systems > 0 ? [t("settings.setup.found.sides.dashboard", { n: systems }, systems)] : []),
    ...(panels.length > 0
      ? [
          t(
            "settings.setup.found.sides.inputs",
            {
              n: panels.length,
              names: list(panels.map(({ name, entity }) => `${name} (${reading(entity)})`)),
            },
            panels.length,
          ),
        ]
      : []),
    ...(battery.length > 0
      ? [t("settings.setup.found.sides.battery", { names: list(battery.map(({ name }) => name)) })]
      : []),
  ];
});
const asksForRoof = computed(() => {
  const provider = getAt(draft.value, ["pvforecast", "provider"]);
  const planes = getAt(draft.value, ["pvforecast", "planes"]);
  return !provider && !(Array.isArray(planes) && planes.length > 0) && !hasOwnForecast(draft.value);
});

function confirm() {
  const confirmed = chosen.value.map(({ kind }) => [kind, answerOf(kind)] as const);
  const roof =
    sides.value !== null && asksForRoof.value
      ? roofOf(Number(sides.value), draft.value, base.value)
      : [];
  for (const [path, value] of [...take(confirmed, draft.value), ...roof]) update(path, value);
  emit("next");
}
const count = computed(
  () => chosen.value.length + (sides.value !== null && asksForRoof.value ? 1 : 0),
);
</script>

<template>
  <div class="found">
    <div class="grid gap-1.5">
      <h2>{{ t(`settings.setup.found.${home ? "title" : "titleAlone"}`) }}</h2>
      <p v-if="state === 'loading'" class="muted" role="status">
        {{ t("settings.setup.found.loading") }}
      </p>
      <p v-else class="muted">
        {{ t(`settings.setup.found.${items.length || asksForRoof ? "lead" : "none"}`) }}
      </p>
    </div>
    <div v-if="state === 'failed'" class="line flex-wrap gap-3">
      <p class="muted min-w-0 flex-1 basis-64" role="status">
        {{ t("settings.setup.found.failed") }}
      </p>
      <Button variant="outline" @click="emit('retry')">{{ t("ui.retry") }}</Button>
    </div>

    <ul v-if="items.length" class="items">
      <li v-for="item in items" :key="item.kind" :data-off="!chosen.includes(item) || undefined">
        <label class="tick">
          <CheckBox
            :checked="chosen.includes(item)"
            :disabled="disabled || !isAnswered(item)"
            @update:checked="
              (on: boolean) => (on ? ticked.add(item.kind) : ticked.delete(item.kind))
            "
          />
          <span class="what">
            <b>{{ t(`settings.setup.found.kind.${item.kind}`) }}</b>
            <span v-if="valueOf(item)">{{ valueOf(item) }}</span>
          </span>
        </label>
        <Badge :variant="certaintyOf(item) === 'ask' ? 'outline' : 'secondary'">{{
          t(`settings.setup.found.certainty.${certaintyOf(item)}`)
        }}</Badge>
        <Button
          v-if="canChange(item)"
          variant="outline"
          size="sm"
          :disabled="disabled"
          :aria-expanded="editing === item.kind"
          :aria-label="
            editing === item.kind
              ? undefined
              : t('settings.setup.found.changeOf', {
                  name: t(`settings.setup.found.kind.${item.kind}`),
                })
          "
          @click="editing = editing === item.kind ? null : item.kind"
          >{{ t(`settings.setup.found.${editing === item.kind ? "close" : "change"}`) }}</Button
        >
        <p class="muted why">{{ whyOf(item) }}</p>
        <div v-if="editing === item.kind" class="edit">
          <div v-if="item.unit" class="field">
            <span class="text-sm font-semibold">{{
              t(`settings.setup.found.${item.unit === "energy" ? "size" : "price"}`)
            }}</span>
            <NumberInput
              :value="
                answerOf(item.kind).amount === null
                  ? null
                  : toShown(answerOf(item.kind).amount!, unitFor(item))
              "
              :min="0"
              :step="1e-9"
              :format="{ maximumFractionDigits: 6, useGrouping: false }"
              :locale="locale"
              :disabled="disabled"
              @value-change="
                (next: number | null) =>
                  change(item.kind, {
                    amount: next === null ? null : toStored(next, unitFor(item)),
                  })
              "
            >
              <NumberInputGroup class="control amount">
                <NumberInputControl
                  class="amount-input"
                  :aria-label="`${t(`settings.setup.found.${item.unit === 'energy' ? 'size' : 'price'}`)} (${unitFor(item).unit})`"
                />
                <span class="muted" aria-hidden="true">{{ unitFor(item).unit }}</span>
              </NumberInputGroup>
            </NumberInput>
          </div>
          <div v-if="item.choices" class="field">
            <span class="text-sm font-semibold">{{ t("settings.setup.found.sensor") }}</span>
            <div v-for="(id, index) in answerOf(item.kind).entities" :key="id" class="sensor">
              <SearchSelect
                :value="id"
                :options="choicesOf(item, answerOf(item.kind).entities, id)"
                :label="
                  t('settings.setup.found.sensorOf', {
                    name: t(`settings.setup.found.kind.${item.kind}`),
                  })
                "
                :disabled="disabled"
                @choose="(next) => next && replace(item.kind, index, next)"
              />
              <Button
                variant="ghost"
                size="icon"
                :disabled="disabled"
                :aria-label="t('settings.setup.found.remove', { name: nameOf(id) })"
                @click="replace(item.kind, index, null)"
                ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
              /></Button>
            </div>
            <SearchSelect
              v-if="item.kind !== 'battery' || answerOf(item.kind).entities.length === 0"
              :key="answerOf(item.kind).entities.length"
              :value="null"
              :options="choicesOf(item, answerOf(item.kind).entities)"
              :label="t('settings.setup.found.add')"
              :placeholder="
                answerOf(item.kind).entities.length ? t('settings.setup.found.add') : undefined
              "
              :disabled="disabled"
              @choose="
                (next) =>
                  next && change(item.kind, { entities: [...answerOf(item.kind).entities, next] })
              "
            />
          </div>
        </div>
      </li>
    </ul>

    <section v-if="asksForRoof && state !== 'loading'" class="grid gap-3">
      <h3 id="roof-sides" class="text-base font-semibold">
        {{ t("settings.setup.found.sides.title") }}
      </h3>
      <p class="muted">{{ t("settings.setup.found.sides.why") }}</p>
      <ul v-if="hints.length" class="hints muted">
        <li v-for="hint in hints" :key="hint">{{ hint }}</li>
      </ul>
      <RadioGroup
        class="counts"
        aria-labelledby="roof-sides"
        :value="sides"
        :disabled="disabled"
        @value-change="(next) => (sides = String(next))"
      >
        <label v-for="number in 5" :key="number" class="count">
          <Radio :value="String(number - 1)"><RadioIndicator /></Radio>
          {{ t(`settings.setup.found.sides.count.${number - 1}`) }}
        </label>
      </RadioGroup>
      <p class="muted" role="status">
        {{
          t(
            `settings.setup.found.sides.${sides === null ? "later" : sides === "0" ? "afterNone" : "after"}`,
          )
        }}
      </p>
    </section>

    <div v-if="state !== 'loading'" class="actions">
      <Button size="lg" :disabled="disabled" @click="confirm"
        >{{ t("settings.setup.found.take", { n: count }, count)
        }}<HugeiconsIcon :icon="ArrowRightIcon" :stroke-width="2" aria-hidden="true"
      /></Button>
      <Button v-if="count" variant="ghost" size="lg" :disabled="disabled" @click="emit('next')">{{
        t("settings.setup.found.skip")
      }}</Button>
    </div>
  </div>
</template>

<style scoped>
.found {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 24px;
  min-width: 0;
}
.items {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  margin: 0;
  padding: 0;
  list-style: none;
}
.items li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto auto;
  align-items: center;
  gap: 4px 12px;
  padding: 14px 0;
  border-top: 1px solid var(--border);
}
.items li:last-child {
  border-bottom: 1px solid var(--border);
}
.tick {
  display: flex;
  gap: 12px;
  min-height: 44px;
  align-items: center;
  cursor: pointer;
}
.what {
  display: grid;
  gap: 2px;
  min-width: 0;
  overflow-wrap: anywhere;
}
.what b {
  font-weight: 650;
}
[data-off] .what {
  color: var(--quiet);
}
.why {
  grid-column: 1 / -1;
  padding-inline-start: 32px;
}
.edit {
  grid-column: 1 / -1;
  display: grid;
  gap: 16px;
  margin: 8px 0 4px 32px;
}
.field {
  display: grid;
  gap: 6px;
  min-width: 0;
}
.sensor {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  gap: 8px;
  align-items: center;
}
.amount {
  max-width: 220px;
  gap: 8px;
}
.amount-input {
  flex: 1;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
.hints {
  display: grid;
  gap: 4px;
  margin: 0;
  padding-inline-start: 20px;
  list-style: disc;
}
.counts {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.count {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 44px;
  padding: 0 16px;
  border: 1px solid var(--border);
  border-radius: 12px;
  cursor: pointer;
}
.count:has([data-checked]) {
  border-color: var(--primary);
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
@media (max-width: 520px) {
  .items li {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .tick {
    grid-column: 1 / -1;
  }
  .items li > :nth-child(2) {
    margin-inline-start: 32px;
    justify-self: start;
  }
  .edit {
    margin-inline-start: 0;
  }
}
</style>
