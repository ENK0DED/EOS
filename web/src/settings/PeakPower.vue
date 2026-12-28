<script setup lang="ts">
/** Work out the peak power of a panel surface from the number and power of its modules. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Field, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import { Button } from "@/components/ui/button";
import { countProblem, modulesPower, wattsProblem } from "./modules";

defineProps<{ disabled?: boolean }>();
const emit = defineEmits<{ update: [kilowatts: number] }>();
const { t, locale } = useI18n();
const open = shallowRef(false);
const count = shallowRef<number | null>(null);
const watts = shallowRef<number | null>(null);
const inputs = computed(() => [
  { name: "count", ref: count, problem: countProblem(count.value) },
  { name: "watts", ref: watts, problem: wattsProblem(watts.value) },
]);
// The numbers stay as typed: one out of range is refused below, not changed.
const step = 1e-12;
const format = { maximumFractionDigits: 12, useGrouping: false };
const power = computed(() => modulesPower(count.value, watts.value));

function use() {
  if (power.value === null) return;
  emit("update", power.value);
  open.value = false;
}
</script>

<template>
  <Collapsible :open="open" class="mt-1.5" @open-change="(next: boolean) => (open = next)">
    <CollapsibleTrigger :disabled="disabled"
      ><template #render="{ props: trigger }"
        ><Button variant="link" size="inline" v-bind="trigger"
          ><HugeiconsIcon
            :icon="ArrowDown01Icon"
            :stroke-width="2"
            aria-hidden="true"
            class="transition-transform group-data-open/button:rotate-180"
          />{{ t("settings.modules.open") }}</Button
        ></template
      ></CollapsibleTrigger
    >
    <CollapsiblePanel>
      <form class="grid items-start gap-3 pt-3 sm:grid-cols-2" @submit.prevent="use">
        <Field
          v-for="{ name, ref: number, problem } in inputs"
          :key="name"
          class="field"
          :disabled="disabled"
          :invalid="problem ? true : undefined"
        >
          <FieldLabel class="label">{{ t(`settings.modules.${name}`) }}</FieldLabel>
          <NumberInput
            :value="number.value"
            :step="step"
            :format="format"
            :locale="locale"
            @value-change="(next: number | null) => (number.value = next)"
          >
            <NumberInputGroup class="control"><NumberInputControl /></NumberInputGroup>
          </NumberInput>
          <FieldError v-if="problem" match class="problem">{{
            t(`settings.problem.${problem.code}`, problem)
          }}</FieldError>
        </Field>
        <Button
          type="submit"
          variant="outline"
          class="justify-self-start"
          :disabled="disabled || power === null"
          >{{
            power === null
              ? t("settings.modules.use")
              : t("settings.modules.usePower", {
                  power: power.toLocaleString(locale, { maximumFractionDigits: 3 }),
                })
          }}</Button
        >
      </form>
    </CollapsiblePanel>
  </Collapsible>
</template>
