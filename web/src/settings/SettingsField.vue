<script setup lang="ts">
import { computed, inject, provide, shallowRef, watch, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { Badge } from "@/components/ui/badge";
import { jsonDraftKey } from "./editor";
import { deepEqual, getAt, pathText, setAt, touches } from "./draft";
import { useFieldLabels } from "./labels";
import {
  check,
  isBlankEntry,
  problemsOf,
  schema,
  kindOf,
  resolve,
  type SchemaNode,
  type Path,
  type ChildField,
} from "./schema";
import SettingsScalar from "./SettingsScalar.vue";
import SettingsObject from "./SettingsObject.vue";
import SettingsCollection from "./SettingsCollection.vue";
import PeakPower from "./PeakPower.vue";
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
    missingRequired?: boolean;
  }>(),
  { errors: () => ({}), depth: 0, flat: false, disabled: false },
);
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t, te, locale } = useI18n();

const key = computed(() => props.path.at(-1) ?? "");
const resolved = computed(() => resolve(props.node));
const kind = computed(() =>
  props.options ? (resolved.value.type === "array" ? "choices" : "enum") : kindOf(resolved.value),
);
const id = computed(() => pathText(props.path) || "config");
const hint = computed(() => {
  for (const name of [props.path.join("_"), key.value])
    if (te(`settings.hint.${name}`)) return t(`settings.hint.${name}`);
  return locale.value === "de" ? undefined : resolved.value.description;
});
const jsonDrafts = inject(jsonDraftKey, null);
const invalid = computed(() => jsonDrafts?.entries().some((field) => touches(field, props.path)));
const changed = computed(() => invalid.value || !deepEqual(props.value, props.base));
const error = computed(() => {
  const server = props.errors[id.value];
  if (server) return server;
  if (props.missingRequired) return t("settings.problem.required");
  if (!changed.value) return;
  const problem =
    kind.value === "json" || kind.value === "choices"
      ? problemsOf(resolved.value, props.value, props.path)[0]?.problem
      : check(resolved.value, props.value, schema, key.value);
  return problem ? t(`settings.problem.${problem.code}`, problem) : undefined;
});
const labelOf = useFieldLabels();
const solarProvider = inject<Ref<unknown> | null>("solarProvider", null);
/** PVLib computes the power from the module model instead. */
const fromModules = computed(
  () =>
    /^pvforecast\/planes\/\d+\/peakpower$/.test(id.value) &&
    solarProvider?.value !== "PVForecastPVLib",
);
const label = computed(() => props.label ?? labelOf(key.value, resolved.value));

function child(field: ChildField) {
  return {
    node: field.node,
    missingRequired:
      changed.value &&
      props.value != null &&
      field.subPath.length === 1 &&
      (isBlankEntry(resolved.value, getAt(props.value, field.subPath)) ||
        (resolved.value.required?.includes(field.subPath[0]!) &&
          !Object.hasOwn(props.value, field.subPath[0]!))),
    path: [...props.path, ...field.subPath],
    value: getAt(props.value, field.subPath),
    base: getAt(props.base, field.subPath),
    errors: props.errors,
    only: kind.value === "object" ? undefined : props.only,
    depth: props.depth + 1,
    disabled: props.disabled,
    flat: field.flat,
    label: field.label,
  };
}

/** Counts the times the entries of a list changed place or content other than by an edit here. */
const entriesChanged = inject<Ref<number> | null>("entriesChanged", null);
let edited: unknown;
const replaced = shallowRef(0);
if (kind.value === "list") {
  provide("entriesChanged", replaced);
  watch(
    () => props.value,
    (next, previous) => {
      if (!deepEqual(next, previous) && !deepEqual(next, edited)) replaced.value += 1;
      edited = undefined;
    },
  );
}
function update(at: Path, next: unknown) {
  const own = at.length > props.path.length;
  // Entries are known by their place only. A new one at the end leaves the others alone.
  const appended =
    Array.isArray(next) && Array.isArray(props.value) && next.length > props.value.length;
  if (own) edited = setAt(edited ?? props.value, at.slice(props.path.length), next);
  else if (appended) edited = next;
  emit("update", at, next);
}
</script>
<template>
  <div
    class="setting"
    :id="'field-' + id"
    :data-kind="kind"
    :data-changed="changed || undefined"
    :data-depth="depth"
  >
    <component
      v-if="kind === 'object' || kind === 'list' || kind === 'map'"
      :is="kind === 'object' && flat ? 'div' : 'fieldset'"
      :class="kind === 'object' ? (flat ? 'fields' : 'group fields') : 'group'"
    >
      <legend v-if="kind !== 'object' || !flat" class="legend">
        {{ label }}<span v-if="changed" class="dot" :title="t('settings.changed')" />
        <Badge v-if="kind === 'object' && resolved.unused" variant="secondary">{{
          t("settings.unused")
        }}</Badge>
      </legend>
      <p v-if="hint && (kind !== 'object' || (!flat && depth > 0))" class="hint">{{ hint }}</p>
      <SettingsObject
        v-if="kind === 'object'"
        :id="id"
        :node="resolved"
        :value="value"
        :base="base"
        :only="only"
        :depth="depth"
        :label-of="labelOf"
        v-slot="field"
      >
        <SettingsField v-bind="child(field)" @update="update" />
      </SettingsObject>
      <SettingsCollection
        v-else
        :id="id"
        :kind="kind"
        :resolved="resolved"
        :value="value"
        :disabled="disabled || !!invalid"
        @update="(next) => update(path, next)"
        v-slot="field"
      >
        <SettingsField v-bind="child(field)" @update="update" />
      </SettingsCollection>
      <p v-if="error" class="problem" role="alert">{{ error }}</p>
    </component>
    <SettingsScalar
      v-else
      :id="id"
      :name="key"
      :kind="kind"
      :resolved="resolved"
      :value="value"
      :base="base"
      :disabled="disabled"
      :options="options"
      :changed="changed"
      :label="label"
      :hint="hint"
      :error="error"
      :invalid-json="jsonDrafts?.text(path)"
      @json-draft="(text) => jsonDrafts?.change(path, text)"
      @update="(next) => update(path, next)"
    />
    <PeakPower
      v-if="fromModules"
      :key="entriesChanged ?? 0"
      :disabled="disabled"
      @update="(next) => update(path, next)"
    />
  </div>
</template>
<style scoped>
.setting {
  min-width: 0;
}
.fields,
.setting :deep(.more .fields) {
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
.setting :deep(.field) {
  display: grid;
  row-gap: 6px;
  min-width: 0;
}
.setting :deep(.field.grow) {
  min-width: 0;
  flex: 1;
}
.setting :deep(.label) {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  overflow-wrap: anywhere;
}

.setting :deep(.dot) {
  display: inline-block;
  flex: none;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--sun);
}
.setting :deep(.control input) {
  flex: 1;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
.setting :deep(textarea.control) {
  padding: 9px 12px;
  min-height: 72px;
  resize: vertical;
}
.setting :deep(.control.code) {
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
}
</style>
