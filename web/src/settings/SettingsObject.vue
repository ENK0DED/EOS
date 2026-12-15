<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";

import { Button } from "@/components/ui/button";
import { computed, inject } from "vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { deepEqual, getAt } from "./draft";
import { kindOf, resolve, type SchemaNode, type ChildField } from "./schema";
const props = defineProps<{
  id: string;
  node: SchemaNode;
  value: unknown;
  base: unknown;
  depth: number;
  only?: readonly string[];
  labelOf: (name: string, node: SchemaNode | undefined) => string;
}>();
defineSlots<{
  default(props: ChildField): unknown;
}>();

const { t } = useI18n();
const initialField = inject<string>("initialField", "");
const fields = computed(() => {
  const all = Object.entries(props.node.props ?? {}).filter(([, node]) => !resolve(node).readOnly);
  return all.map(([name, node]) => ({ name, node }));
});
const readOnly = computed(() =>
  Object.entries(props.node.props ?? {})
    .filter(([, node]) => resolve(node).readOnly)
    .map(([name]) => name),
);
const curated = computed(() =>
  (props.only ?? [])
    .map((sub) => {
      const subPath = sub.split("/");
      let node: SchemaNode | undefined = props.node;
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

const shown = (value: unknown) =>
  value === null || value === undefined
    ? "–"
    : typeof value === "object"
      ? JSON.stringify(value)
      : String(value);
</script>
<template>
  <template v-if="only">
    <template v-for="entry in curated" :key="entry.sub"
      ><slot :node="entry.node" :subPath="entry.subPath"
    /></template>
    <Collapsible
      v-if="rest.length > 0"
      :default-open="
        !!initialField &&
        initialField.startsWith(id + '/') &&
        !curated.some((entry) => initialField === id + '/' + entry.sub)
      "
      class="more"
    >
      <CollapsibleTrigger
        ><template #render="{ props: trigger }"
          ><Button variant="link" v-bind="trigger" class="more-trigger"
            ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.more", { n: rest.length })
            }}</Button
          ></template
        ></CollapsibleTrigger
      >
      <CollapsiblePanel class="fields">
        <template v-for="field in rest" :key="field.name"
          ><slot :node="field.node" :subPath="[field.name]"
        /></template>
      </CollapsiblePanel>
    </Collapsible>
  </template>
  <template v-else>
    <template v-for="field in fields" :key="field.name">
      <Collapsible v-if="depth > 0 && ['object', 'map'].includes(kindOf(field.node))" class="more">
        <CollapsibleTrigger
          ><template #render="{ props: trigger }"
            ><Button variant="link" v-bind="trigger" class="more-trigger"
              ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true" />{{
                labelOf(field.name, resolve(field.node))
              }}<span
                v-if="!deepEqual(getAt(value, [field.name]), getAt(base, [field.name]))"
                class="dot" /></Button></template
        ></CollapsibleTrigger>
        <CollapsiblePanel>
          <slot :node="field.node" :subPath="[field.name]" :flat="true" />
        </CollapsiblePanel>
      </Collapsible>
      <slot v-else :node="field.node" :subPath="[field.name]" />
    </template>
    <dl v-if="readOnly.length > 0" class="computed">
      <template v-for="name in readOnly" :key="name">
        <dt>{{ labelOf(name, node.props?.[name]) }}</dt>
        <dd>{{ shown(getAt(value, [name])) }}</dd>
      </template>
    </dl>
  </template>
</template>
<style scoped>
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
  white-space: normal;
  text-align: start;
  height: auto;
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
  .more-trigger svg {
    transition: none;
  }
}
</style>
