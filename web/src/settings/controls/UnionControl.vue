<script setup lang="ts">
/** One of several kinds of the same thing. Each kind has settings of its own. */
import { computed, defineAsyncComponent } from "vue";
import { useI18n } from "vue-i18n";
import { Radio, RadioGroup, RadioIndicator } from "@ui-sdk/vue/radio";
import { useCatalog } from "../catalog";
import { useSetting } from "../context";
import { isOptional, rowAt, rowsOf } from "../rows";
import { kindOf, resolve, template, type Path, type SchemaNode } from "../schema";

// The rows contain this control again.
const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { optionOf } = useCatalog();
const { node, value, label, disabled, set } = useSetting(() => props.path);
const none = " none";

/** The kind a variant names itself, else the field only it has. */
const kindIn = (variant: SchemaNode): string => {
  const own = variant.props?.kind?.enum?.[0];
  if (own) return String(own);
  return (variant.required ?? []).find((key) => /_gain_/.test(key)) ?? "";
};
const variants = computed(() =>
  (node.value.anyOf ?? []).map((variant) => {
    const resolved = resolve(variant);
    const id = kindIn(resolved);
    const gain = id.startsWith("heat_") ? "heat" : "electric";
    return {
      id,
      node: resolved,
      ...(resolved.props?.kind
        ? optionOf([...props.path, "kind"], id)
        : {
            label: t(`settings.control.union.${gain}`),
            help: t(`settings.control.union.${gain}Hint`),
          }),
    };
  }),
);
const stored = computed(() =>
  value.value !== null && typeof value.value === "object"
    ? (value.value as Readonly<Record<string, unknown>>)
    : null,
);
const chosen = computed(() =>
  variants.value.find(({ id }) => stored.value && (stored.value.kind === id || id in stored.value)),
);
const rows = computed(() =>
  Object.entries(chosen.value?.node.props ?? {}).flatMap(([key, child]) => {
    if (key === "kind") return [];
    const at = [...props.path, key];
    // It can be set up and removed as a whole.
    if (isOptional(child)) return [rowAt(at, child, props.path)];
    const group = kindOf(child) === "object";
    // What the kind cannot do without is not folded away.
    const needed = chosen.value?.node.required?.includes(key);
    return rowsOf(at).map((row) => ({
      ...row,
      ...(needed ? { level: "basic" as const } : {}),
      group: group ? at : props.path,
    }));
  }),
);
/** A number nobody entered stays empty, a made-up 0 would look like an answer. */
const blank = (start: unknown): unknown =>
  start === 0
    ? null
    : start && typeof start === "object" && !Array.isArray(start)
      ? Object.fromEntries(Object.entries(start).map(([key, item]) => [key, blank(item)]))
      : start;
function choose(id: string | null) {
  if (id === null || id === chosen.value?.id) return;
  const variant = variants.value.find((item) => item.id === id);
  if (!variant) return set(null);
  const start = blank(template({ ...variant.node, default: undefined, nullable: false })) as object;
  // Numbers both kinds have stay.
  const same = Object.entries(stored.value ?? {}).filter(
    ([key]) => key !== "kind" && variant.node.props && Object.hasOwn(variant.node.props, key),
  );
  set({
    ...(variant.node.props?.kind ? { kind: id } : {}),
    ...start,
    ...Object.fromEntries(same),
  });
}
</script>
<template>
  <RadioGroup
    class="choices"
    :value="chosen?.id ?? none"
    :disabled="disabled"
    :aria-label="label"
    @value-change="(next: string | null) => choose(next)"
  >
    <label
      v-for="item in [
        ...(node.nullable
          ? [{ id: none, label: t('settings.control.union.unset'), help: '' }]
          : []),
        ...variants,
      ]"
      :key="item.id"
      class="card"
    >
      <Radio :value="item.id"><RadioIndicator /></Radio>
      <span><b>{{ item.label }}</b><span v-if="item.help" class="hint">{{ item.help }}</span></span>
    </label>
  </RadioGroup>
  <template v-if="chosen && rows.length">
    <p class="hint">{{ t("settings.control.union.drops") }}</p>
    <SettingRows :rows="rows" />
  </template>
</template>
<style scoped>
.choices {
  display: grid;
  gap: 8px;
}
.card {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 12px;
  align-items: start;
  padding: 11px 14px;
  border: 1px solid var(--border);
  border-radius: 12px;
  font-size: 15px;
  cursor: pointer;
}
.card:has([data-checked]) {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 6%, var(--card));
}
.card:has(:disabled, [data-disabled]) {
  cursor: not-allowed;
}
.card .hint {
  display: block;
}
</style>
