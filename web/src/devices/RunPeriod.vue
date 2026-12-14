<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import type { RunProblem } from "./run";
defineProps<{ label: string; problem?: RunProblem; endHint?: string }>();
const enabled = defineModel<boolean>("enabled", { required: true });
const start = defineModel<string>("start", { required: true });
const end = defineModel<string>("end", { required: true });
const emit = defineEmits<{ clear: [] }>();
const { t } = useI18n();
</script>
<template>
  <div class="override">
    <label class="choice">
      <Switch v-model:checked="enabled" @checked-change="emit('clear')"><SwitchThumb /></Switch>
      {{ label }}
    </label>
    <template v-if="enabled">
      <div class="fields">
        <Field :invalid="problem ? true : undefined">
          <FieldLabel>{{ t("devices.run.from") }}</FieldLabel>
          <Input v-model="start" type="datetime-local" @value-change="emit('clear')" />
        </Field>
        <Field :invalid="problem ? true : undefined">
          <FieldLabel>{{ t("devices.run.until") }}</FieldLabel>
          <Input v-model="end" type="datetime-local" @value-change="emit('clear')" />
          <FieldDescription v-if="endHint">{{ endHint }}</FieldDescription>
          <FieldError v-if="problem">{{ t(`devices.run.problem.${problem.code}`) }}</FieldError>
        </Field>
        <slot name="fields" />
      </div>
      <slot />
    </template>
  </div>
</template>
