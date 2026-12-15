<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { AlertCircleIcon } from "@hugeicons/core-free-icons";
import { sections, type SectionId } from "./sections";

defineProps<{
  section: SectionId;
  setupNeeded: boolean;
  counts: Readonly<Record<string, number>>;
}>();
const { t } = useI18n();
</script>
<template>
  <nav class="sections panel" :aria-label="t('settings.sections')">
    <RouterLink
      v-for="item in sections"
      :key="item.id"
      :to="{ name: 'settings', params: { section: item.id } }"
      :aria-current="item.id === section ? 'page' : undefined"
      class="section-link"
      :data-setup="item.id === 'setup' && setupNeeded ? '' : undefined"
    >
      <HugeiconsIcon :icon="item.icon" :stroke-width="2" aria-hidden="true" />
      <span class="name">{{ t(`settings.section.${item.id}`) }}</span>
      <span
        v-if="counts[item.id]"
        class="count"
        :aria-label="t('settings.changes', { n: counts[item.id] })"
        >{{ counts[item.id] }}</span
      >
      <HugeiconsIcon
        :icon="AlertCircleIcon"
        :stroke-width="2"
        aria-hidden="true"
        v-else-if="item.id === 'setup' && setupNeeded"
        class="alert"
      />
    </RouterLink>
  </nav>
</template>
<style scoped>
.sections {
  position: sticky;
  top: 16px;
  display: grid;
  gap: 2px;
  padding: 10px;
}
.section-link {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 11px;
  font-size: 14px;
  font-weight: 580;
  color: var(--quiet);
  text-decoration: none;
}
.section-link svg {
  width: 17px;
  height: 17px;
  flex: none;
}
.section-link:hover,
.section-link[aria-current] {
  background: var(--muted);
  color: var(--primary);
}
.name {
  flex: 1;
  min-width: 0;
}
.count {
  min-width: 20px;
  height: 20px;
  padding: 0 6px;
  border-radius: 10px;
  background: var(--sun);
  color: #2a1a00;
  font-size: 12px;
  font-weight: 700;
  display: grid;
  place-items: center;
}
.alert {
  color: var(--sun);
}

@media (max-width: 860px) {
  .sections {
    position: static;
    display: flex;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 6px;
    border-radius: 14px;
  }
  .section-link {
    flex: none;
    padding: 8px 10px;
  }
}
</style>
