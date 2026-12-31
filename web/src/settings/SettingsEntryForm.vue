<script setup lang="ts">
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon } from "@hugeicons/core-free-icons";
import { Field, FieldLabel, FieldError } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Button } from "@/components/ui/button";

const props = defineProps<{
  entries: readonly string[];
  /** The names are ids of devices, which become part of data keys. */
  ids?: boolean;
  disabled: boolean;
  /** What the name is, for entries that are no devices. */
  label?: string;
}>();
const emit = defineEmits<{ add: [name: string] }>();
const { t } = useI18n();
const newKey = shallowRef("");
const keyProblem = computed(() => {
  const text = newKey.value.trim();
  if (text === "") return null;
  if (props.ids && !/^[A-Za-z0-9_-]+$/.test(text)) return t("settings.entry.invalidId");
  if (!/^[A-Za-z0-9_./-]+$/.test(text)) return t("settings.entry.invalid");
  if (props.entries.includes(text)) return t("settings.entry.taken");
  return null;
});
function addEntry() {
  const name = newKey.value.trim();
  if (props.disabled || !name || keyProblem.value) return;
  emit("add", name);
  newKey.value = "";
}
</script>
<template>
  <form class="add" @submit.prevent="addEntry">
    <Field class="field grow" :disabled="disabled" :invalid="keyProblem ? true : undefined">
      <FieldLabel>{{ label ?? t("settings.entry.id") }}</FieldLabel>
      <Input
        class="control"
        placeholder=" "
        :value="newKey"
        autocomplete="off"
        spellcheck="false"
        @value-change="(next: string) => (newKey = next)"
      />
      <FieldError v-if="keyProblem" match class="problem">{{ keyProblem }}</FieldError>
    </Field>
    <!-- At the height of the input, also when an error appears below it. -->
    <Button
      type="submit"
      variant="secondary"
      class="mt-2"
      :disabled="disabled || !newKey.trim() || !!keyProblem"
      ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
        t("settings.entry.add")
      }}</Button
    >
  </form>
</template>
<style scoped>
.add {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  flex-wrap: wrap;
}
.add .grow {
  flex: 1 1 200px;
}
</style>
