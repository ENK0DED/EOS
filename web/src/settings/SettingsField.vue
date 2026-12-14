<script setup lang="ts">
import { computed, inject, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Tick02Icon,
  ArrowDown01Icon,
  Add01Icon,
  Delete02Icon,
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
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { deepEqual, getAt, pathText } from "./draft";
import { fieldLabelsDe } from "./fieldlabels";
import WeatherFallbacks from "./WeatherFallbacks.vue";
import {
  check,
  entryFor,
  kindOf,
  resolve,
  template,
  titleOf,
  type Path,
  type Problem,
  type SchemaNode,
} from "./schema";
import { isMasked, isSecretKey } from "./secrets";

defineOptions({ name: "SettingsField" });

const props = withDefaults(
  defineProps<{
    node: SchemaNode;
    path: Path;
    value: unknown;
    base: unknown;
    /** Server errors by path text. */
    errors?: Readonly<Record<string, string>>;
    /** The fields of an object or of every map entry to show, as paths below it. */
    only?: readonly string[];
    /** Choices for a string, or for the items of a list, that the schema does not enumerate. */
    options?: readonly string[];
    label?: string;
    depth?: number;
    /** Render the fields of an object without a group around them. */
    flat?: boolean;
    disabled?: boolean;
  }>(),
  { errors: () => ({}), depth: 0, flat: false, disabled: false },
);
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t, te, locale } = useI18n();

const initialField = inject<string>("initialField", "");
const unset = "\u0000unset";
const key = computed(() => props.path.at(-1) ?? "");
const resolved = computed(() => resolve(props.node));
const kind = computed(() =>
  props.options ? (resolved.value.type === "array" ? "choices" : "enum") : kindOf(resolved.value),
);
const id = computed(() => pathText(props.path) || "config");
const hint = computed(() => {
  const message = `settings.hint.${key.value}`;
  if (te(message)) return t(message);
  return locale.value === "de" ? undefined : resolved.value.description;
});
const changed = computed(() => !deepEqual(props.value, props.base));
const secret = computed(() => isSecretKey(key.value) && kind.value === "string");
const masked = computed(() => secret.value && isMasked(key.value, props.base));

function labelOf(name: string, node: SchemaNode | undefined): string {
  if (te(`settings.field.${name}`)) return t(`settings.field.${name}`);
  const german = locale.value === "de" ? fieldLabelsDe[name] : undefined;
  return german ?? titleOf(name, node);
}
const label = computed(() => props.label ?? labelOf(key.value, resolved.value));

function describe(problem: Problem): string {
  return t(`settings.problem.${problem.code}`, problem);
}
const problem = computed(() => {
  const server = props.errors[pathText(props.path)];
  if (server) return server;
  if (!changed.value || !["boolean", "enum", "integer", "number", "string"].includes(kind.value))
    return null;
  if (secret.value && isMasked(key.value, props.value)) return null;
  const found = check(resolved.value, props.value);
  return found ? describe(found) : null;
});

const update = (next: unknown, at: Path = props.path) => emit("update", at, next);

const choices = computed(() => {
  const values = props.options ?? (resolved.value.enum ?? []).map((item) => String(item));
  return values.map((value) => ({
    value,
    label: te(`settings.option.${value}`) ? t(`settings.option.${value}`) : value,
  }));
});
const selected = computed(() =>
  props.value === null || props.value === undefined ? unset : String(props.value),
);
function choose(next: unknown) {
  if (next === unset || next === null) return update(null);
  const original = resolved.value.enum?.find((item) => String(item) === next);
  update(original ?? next);
}

const step = computed(() => resolved.value.step ?? (resolved.value.type === "integer" ? 1 : 1e-12));
const format = computed(() => ({
  maximumFractionDigits: resolved.value.type === "integer" ? 0 : 12,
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
    if (secret.value && (isMasked(key.value, value) || value === props.base)) secretText.value = "";
  },
);
function typeSecret(text: string) {
  secretText.value = text;
  update(text === "" ? props.base : text);
}

const jsonText = shallowRef("");
const jsonError = shallowRef(false);
watch(
  () => props.value,
  (value) => {
    jsonText.value = value === undefined ? "" : JSON.stringify(value, null, 2);
    jsonError.value = false;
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

const entries = computed(() =>
  props.value !== null && typeof props.value === "object" && !Array.isArray(props.value)
    ? Object.keys(props.value as object)
    : [],
);
const items = computed(() => (Array.isArray(props.value) ? (props.value as unknown[]) : []));
const fields = computed(() => {
  const all = Object.entries(resolved.value.props ?? {}).filter(
    ([, node]) => !resolve(node).readOnly,
  );
  return all.map(([name, node]) => ({ name, node }));
});
const readOnly = computed(() =>
  Object.entries(resolved.value.props ?? {})
    .filter(([, node]) => resolve(node).readOnly)
    .map(([name]) => name),
);
const curated = computed(() =>
  (props.only ?? [])
    .map((sub) => {
      const subPath = sub.split("/");
      let node: SchemaNode | undefined = resolved.value;
      for (const part of subPath) node = node ? resolve(node).props?.[part] : undefined;
      return { sub, subPath, node };
    })
    .filter(
      (entry): entry is { sub: string; subPath: string[]; node: SchemaNode } =>
        entry.node !== undefined,
    ),
);
const rest = computed(() => {
  const covered = new Set(
    curated.value.filter((entry) => entry.subPath.length === 1).map((entry) => entry.sub),
  );
  return fields.value.filter((field) => !covered.has(field.name));
});

const newKey = shallowRef("");
const keyProblem = computed(() => {
  const text = newKey.value.trim();
  if (text === "") return null;
  if (!/^[A-Za-z0-9_.-]+$/.test(text)) return t("settings.entry.invalid");
  if (entries.value.includes(text)) return t("settings.entry.taken");
  return null;
});
function addEntry() {
  const name = newKey.value.trim();
  if (name === "" || keyProblem.value || !resolved.value.map) return;
  const entry = entryFor(resolved.value, name);
  const current = (props.value ?? {}) as Record<string, unknown>;
  update({ ...current, [name]: entry });
  newKey.value = "";
}
function removeEntry(name: string) {
  const { [name]: _removed, ...remaining } = (props.value ?? {}) as Record<string, unknown>;
  update(remaining);
}
function addItem() {
  update([...items.value, resolved.value.items ? template(resolved.value.items) : null]);
}
function removeItem(index: number) {
  update(items.value.filter((_, position) => position !== index));
}
const canAdd = computed(
  () => resolved.value.maxItems === undefined || items.value.length < resolved.value.maxItems,
);
const itemLabel = (index: number) => t("settings.entry.item", { n: index + 1 });
const shown = (value: unknown) =>
  value === null || value === undefined
    ? "–"
    : typeof value === "object"
      ? JSON.stringify(value)
      : String(value);
</script>

<template>
  <div
    class="setting"
    :id="'field-' + id"
    :data-kind="kind"
    :data-changed="changed || undefined"
    :data-depth="depth"
  >
    <!-- Scalars -->
    <Field
      v-if="kind === 'boolean'"
      class="field row"
      :name="id"
      :disabled="disabled"
      :invalid="problem ? true : undefined"
    >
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
      <FieldError v-if="problem" match class="error">{{ problem }}</FieldError>
    </Field>

    <Field
      v-else-if="kind === 'enum' || kind === 'choices'"
      class="field"
      :name="id"
      :disabled="disabled"
      :invalid="problem ? true : undefined"
    >
      <FieldLabel class="label"
        >{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')"
      /></FieldLabel>
      <Select v-if="kind === 'enum'" :value="selected" @value-change="choose">
        <SelectTrigger class="control select"
          ><SelectValue /><HugeiconsIcon
            :icon="ArrowDown01Icon"
            :stroke-width="2"
            aria-hidden="true"
        /></SelectTrigger>
        <SelectContent class="popup">
          <SelectItem v-if="resolved.nullable" :value="unset" class="option"
            >{{ t("settings.unset")
            }}<SelectItemIndicator class="check"
              ><HugeiconsIcon
                :icon="Tick02Icon"
                :stroke-width="2"
                aria-hidden="true" /></SelectItemIndicator
          ></SelectItem>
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
      <Select
        v-else
        multiple
        :value="items.map(String)"
        :placeholder="t('settings.none')"
        @value-change="
          (next: unknown) =>
            update(Array.isArray(next) && next.length > 0 ? next : resolved.nullable ? null : [])
        "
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
      <FieldDescription v-if="hint" class="hint">{{ hint }}</FieldDescription>
      <FieldError v-if="problem" match class="error">{{ problem }}</FieldError>
    </Field>

    <Field
      v-else-if="kind === 'integer' || kind === 'number'"
      class="field"
      :name="id"
      :disabled="disabled"
      :invalid="problem ? true : undefined"
    >
      <FieldLabel class="label"
        >{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')"
      /></FieldLabel>
      <NumberInput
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
      <FieldDescription v-if="hint" class="hint">{{ hint }}</FieldDescription>
      <FieldError v-if="problem" match class="error">{{ problem }}</FieldError>
    </Field>

    <Field
      v-else-if="kind === 'string' && secret"
      class="field"
      :name="id"
      :disabled="disabled"
      :invalid="problem ? true : undefined"
    >
      <FieldLabel class="label"
        ><HugeiconsIcon
          :icon="LockKeyholeIcon"
          :stroke-width="2"
          aria-hidden="true"
          class="lock" />{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')"
      /></FieldLabel>
      <div class="secret">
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
      <FieldDescription class="hint">{{
        masked ? t("settings.secret.kept") : hint
      }}</FieldDescription>
      <FieldError v-if="problem" match class="error">{{ problem }}</FieldError>
    </Field>

    <Field
      v-else-if="kind === 'string'"
      class="field"
      :name="id"
      :disabled="disabled"
      :invalid="problem ? true : undefined"
    >
      <FieldLabel class="label"
        >{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')"
      /></FieldLabel>
      <Input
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
      <FieldDescription v-if="hint" class="hint">{{ hint }}</FieldDescription>
      <FieldError v-if="problem" match class="error">{{ problem }}</FieldError>
    </Field>

    <!-- Objects -->
    <template v-else-if="kind === 'object'">
      <component :is="flat ? 'div' : 'fieldset'" :class="flat ? 'fields' : 'group fields'">
        <legend v-if="!flat" class="legend">
          {{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" />
          <Badge v-if="resolved.unused" variant="secondary">{{ t("settings.unused") }}</Badge>
        </legend>
        <p v-if="!flat && hint && depth > 0" class="hint">
          {{ hint }}
        </p>
        <template v-if="only">
          <SettingsField
            v-for="entry in curated"
            :key="entry.sub"
            :node="entry.node"
            :path="[...path, ...entry.subPath]"
            :value="getAt(value, entry.subPath)"
            :base="getAt(base, entry.subPath)"
            :errors="errors"
            :depth="depth + 1"
            :disabled="disabled"
            @update="(at, next) => emit('update', at, next)"
          />
          <Collapsible
            v-if="rest.length > 0"
            :default-open="
              !!initialField &&
              initialField.startsWith(id + '/') &&
              !curated.some((entry) => initialField === id + '/' + entry.sub)
            "
            class="more"
          >
            <CollapsibleTrigger class="more-trigger"
              ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.more", { n: rest.length })
              }}</CollapsibleTrigger
            >
            <CollapsiblePanel class="fields">
              <SettingsField
                v-for="field in rest"
                :key="field.name"
                :node="field.node"
                :path="[...path, field.name]"
                :value="getAt(value, [field.name])"
                :base="getAt(base, [field.name])"
                :errors="errors"
                :depth="depth + 1"
                :disabled="disabled"
                @update="(at, next) => emit('update', at, next)"
              />
            </CollapsiblePanel>
          </Collapsible>
        </template>
        <template v-else>
          <template v-for="field in fields" :key="field.name">
            <Collapsible
              v-if="depth > 0 && ['object', 'map'].includes(kindOf(field.node))"
              class="more"
            >
              <CollapsibleTrigger class="more-trigger"
                ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true" />{{
                  labelOf(field.name, resolve(field.node))
                }}<span
                  v-if="!deepEqual(getAt(value, [field.name]), getAt(base, [field.name]))"
                  class="dot"
              /></CollapsibleTrigger>
              <CollapsiblePanel>
                <SettingsField
                  :node="field.node"
                  :path="[...path, field.name]"
                  :value="getAt(value, [field.name])"
                  :base="getAt(base, [field.name])"
                  :errors="errors"
                  :depth="depth + 1"
                  :disabled="disabled"
                  flat
                  @update="(at, next) => emit('update', at, next)"
                />
              </CollapsiblePanel>
            </Collapsible>
            <SettingsField
              v-else
              :node="field.node"
              :path="[...path, field.name]"
              :value="getAt(value, [field.name])"
              :base="getAt(base, [field.name])"
              :errors="errors"
              :depth="depth + 1"
              :disabled="disabled"
              @update="(at, next) => emit('update', at, next)"
            />
          </template>
          <dl v-if="readOnly.length > 0" class="computed">
            <template v-for="name in readOnly" :key="name">
              <dt>{{ labelOf(name, resolved.props?.[name]) }}</dt>
              <dd>{{ shown(getAt(value, [name])) }}</dd>
            </template>
          </dl>
        </template>
        <p v-if="errors[pathText(path)]" class="error" role="alert">{{ errors[pathText(path)] }}</p>
      </component>
    </template>

    <!-- Maps keyed by id -->
    <fieldset v-else-if="kind === 'map'" class="group">
      <legend class="legend">
        {{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" />
      </legend>
      <p v-if="hint" class="hint">{{ hint }}</p>
      <p v-if="entries.length === 0" class="empty">{{ t("settings.entry.none") }}</p>
      <div v-for="name in entries" :key="name" class="entry">
        <div class="entry-head">
          <h4>{{ name }}</h4>
          <Button
            variant="ghost"
            size="sm"
            :disabled="disabled"
            :aria-label="t('settings.entry.remove', { name })"
            @click="removeEntry(name)"
            ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.entry.removeShort")
            }}</Button
          >
        </div>
        <SettingsField
          v-if="resolved.map"
          :node="resolved.map"
          :path="[...path, name]"
          :value="getAt(value, [name])"
          :base="getAt(base, [name])"
          :errors="errors"
          :only="only"
          :depth="depth + 1"
          :disabled="disabled"
          flat
          @update="(at, next) => emit('update', at, next)"
        />
      </div>
      <form class="add" @submit.prevent="addEntry">
        <Field class="field grow" :invalid="keyProblem ? true : undefined">
          <FieldLabel class="label">{{ t("settings.entry.id") }}</FieldLabel>
          <Input
            class="control"
            :value="newKey"
            autocomplete="off"
            spellcheck="false"
            @value-change="(next: string) => (newKey = next)"
          />
          <FieldError v-if="keyProblem" match class="error">{{ keyProblem }}</FieldError>
        </Field>
        <Button
          type="submit"
          variant="outline"
          :disabled="disabled || !newKey.trim() || !!keyProblem"
          ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.entry.add")
          }}</Button
        >
      </form>
      <p v-if="errors[pathText(path)]" class="error" role="alert">{{ errors[pathText(path)] }}</p>
    </fieldset>

    <!-- Lists -->
    <fieldset v-else-if="kind === 'list'" class="group">
      <legend class="legend">
        {{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" />
      </legend>
      <p v-if="hint" class="hint">{{ hint }}</p>
      <WeatherFallbacks
        v-if="id === 'prediction/weather_fallback_providers'"
        :providers="items.map(String)"
        :options="resolved.items?.enum?.map(String) ?? []"
        :disabled="disabled"
        @update="update"
      />
      <template v-else>
        <p v-if="items.length === 0" class="empty">{{ t("settings.entry.empty") }}</p>
        <div
          v-for="(item, index) in items"
          :key="index"
          :class="resolved.items && kindOf(resolved.items) === 'object' ? 'entry' : 'item'"
        >
          <div v-if="resolved.items && kindOf(resolved.items) === 'object'" class="entry-head">
            <h4>{{ itemLabel(index) }}</h4>
            <Button variant="ghost" size="sm" :disabled="disabled" @click="removeItem(index)"
              ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.entry.removeShort")
              }}</Button
            >
          </div>
          <SettingsField
            v-if="resolved.items"
            :node="resolved.items"
            :path="[...path, String(index)]"
            :value="item"
            :base="getAt(base, [String(index)])"
            :errors="errors"
            :only="only"
            :label="itemLabel(index)"
            :depth="depth + 1"
            :disabled="disabled"
            flat
            @update="(at, next) => emit('update', at, next)"
          />
          <Button
            v-if="!resolved.items || kindOf(resolved.items) !== 'object'"
            variant="ghost"
            size="icon"
            :disabled="disabled"
            :aria-label="t('settings.entry.removeItem', { n: index + 1 })"
            @click="removeItem(index)"
            ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
          /></Button>
        </div>
        <Button v-if="canAdd" variant="outline" size="sm" :disabled="disabled" @click="addItem"
          ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.entry.addItem")
          }}</Button
        >
      </template>
      <p v-if="errors[pathText(path)]" class="error" role="alert">{{ errors[pathText(path)] }}</p>
    </fieldset>

    <!-- Anything else as JSON -->
    <Field
      v-else
      class="field"
      :name="id"
      :disabled="disabled"
      :invalid="jsonError || problem ? true : undefined"
    >
      <FieldLabel class="label"
        >{{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')"
      /></FieldLabel>
      <Textarea
        class="control code"
        :value="jsonText"
        rows="3"
        spellcheck="false"
        @value-change="(next: string) => (jsonText = next)"
        @blur="commitJson"
      />
      <FieldDescription class="hint">{{ hint ?? t("settings.json") }}</FieldDescription>
      <FieldError v-if="jsonError" match class="error">{{ t("settings.problem.json") }}</FieldError>
      <FieldError v-else-if="problem" match class="error">{{ problem }}</FieldError>
    </Field>
  </div>
</template>

<style scoped>
.setting {
  min-width: 0;
}
.fields {
  display: grid;
  gap: 18px;
  min-width: 0;
}
.group {
  border: 0;
  margin: 0;
  padding: 0;
  min-width: 0;
  display: grid;
  gap: 14px;
}
.setting[data-depth="0"] > .group,
.setting[data-depth="1"] > .group {
  gap: 18px;
}
.legend {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 15px;
  font-weight: 670;
  margin-bottom: 4px;
  padding: 0;
}
.field {
  display: grid;
  gap: 6px;
  min-width: 0;
}
.row {
  grid-template-columns: 1fr auto;
  align-items: center;
  column-gap: 16px;
}
.row .error {
  grid-column: 1 / -1;
}
.grow {
  min-width: 0;
  flex: 1;
}
.label {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  overflow-wrap: anywhere;
}
.lock {
  width: 14px;
  height: 14px;
  color: var(--quiet);
}
.hint {
  color: var(--quiet);
  font-size: 13px;
  line-height: 1.4;
  overflow-wrap: anywhere;
}
.error {
  color: var(--danger, #c2272d);
  font-size: 13px;
  font-weight: 560;
}
:global(.dark) .error {
  color: #ff8f8f;
}
.dot {
  display: inline-block;
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--sun);
}
.control {
  display: flex;
  align-items: center;
  width: 100%;
  min-height: 40px;
  border: 1px solid var(--border);
  border-radius: 11px;
  background: var(--card);
  color: var(--foreground);
  padding: 0 12px;
  font: inherit;
  font-size: 15px;
}
.control:focus-within,
.control:focus-visible {
  outline: 2px solid var(--ring);
  outline-offset: 1px;
}
.control :deep(input) {
  flex: 1;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
input.control {
  height: 40px;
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
[aria-invalid="true"].control,
.field[data-invalid] .control {
  border-color: var(--danger, #c2272d);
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
.setting :deep(.switch) {
  position: relative;
  flex: none;
  width: 44px;
  height: 26px;
  border-radius: 13px;
  background: var(--border);
  transition: background 0.15s;
}
.setting :deep(.switch[data-checked]) {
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
.entry {
  border: 1px solid var(--border);
  border-radius: 16px;
  padding: 16px;
  display: grid;
  gap: 14px;
  background: color-mix(in srgb, var(--muted) 45%, var(--card));
  min-width: 0;
}
.entry-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.entry-head h4 {
  font-weight: 650;
  font-size: 15px;
  overflow-wrap: anywhere;
}
.item {
  display: grid;
  grid-template-columns: 1fr auto;
  align-items: end;
  gap: 8px;
}
.add {
  display: flex;
  align-items: flex-end;
  gap: 8px;
  flex-wrap: wrap;
}
.add .grow {
  flex: 1 1 180px;
}
.empty {
  color: var(--quiet);
  font-size: 14px;
}
.more {
  min-width: 0;
}
.more-trigger {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  color: var(--primary);
  padding: 4px 0;
}
.more-trigger svg {
  width: 16px;
  transition: transform 0.15s;
}
.more-trigger[data-open] svg {
  transform: rotate(180deg);
}
.more :deep([data-slot="collapsible-panel"]) {
  padding: 12px 0 0 12px;
  border-left: 2px solid var(--border);
  margin-top: 8px;
}
.more > .fields {
  padding-top: 12px;
}
.computed {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 4px 12px;
  font-size: 13px;
  color: var(--quiet);
}
.computed dd {
  overflow-wrap: anywhere;
  color: var(--foreground);
}
@media (prefers-reduced-motion: reduce) {
  .switch,
  .thumb,
  .more-trigger svg {
    transition: none;
  }
}
</style>
