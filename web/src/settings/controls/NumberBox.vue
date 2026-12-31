<script setup lang="ts">
/**
 * A number to type, with its unit. A point and a comma both start the decimals, in every
 * language, and a value out of bounds stays as typed, so that its line can say what is wrong.
 */
import { computed, nextTick, onMounted, shallowRef, useTemplateRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import { withOwnSeparator } from "../units";

const props = defineProps<{
  value: number | null;
  unit?: string;
  /** Names the field where no visible label does. */
  label?: string;
  /** The id of the text field, for a link from elsewhere. */
  field?: string;
  placeholder?: string;
  /** Only whole numbers. */
  whole?: boolean;
  /** Phones may show keys without a minus sign. */
  positive?: boolean;
  invalid?: boolean;
  /** The ids of the texts that explain the field. */
  described?: string;
  disabled?: boolean;
}>();
const emit = defineEmits<{ change: [value: number | null] }>();
const { locale } = useI18n();
const name = computed(() =>
  props.label && props.unit ? `${props.label} (${props.unit})` : props.label,
);
/** Before the field reads the text, which takes the separator of the other language for grouping. */
function separate({ target }: Event) {
  if (!(target instanceof HTMLInputElement)) return;
  const text = withOwnSeparator(target.value, locale.value);
  if (text === target.value) return;
  const at = target.selectionStart;
  target.value = text;
  target.setSelectionRange(at, at);
}
/**
 * The number as typed. The setting may round it, which must not change the text before the next
 * digit. Another value from elsewhere counts at once.
 */
const typed = shallowRef<number | null>();
let typing = false;
function change(next: number | null) {
  typed.value = next;
  typing = true;
  emit("change", next);
  void nextTick(() => (typing = false));
}
watch(
  () => props.value,
  () => {
    if (!typing) typed.value = undefined;
  },
);
const around = useTemplateRef("around");
// Not in the template: Vue passes an event on to a second listener only if the clock moves,
// and the browser tests stop it.
onMounted(() => {
  around.value?.addEventListener("input", separate, { capture: true });
  around.value?.addEventListener("focusout", () => (typed.value = undefined));
});
</script>
<template>
  <div class="contents" ref="around">
    <NumberInput
      :value="typed === undefined ? value : typed"
      :step="whole ? 1 : 1e-9"
      :format="{ maximumFractionDigits: whole ? 0 : 9, useGrouping: false }"
      :locale="locale"
      :disabled="disabled"
      @value-change="change"
    >
      <NumberInputGroup class="control box">
        <NumberInputControl
          :id="field"
          class="input"
          :aria-label="name"
          :aria-invalid="invalid || undefined"
          :aria-describedby="described"
          v-bind="positive ? { inputmode: whole ? 'numeric' : 'decimal' } : {}"
          :placeholder="placeholder"
        />
        <span v-if="unit" class="unit" aria-hidden="true">{{ unit }}</span>
      </NumberInputGroup>
    </NumberInput>
  </div>
</template>
<style scoped>
.box {
  max-width: 260px;
  gap: 8px;
}
.input {
  flex: 1;
  width: 100%;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
.unit {
  flex: none;
  color: var(--quiet);
  font-size: 0.875rem;
}
@media (pointer: coarse) {
  .box {
    min-height: 44px;
  }
}
</style>
