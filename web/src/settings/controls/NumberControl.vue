<script setup lang="ts">
/** A number in the unit of daily life. The configuration keeps its own unit. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import { useSetting } from "../context";
import { useDescribe } from "../describe";
import type { Path } from "../schema";
import { toShown, toStored } from "../units";

const props = defineProps<{ path: Path }>();
const { t, locale } = useI18n();
const describe = useDescribe();
const { id, node, value, base, label, unit, error, disabled, fallback, set } = useSetting(
  () => props.path,
);
const whole = computed(() => node.value.type === "integer" && unit.value.factor === 1);
const step = computed(() => (whole.value ? (node.value.step ?? 1) : 1e-9));
const format = computed(() => ({
  maximumFractionDigits: whole.value ? 0 : 9,
  useGrouping: false,
}));
const limit = (bound: number | undefined) =>
  bound === undefined ? undefined : toShown(bound, unit.value);

function change(shown: number | null) {
  if (shown === null) return set(null);
  const next = toStored(shown, unit.value);
  // The way through the shown unit must not turn an untouched value into an edit.
  const stored = base.value;
  const near =
    typeof stored === "number" && Math.abs(next - stored) <= 1e-9 * Math.max(1, Math.abs(stored));
  set(near ? stored : node.value.type === "integer" ? Math.round(next) : next);
}
</script>
<template>
  <NumberInput
    :value="typeof value === 'number' ? toShown(value, unit) : null"
    :min="limit(node.min)"
    :max="limit(node.max)"
    :step="step"
    :format="format"
    :locale="locale"
    :disabled="disabled"
    @value-change="change"
  >
    <NumberInputGroup class="control number">
      <NumberInputControl
        :id="'input-' + id"
        class="input"
        :aria-label="unit.unit ? `${label} (${unit.unit})` : label"
        :aria-invalid="error ? true : undefined"
        :placeholder="fallback === null ? t('settings.unset') : describe(path, fallback)"
      />
      <span v-if="unit.unit" class="unit" aria-hidden="true">{{ unit.unit }}</span>
    </NumberInputGroup>
  </NumberInput>
</template>
<style scoped>
.number {
  max-width: 260px;
  gap: 8px;
}
.input {
  flex: 1;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
.unit {
  color: var(--quiet);
  font-size: 14px;
}
</style>
