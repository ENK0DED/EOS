<script setup lang="ts">
/** A number in the unit of daily life. The configuration keeps its own unit. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting } from "../context";
import { useDescribe } from "../describe";
import type { Path } from "../schema";
import { toShown, toStored } from "../units";
import NumberBox from "./NumberBox.vue";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const describe = useDescribe();
const { id, node, value, base, label, unit, error, disabled, fallback, set } = useSetting(
  () => props.path,
);
const whole = computed(() => node.value.type === "integer" && unit.value.factor === 1);
const positive = computed(() => (node.value.min ?? node.value.xmin ?? -1) >= 0);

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
  <NumberBox
    :value="typeof value === 'number' ? toShown(value, unit) : null"
    :unit="unit.unit"
    :label="label"
    :field="'input-' + id"
    :placeholder="fallback === null ? t('settings.unset') : describe(path, fallback)"
    :whole="whole"
    :positive="positive"
    :invalid="Boolean(error)"
    :described="`help-${id} error-${id}`"
    :disabled="disabled"
    @change="change"
  />
</template>
