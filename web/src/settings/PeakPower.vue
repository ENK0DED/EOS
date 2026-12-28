<script setup lang="ts">
/** Work out the peak power of a panel surface from the number and power of its modules. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import { Button } from "@/components/ui/button";
import { modulesPower } from "./modules";

defineProps<{ disabled?: boolean }>();
const emit = defineEmits<{ update: [kilowatts: number] }>();
const { t, locale } = useI18n();
const open = shallowRef(false);
const count = shallowRef<number | null>(null);
const watts = shallowRef<number | null>(null);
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
      <form class="grid items-end gap-3 pt-3 sm:grid-cols-2" @submit.prevent="use">
        <Field class="field" :disabled="disabled">
          <FieldLabel class="label">{{ t("settings.modules.count") }}</FieldLabel>
          <NumberInput
            :value="count"
            :min="1"
            :step="1"
            :locale="locale"
            @value-change="(next: number | null) => (count = next)"
          >
            <NumberInputGroup class="control"><NumberInputControl /></NumberInputGroup>
          </NumberInput>
        </Field>
        <Field class="field" :disabled="disabled">
          <FieldLabel class="label">{{ t("settings.modules.watts") }}</FieldLabel>
          <NumberInput
            :value="watts"
            :min="1"
            :max="2000"
            :step="1"
            :locale="locale"
            @value-change="(next: number | null) => (watts = next)"
          >
            <NumberInputGroup class="control"><NumberInputControl /></NumberInputGroup>
          </NumberInput>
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
