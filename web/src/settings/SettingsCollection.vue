<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";

import { computed, shallowRef } from "vue";
import { Delete02Icon, Add01Icon } from "@hugeicons/core-free-icons";
import { Field, FieldLabel, FieldError } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Button } from "@/components/ui/button";
import WeatherFallbacks from "./WeatherFallbacks.vue";
import { entryFor, template, kindOf, type SchemaNode, type ChildField } from "./schema";
const props = defineProps<{
  id: string;
  kind: "map" | "list";
  resolved: SchemaNode;
  value: unknown;
  disabled: boolean;
}>();
const emit = defineEmits<{ update: [value: unknown] }>();
const update = (value: unknown) => emit("update", value);
defineSlots<{
  default(props: ChildField): unknown;
}>();

const { t } = useI18n();
const entries = computed(() =>
  props.value !== null && typeof props.value === "object" && !Array.isArray(props.value)
    ? Object.keys(props.value as object)
    : [],
);
const items = computed(() => (Array.isArray(props.value) ? (props.value as unknown[]) : []));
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
  if (name === "" || keyProblem.value || !props.resolved.map) return;
  const entry = entryFor(props.resolved, name);
  const current = (props.value ?? {}) as Record<string, unknown>;
  update({ ...current, [name]: entry });
  newKey.value = "";
}
function removeEntry(name: string) {
  const { [name]: _removed, ...remaining } = (props.value ?? {}) as Record<string, unknown>;
  update(remaining);
}
function addItem() {
  update([...items.value, props.resolved.items ? template(props.resolved.items) : null]);
}
function removeItem(index: number) {
  update(items.value.filter((_, position) => position !== index));
}
const canAdd = computed(
  () => props.resolved.maxItems === undefined || items.value.length < props.resolved.maxItems,
);
const itemLabel = (index: number) => t("settings.entry.item", { n: index + 1 });
</script>
<template>
  <template v-if="kind === 'map'">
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
      <slot v-if="resolved.map" :node="resolved.map" :subPath="[name]" :flat="true" />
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
      <Button type="submit" variant="outline" :disabled="disabled || !newKey.trim() || !!keyProblem"
        ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.entry.add")
        }}</Button
      >
    </form>
  </template>
  <template v-else>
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
        v-for="(_, index) in items"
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
        <slot
          v-if="resolved.items"
          :node="resolved.items"
          :subPath="[String(index)]"
          :flat="true"
          :label="itemLabel(index)"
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
  </template>
</template>
<style scoped>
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
</style>
