<script setup lang="ts">
/** What a source does, for whom, what it needs and what it learns about the home. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useCatalog } from "./catalog";
import { readableSource, type Source } from "./sources";

const props = defineProps<{
  source: Source;
  /** The one in use. Its details are folded. */
  chosen?: boolean;
}>();
defineSlots<{ default(props: { title: string }): unknown }>();
const { t } = useI18n();
const { text, language } = useCatalog();
const known = computed(() => props.source.known);
const name = computed(() => text(known.value?.label) ?? readableSource(props.source.id));
const facts = computed(() => {
  const found = known.value;
  if (!found) return [];
  return [
    ["for", text(found.recommendedFor)],
    ["needs", found.needs[language.value].join(", ")],
    ["account", t(`settings.source.account.${found.account}`)],
    ["location", found.internet ? text(found.sendsLocation) : t("settings.source.offline")],
    ["countries", text(found.countries)],
  ].filter(([, value]) => value);
});
</script>
<template>
  <article class="source-card" :data-chosen="chosen || undefined">
    <div class="head">
      <h4>{{ name }}</h4>
      <span v-if="source.recommended" class="status">{{ t("settings.page.recommended") }}</span>
    </div>
    <p v-if="known" class="text">{{ text(known.help) }}</p>
    <template v-else>
      <p class="muted">{{ t("settings.source.unknown") }}</p>
      <p class="hint">{{ t("settings.source.facts.technical") }}: <code>{{ source.id }}</code></p>
    </template>
    <p v-if="!chosen && source.reason" class="hint">{{ text(source.reason) }}</p>
    <component :is="chosen ? 'details' : 'div'" v-if="facts.length">
      <summary v-if="chosen">{{ t("settings.source.details") }}</summary>
      <dl class="facts rows">
        <div v-for="[key, value] in facts" :key="key">
          <dt>{{ t(`settings.source.facts.${key}`) }}</dt>
          <dd>{{ value }}</dd>
        </div>
      </dl>
    </component>
    <slot :title="name" />
  </article>
</template>
<style scoped>
.source-card {
  display: grid;
  align-content: start;
  gap: 8px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--border);
  border-radius: 14px;
}
.source-card[data-chosen] {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 6%, var(--card));
}
.head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 10px;
}
h4 {
  font-size: 16px;
  font-weight: 660;
  overflow-wrap: anywhere;
}
.text {
  font-size: 14px;
}
code {
  font:
    12px/1.5 ui-monospace,
    "SFMono-Regular",
    Menlo,
    monospace;
}
summary {
  font-size: 14px;
}
dt {
  flex: none;
}
dd {
  font-weight: 500;
}
</style>
