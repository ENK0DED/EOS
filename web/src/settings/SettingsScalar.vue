<script setup lang="ts">
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Tick02Icon,
  ArrowDown01Icon,
  ViewIcon,
  ViewOffSlashIcon,
  LockKeyholeIcon,
} from "@hugeicons/core-free-icons";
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
import {
  Select,
  SelectContent,
  SelectItem,
  SelectItemIndicator,
  SelectTrigger,
  SelectValue,
} from "@ui-sdk/vue/select";

import { Button } from "@/components/ui/button";
import { deepEqual } from "./draft";
import { isMasked, isSecretKey } from "./secrets";
import { check, type SchemaNode, type FieldKind, type Problem } from "./schema";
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
}>();
const emit = defineEmits<{ update: [value: unknown] }>();
const update = (value: unknown) => emit("update", value);
const { t, te, locale } = useI18n();
const unset = "\u0000unset";
const secret = computed(() => isSecretKey(props.name) && props.kind === "string");
const masked = computed(() => secret.value && isMasked(props.name, props.base));

function describe(problem: Problem): string {
  return t(`settings.problem.${problem.code}`, problem);
}
const problem = computed(() => {
  const server = props.error;
  if (server) return server;
  if (!props.changed || !["boolean", "enum", "integer", "number", "string"].includes(props.kind))
    return null;
  if (secret.value && isMasked(props.name, props.value)) return null;
  const found = check(props.resolved, props.value);
  return found ? describe(found) : null;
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

const secretText = shallowRef("");
watch(
  () => props.value,
  (value) => {
    if (secret.value && (isMasked(props.name, value) || value === props.base))
      secretText.value = "";
  },
);
function typeSecret(text: string) {
  secretText.value = text;
  update(text === "" ? props.base : text);
}

const jsonText = shallowRef("");
const jsonError = shallowRef(false);
watch(
  () => [props.value, props.kind] as const,
  ([value]) => {
    jsonError.value = false;
    if (props.kind !== "json") return;
    jsonText.value = value === undefined ? "" : JSON.stringify(value, null, 2);
  },
  { immediate: true },
);
function commitJson() {
  const text = jsonText.value.trim();
  try {
    const next: unknown = text === "" ? null : JSON.parse(text);
    jsonError.value = false;
    if (!deepEqual(next, props.value)) update(next);
  } catch {
    jsonError.value = true;
  }
}
</script>
<template>
  <Field
    :key="kind"
    class="field"
    :class="{ row: kind === 'boolean' }"
    :name="id"
    :disabled="disabled"
    :invalid="jsonError || problem ? true : undefined"
  >
    <template v-if="kind === 'boolean'">
      <div class="grow">
        <FieldLabel class="label"
          >{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')"
        /></FieldLabel>
        <FieldDescription v-if="hint" class="hint">{{ hint }}</FieldDescription>
      </div>
      <Switch
        class="switch"
        :checked="value === true"
        @checked-change="(next: boolean) => update(next)"
        ><SwitchThumb class="thumb"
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
        />{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" />
      </FieldLabel>
      <Select
        v-if="kind === 'enum' || kind === 'choices'"
        :multiple="kind === 'choices'"
        :value="kind === 'choices' ? items.map(String) : selected"
        :placeholder="kind === 'choices' ? t('settings.none') : undefined"
        @value-change="choose"
      >
        <SelectTrigger class="control select"
          ><SelectValue /><HugeiconsIcon
            :icon="ArrowDown01Icon"
            :stroke-width="2"
            aria-hidden="true"
        /></SelectTrigger>
        <SelectContent class="popup">
          <SelectItem
            v-for="choice in choices"
            :key="choice.value"
            :value="choice.value"
            class="option"
            >{{ choice.label
            }}<SelectItemIndicator class="check"
              ><HugeiconsIcon
                :icon="Tick02Icon"
                :stroke-width="2"
                aria-hidden="true" /></SelectItemIndicator
          ></SelectItem>
        </SelectContent>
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
            <PasswordInputToggle
              v-slot="{ state }"
              class="icon"
              :aria-label="t('settings.secret.show')"
            >
              <HugeiconsIcon
                :icon="state.visible ? ViewOffSlashIcon : ViewIcon"
                :stroke-width="2"
                aria-hidden="true"
              />
            </PasswordInputToggle>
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
        @value-change="(next: string) => (jsonText = next)"
        @blur="commitJson"
      />

      <FieldDescription v-if="hint || secret || kind === 'json'" class="hint">{{
        masked ? t("settings.secret.kept") : (hint ?? t("settings.json"))
      }}</FieldDescription>
    </template>
    <FieldError v-if="jsonError" match class="error">{{ t("settings.problem.json") }}</FieldError>
    <FieldError v-else-if="problem" match class="error">{{ problem }}</FieldError>
  </Field>
</template>
<style scoped>
.row {
  grid-template-columns: 1fr auto;
  align-items: center;
  column-gap: 16px;
}
.row .error {
  grid-column: 1 / -1;
}
.lock {
  width: 14px;
  height: 14px;
  color: var(--quiet);
}
textarea.control {
  padding: 9px 12px;
  min-height: 72px;
  resize: vertical;
}
.code {
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
  font-size: 13px;
}
.select {
  justify-content: space-between;
  gap: 8px;
  text-align: left;
}
.select svg {
  width: 16px;
  color: var(--quiet);
  flex: none;
}
.popup {
  z-index: 50;
  min-width: var(--anchor-width);
  max-height: min(320px, var(--available-height, 320px));
  overflow-y: auto;
  background: var(--card);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: 0 8px 28px #0e1b3426;
  padding: 4px;
  color: var(--foreground);
}
.option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 8px 10px;
  border-radius: 8px;
  font-size: 14px;
  cursor: default;
}
.option[data-highlighted] {
  background: var(--muted);
}
.check {
  display: inline-flex;
  color: var(--primary);
}
.check svg {
  width: 16px;
}
.field :deep(.switch) {
  position: relative;
  flex: none;
  width: 44px;
  height: 26px;
  border-radius: 13px;
  background: var(--border);
  transition: background 0.15s;
}
.field :deep(.switch[data-checked]) {
  background: var(--primary);
}
.thumb {
  position: absolute;
  top: 3px;
  left: 3px;
  width: 20px;
  height: 20px;
  border-radius: 50%;
  background: var(--card);
  box-shadow: 0 1px 3px #0003;
  transition: transform 0.15s;
}
.thumb[data-checked] {
  transform: translateX(18px);
}
.secret {
  display: flex;
  gap: 8px;
  align-items: center;
}
.secret > :first-child {
  flex: 1;
  min-width: 0;
}
.icon {
  display: grid;
  place-items: center;
  color: var(--quiet);
  width: 28px;
  height: 28px;
}
.icon svg {
  width: 17px;
}

@media (prefers-reduced-motion: reduce) {
  .switch,
  .thumb {
    transition: none;
  }
}
</style>
