<script setup lang="ts">
/** The steps of a power as chips in percent. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon, Cancel01Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { deepEqual } from "../draft";
import { useSetting } from "../context";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import { useWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { amount, unitAt } = useWords();
const { node, value, disabled, fallback, set } = useSetting(() => props.path);
const unit = unitAt([...props.path, "0"]);
const list = (stored: unknown): number[] | null =>
  Array.isArray(stored) ? (stored as number[]) : null;
const own = computed(() => list(value.value));
/** What applies: the own levels, else the preset ones. An empty list is a choice of its own. */
const levels = computed(() => own.value ?? list(fallback.value) ?? []);
/** Only charging can also be "not at all". Elsewhere the backend refuses a zero. */
const zero = computed(() => props.path.at(-1) === "charge_rates");
const evenly = (parts: number) =>
  Array.from({ length: parts + 1 }, (_, index) => index / parts).slice(zero.value ? 0 : 1);
const quick = computed(() => [
  { id: "fine", levels: evenly(10) },
  { id: "coarse", levels: evenly(4) },
  { id: "full", levels: evenly(1) },
]);
const next = shallowRef<number | null>(null);
const wrong = computed(
  () => next.value !== null && (next.value > 1 || (zero.value ? next.value < 0 : next.value <= 0)),
);
function add() {
  if (next.value === null || wrong.value) return;
  set([...new Set([...levels.value, next.value])].toSorted((a, b) => a - b));
  next.value = null;
}
const remove = (level: number) => set(levels.value.filter((item) => item !== level));
</script>
<template>
  <p v-if="own === null && levels.length" class="hint">{{ t("settings.control.levels.preset") }}</p>
  <p v-if="levels.length === 0" class="muted">{{ t("settings.control.levels.none") }}</p>
  <ul v-else class="chips">
    <li v-for="level in levels" :key="level">
      <button
        type="button"
        class="chip"
        :disabled="disabled || (zero && levels.length === 1)"
        :aria-label="t('settings.control.remove', { name: amount(level, unit) })"
        @click="remove(level)"
      >
        {{ amount(level, unit)
        }}<HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />
      </button>
    </li>
  </ul>
  <form class="add" @submit.prevent="add">
    <AmountInput
      :value="next"
      :unit="unit"
      :label="t('settings.control.levels.new')"
      :placeholder="t('settings.control.levels.new')"
      :invalid="wrong"
      :disabled="disabled"
      @change="(level) => (next = level)"
    />
    <Button type="submit" variant="outline" :disabled="disabled || next === null || wrong"
      ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
        t("settings.control.levels.add")
      }}</Button
    >
  </form>
  <p v-if="wrong" class="problem" role="alert">
    {{ t(`settings.control.levels.${zero ? "range" : "rangeAbove"}`) }}
  </p>
  <div class="quick" role="group" :aria-label="t('settings.control.levels.quick')">
    <Button
      v-for="choice in quick"
      :key="choice.id"
      variant="ghost"
      size="sm"
      :aria-pressed="deepEqual(levels, choice.levels)"
      :disabled="disabled"
      @click="set(choice.levels)"
      >{{ t(`settings.control.levels.${choice.id}`) }}</Button
    >
    <Button
      v-if="node.nullable && own !== null"
      variant="ghost"
      size="sm"
      :disabled="disabled"
      @click="set(null)"
      >{{ t("settings.page.default") }}</Button
    >
  </div>
</template>
<style scoped>
.chips,
.quick,
.add {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.chip {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 36px;
  padding-inline: 12px 8px;
  border: 1px solid var(--control-edge);
  border-radius: 18px;
  font-size: 14px;
}
.chip:hover:enabled {
  border-color: var(--primary);
}
.chip:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}
.chip svg {
  width: 14px;
  color: var(--quiet);
}
@media (pointer: coarse) {
  .chip {
    min-height: 44px;
  }
}
</style>
