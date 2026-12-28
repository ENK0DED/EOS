<script setup lang="ts">
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ViewIcon, ViewOffSlashIcon, LockKeyholeIcon } from "@hugeicons/core-free-icons";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Textarea } from "@ui-sdk/vue/textarea";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import { NumberInput, NumberInputControl, NumberInputGroup } from "@ui-sdk/vue/number-input";
import {
  PasswordInput,
  PasswordInputControl,
  PasswordInputToggle,
} from "@ui-sdk/vue/password-input";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { deepEqual } from "./draft";
import { isMasked, isSecretKey } from "./secrets";
import { type SchemaNode, type FieldKind } from "./schema";
const props = defineProps<{
  id: string;
  name: string;
  kind: FieldKind | "choices";
  resolved: SchemaNode;
  value: unknown;
  base: unknown;
  disabled: boolean;
  options?: readonly string[];
  changed: boolean;
  label: string;
  hint?: string;
  error?: string;
  invalidJson?: string;
}>();
const emit = defineEmits<{ update: [value: unknown]; jsonDraft: [text?: string] }>();
const update = (value: unknown) => emit("update", value);
const { t, te, locale } = useI18n();
const unset = "\u0000unset";
const secret = computed(() => isSecretKey(props.name) && props.kind === "string");
const masked = computed(() => secret.value && isMasked(props.name, props.base));

const description = computed(() => {
  if (masked.value) return t(`settings.secret.${props.changed ? "pending" : "kept"}`);
  return props.hint ?? (props.kind === "json" ? t("settings.json") : undefined);
});

const items = computed(() => (Array.isArray(props.value) ? (props.value as unknown[]) : []));
const choices = computed(() => {
  const values = props.options ?? (props.resolved.enum ?? []).map((item) => String(item));
  const options = values.map((value) => ({
    value,
    label: te(`settings.option.${value}`) ? t(`settings.option.${value}`) : value,
  }));
  if (props.kind === "enum" && props.resolved.nullable)
    options.unshift({ value: unset, label: t("settings.unset") });
  return options;
});
const selected = computed(() =>
  props.value === null || props.value === undefined ? unset : String(props.value),
);
function choose(next: unknown) {
  if (props.kind === "choices")
    return update(
      Array.isArray(next) && next.length > 0 ? next : props.resolved.nullable ? null : [],
    );
  if (next === unset || next === null) return update(null);
  const original = props.resolved.enum?.find((item) => String(item) === next);
  update(original ?? next);
}

const step = computed(() => props.resolved.step ?? (props.resolved.type === "integer" ? 1 : 1e-12));
const format = computed(() => ({
  maximumFractionDigits: props.resolved.type === "integer" ? 0 : 12,
  useGrouping: false,
}));
// Snapping to the step leaves float noise: a value that differs only by it stays the stored one.
function updateNumber(next: number | null) {
  const stored = props.base;
  const near =
    typeof stored === "number" &&
    next !== null &&
    Math.abs(next - stored) <= 1e-9 * Math.max(1, Math.abs(stored));
  update(near ? stored : next);
}

/** The replacement that waits for Apply, also after a visit to another page. */
const secretText = computed(() =>
  typeof props.value === "string" &&
  props.value !== props.base &&
  !isMasked(props.name, props.value)
    ? props.value
    : "",
);
const typeSecret = (text: string) => update(text === "" ? props.base : text);

// Keep the caret stable while typing valid JSON. Only format it on blur.
const editing = shallowRef<string>();
const jsonError = computed(() => props.invalidJson !== undefined);
const jsonText = computed(
  () =>
    editing.value ??
    props.invalidJson ??
    (props.value === undefined ? "" : JSON.stringify(props.value, null, 2)),
);
function editJson(text: string) {
  editing.value = text;
  let next: unknown;
  try {
    next = text.trim() === "" ? null : JSON.parse(text);
  } catch {
    emit("jsonDraft", text);
    return;
  }
  emit("jsonDraft");
  if (!deepEqual(next, props.value)) update(next);
}
</script>
<template>
  <Field
    :key="kind"
    class="field"
    :class="{ row: kind === 'boolean' }"
    :name="id"
    :disabled="disabled"
    :invalid="jsonError || error ? true : undefined"
  >
    <template v-if="kind === 'boolean'">
      <div class="grow">
        <FieldLabel class="label"
          >{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" /><Badge
            v-if="resolved.unused"
            variant="secondary"
            >{{ t("settings.unused") }}</Badge
          ></FieldLabel
        >
        <FieldDescription v-if="hint" class="hint">{{ hint }}</FieldDescription>
      </div>
      <Switch :checked="value === true" @checked-change="(next: boolean) => update(next)"
        ><SwitchThumb
      /></Switch>
    </template>
    <template v-else>
      <FieldLabel class="label">
        <HugeiconsIcon
          v-if="secret"
          :icon="LockKeyholeIcon"
          :stroke-width="2"
          aria-hidden="true"
          class="lock"
        />{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" /><Badge
          v-if="resolved.unused"
          variant="secondary"
          >{{ t("settings.unused") }}</Badge
        >
      </FieldLabel>
      <Select
        v-if="kind === 'enum' || kind === 'choices'"
        :multiple="kind === 'choices'"
        :value="kind === 'choices' ? items.map(String) : selected"
        :placeholder="kind === 'choices' ? t('settings.none') : undefined"
        @value-change="choose"
      >
        <SelectOptions :options="choices" />
      </Select>
      <NumberInput
        v-else-if="kind === 'integer' || kind === 'number'"
        :value="typeof value === 'number' ? value : null"
        :min="resolved.min"
        :max="resolved.max"
        :step="step"
        :format="format"
        :locale="locale"
        @value-change="updateNumber"
      >
        <NumberInputGroup class="control">
          <NumberInputControl :placeholder="resolved.nullable ? t('settings.unset') : undefined" />
        </NumberInputGroup>
      </NumberInput>
      <div v-else-if="secret" class="secret">
        <PasswordInput :value="secretText" @value-change="typeSecret">
          <div class="control">
            <PasswordInputControl
              autocomplete="off"
              :placeholder="masked ? t('settings.secret.stored') : t('settings.secret.empty')"
            />
            <PasswordInputToggle :aria-label="t('settings.secret.show')"
              ><template #render="{ props: toggle, state }"
                ><Button v-bind="toggle" size="icon-sm" variant="ghost">
                  <HugeiconsIcon
                    :icon="state.visible ? ViewOffSlashIcon : ViewIcon"
                    :stroke-width="2"
                    aria-hidden="true"
                  /> </Button></template
            ></PasswordInputToggle>
          </div>
        </PasswordInput>
        <Button
          v-if="masked && value !== null && value !== ''"
          variant="ghost"
          size="sm"
          :disabled="disabled"
          @click="update(resolved.nullable ? null : '')"
          >{{ t("settings.secret.remove") }}</Button
        >
      </div>
      <Input
        v-else-if="kind === 'string'"
        class="control"
        :value="typeof value === 'string' ? value : ''"
        :placeholder="
          resolved.format === 'date-time'
            ? t('settings.dateTime')
            : resolved.nullable
              ? t('settings.unset')
              : undefined
        "
        @value-change="(next: string) => update(next === '' && resolved.nullable ? null : next)"
      />
      <Textarea
        v-else
        class="control code"
        :value="jsonText"
        rows="3"
        spellcheck="false"
        @value-change="editJson"
        @blur="editing = undefined"
      />

      <FieldDescription v-if="description" class="hint">{{ description }}</FieldDescription>
    </template>
    <FieldError v-if="jsonError" match class="problem">{{ t("settings.problem.json") }}</FieldError>
    <FieldError v-else-if="error" match class="problem">{{ error }}</FieldError>
  </Field>
</template>
<style scoped>
.row {
  grid-template-columns: 1fr auto;
  align-items: center;
  column-gap: 16px;
}
.row .problem {
  grid-column: 1 / -1;
}
.lock {
  width: 14px;
  height: 14px;
  color: var(--quiet);
}
.secret {
  display: flex;
  min-width: 0;
  gap: 8px;
  align-items: center;
}
.secret > :first-child {
  flex: 1;
  min-width: 0;
}
</style>
