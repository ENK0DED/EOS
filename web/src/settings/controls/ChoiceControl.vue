<script setup lang="ts">
/** Choose one or several named values. Few are shown with their explanation, many in a list. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import CheckBox from "@/components/CheckBox.vue";
import { useCatalog } from "../catalog";
import { useSetting } from "../context";
import { resolve, type Path } from "../schema";
import ChoiceCards from "./ChoiceCards.vue";
import TextControl from "./TextControl.vue";
import SearchSelect, { type Choice } from "./SearchSelect.vue";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { optionOf } = useCatalog();
const { node, entry, kind, value, label, disabled, fallback, set } = useSetting(() => props.path);

/** What else can be chosen: any text, or a time zone. */
const more = computed(() => entry.value.input?.split(":")[1]);
/** Stands for "nothing stored". No option has this name. */
const unset = " unset";
const several = computed(() => kind.value === "list");
const values = computed<readonly unknown[]>(() => {
  if (kind.value === "boolean") return [true, false];
  const source = several.value ? resolve(node.value.items ?? {}) : node.value;
  const known = source.enum?.filter((item) => item !== null) ?? [];
  if (known.length) return known;
  const named =
    more.value === "zones"
      ? ["UTC", ...Intl.supportedValuesOf("timeZone")]
      : Object.keys(entry.value.options ?? {});
  const numeric = node.value.type === "integer" || node.value.type === "number";
  const listed = numeric ? named.map(Number) : named;
  const chosen = several.value ? (Array.isArray(value.value) ? value.value : []) : [value.value];
  // A stored value without a name stays a choice.
  return [...new Set([...listed, ...chosen.filter((item) => item !== null && item !== undefined)])];
});
const recommended = computed(() => entry.value.recommended?.value);
const choices = computed<Choice[]>(() =>
  values.value.map((item) => {
    const { label, help } =
      typeof item === "boolean"
        ? { label: t(`settings.page.${item ? "on" : "off"}`), help: undefined }
        : optionOf(props.path, String(item));
    return {
      value: String(item),
      label,
      help,
      note: recommended.value === item ? t("settings.page.recommended") : undefined,
    };
  }),
);
const options = computed<Choice[]>(() =>
  node.value.nullable && !several.value
    ? [
        {
          value: unset,
          label: t("settings.unset"),
          help:
            fallback.value === null || typeof fallback.value === "object"
              ? undefined
              : t("settings.page.unsetUses", {
                  value: choices.value.find(({ value }) => value === String(fallback.value))?.label,
                }),
        },
        ...choices.value,
      ]
    : choices.value,
);
const selected = computed(() =>
  value.value === null || value.value === undefined
    ? node.value.nullable || fallback.value === null
      ? unset
      : String(fallback.value)
    : String(value.value),
);
const original = (text: string) => values.value.find((item) => String(item) === text) ?? text;
const choose = (next: string | null) => {
  if (next !== null) set(next === unset ? null : original(next));
};
const chosen = computed(() => (Array.isArray(value.value) ? (value.value as unknown[]) : []));
function toggle(item: string, on: boolean) {
  const next = on
    ? [...chosen.value, original(item)]
    : chosen.value.filter((other) => String(other) !== item);
  set(next.length === 0 && node.value.nullable ? null : next);
}
</script>
<template>
  <div v-if="several" class="choices" role="group" :aria-label="label">
    <label v-for="item in choices" :key="item.value" class="card">
      <CheckBox
        :checked="chosen.some((other) => String(other) === item.value)"
        :disabled="disabled"
        @update:checked="(on: boolean) => toggle(item.value, on)"
      />
      <span class="text"
        ><b>{{ item.label }}</b><small v-if="item.note" class="status">{{ item.note }}</small
        ><span v-if="item.help" class="hint">{{ item.help }}</span></span
      >
    </label>
  </div>
  <ChoiceCards
    v-else-if="options.length <= 6"
    :value="selected"
    :options="options"
    :label="label"
    :disabled="disabled"
    @choose="choose"
  />
  <SearchSelect
    v-else
    :value="selected"
    :options="options"
    :label="label"
    :disabled="disabled"
    @choose="choose"
  />
  <div v-if="more === 'text'" class="other">
    <p class="hint">{{ t("settings.control.other") }}</p>
    <TextControl :path="path" />
  </div>
</template>
<style scoped>
.other {
  display: grid;
  gap: 5px;
}
.choices {
  display: grid;
  gap: 8px;
  min-width: 0;
}
.card {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 12px;
  align-items: start;
  padding: 11px 14px;
  border: 1px solid var(--border);
  border-radius: 12px;
  cursor: pointer;
}
.card:has([data-checked]) {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 6%, var(--card));
}
.card:has(:disabled, [data-disabled]) {
  cursor: not-allowed;
}
.text {
  display: flex;
  flex-wrap: wrap;
  gap: 1px 8px;
  align-items: baseline;
  font-size: 15px;
}
.text b {
  font-weight: 620;
}
.text .hint {
  flex-basis: 100%;
}
</style>
