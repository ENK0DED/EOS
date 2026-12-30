<script setup lang="ts">
/** A price or percentage that is the same all day or depends on the time of day. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import AmountInput from "../AmountInput.vue";
import AnswerCards from "../AnswerCards.vue";
import { entryAt, useCatalog } from "../catalog";
import { useSetting } from "../context";
import { nodeAt, type Path } from "../schema";
import { allDay, allDayValue } from "../sources";
import { toShown, toStored, unitOf } from "../units";
import { controlFor } from "./index";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { node, value, base, disabled, set } = useSetting(() => props.path);
const valuePath = computed<Path>(() => [...props.path, "0", "value"]);
const unit = computed(() =>
  unitOf(entryAt(valuePath.value), nodeAt(valuePath.value) ?? {}, allDayValue(base.value)),
);
const label = computed(() => labelOf(valuePath.value));
const single = computed(() => allDayValue(value.value));
/** The answer before a value is entered. It alone changes nothing. */
const picked = shallowRef<"allDay" | "byTime" | null>(null);
const mode = computed(() => picked.value ?? (single.value === undefined ? "byTime" : "allDay"));
const count = computed(() => (Array.isArray(value.value) ? value.value.length : 0));
const windows = computed(() => controlFor(node.value, { input: "timewindows" }));
const min = computed(() => nodeAt(valuePath.value)?.min);
function change(shown: number | null) {
  picked.value = "allDay";
  set(shown === null ? [] : allDay(toStored(shown, unit.value), value.value));
}
</script>
<template>
  <AnswerCards
    :question="t('settings.source.tariff.title')"
    :answers="[
      { value: 'allDay', label: t('settings.source.tariff.allDay') },
      {
        value: 'byTime',
        label: t('settings.source.tariff.byTime'),
        help: t('settings.source.tariff.byTimeHelp'),
      },
    ]"
    :value="mode"
    :disabled="disabled"
    @choose="(next) => (picked = next === 'byTime' ? 'byTime' : 'allDay')"
  />
  <component :is="windows" v-if="mode === 'byTime'" :path="path" />
  <template v-else>
    <AmountInput
      :label="label"
      :unit="unit.unit"
      :value="typeof single === 'number' ? toShown(single, unit) : null"
      :min="min"
      :disabled="disabled"
      @change="change"
    />
    <p v-if="single === undefined" class="callout">
      {{ t("settings.source.tariff.replaces", { n: count }) }}
    </p>
  </template>
</template>
