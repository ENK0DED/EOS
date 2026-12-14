<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import type { RunProblem } from "./run";
import type { RunTargets } from "./model";
defineProps<{ item: RunTargets["batteries"][number]; name: string; problem?: RunProblem }>();
const enabled = defineModel<boolean>("enabled", { required: true });
const value = defineModel<string>("value", { required: true });
const emit = defineEmits<{ clear: [] }>();
const { t } = useI18n();
</script>
<template>
  <div class="override">
    <label class="choice">
      <Switch v-model:checked="enabled" @checked-change="emit('clear')">
        <SwitchThumb />
      </Switch>
      {{ t("devices.run.socFor", { name }) }}
    </label>
    <Field v-if="enabled" :invalid="problem ? true : undefined">
      <FieldLabel class="sr-only">{{ t("devices.run.socFor", { name }) }}</FieldLabel>
      <div class="unit">
        <Input
          v-model="value"
          inputmode="decimal"
          autocomplete="off"
          @value-change="emit('clear')"
        />
        <span aria-hidden="true">%</span>
      </div>
      <FieldDescription>{{
        t("devices.run.socRange", { min: item.min, max: item.max })
      }}</FieldDescription>
      <FieldError v-if="problem">{{ t(`devices.run.problem.${problem.code}`) }}</FieldError>
    </Field>
  </div>
</template>
<style scoped>
.unit {
  display: flex;
  align-items: center;
  gap: 8px;
  max-width: 160px;
}
</style>
