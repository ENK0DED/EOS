<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import CheckBox from "@/components/CheckBox.vue";
import type { RunProblem } from "./run";
import type { RunTargets } from "./model";
defineProps<{ item: RunTargets["batteries"][number]; name: string; problem?: RunProblem }>();
const enabled = defineModel<boolean>("enabled", { required: true });
const value = defineModel<string>("value", { required: true });
const { t } = useI18n();
</script>
<template>
  <div class="override">
    <label class="choice">
      <CheckBox v-model:checked="enabled" />
      {{ t("devices.run.socFor", { name }) }}
    </label>
    <Field v-if="enabled" :invalid="problem ? true : undefined">
      <FieldLabel class="sr-only">{{ t("devices.run.socFor", { name }) }}</FieldLabel>
      <div class="control unit">
        <Input
          v-model="value"
          class="bare"
          inputmode="decimal"
          autocomplete="off"
          placeholder=" "
        />
        <span aria-hidden="true">%</span>
      </div>
      <FieldDescription>{{
        t("devices.run.socRange", { min: item.min, max: item.max })
      }}</FieldDescription>
      <FieldError v-if="problem" match>{{ t(`devices.run.problem.${problem.code}`) }}</FieldError>
    </Field>
  </div>
</template>
<style scoped>
.unit {
  max-width: 160px;
}
</style>
