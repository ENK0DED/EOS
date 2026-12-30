<script setup lang="ts">
import { Badge } from "@/components/ui/badge";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { sectionGroups, type SectionId } from "./sections";

defineProps<{
  section: SectionId;
  /** The pages on which something is missing. */
  missing: ReadonlySet<SectionId>;
  /** Open changes by page. */
  counts: Readonly<Partial<Record<SectionId, number>>>;
}>();
const { t } = useI18n();
</script>
<template>
  <nav class="sections panel" :aria-label="t('settings.sections')">
    <div v-for="group in sectionGroups" :key="group.id" class="group" role="group">
      <p class="hint">{{ t(`settings.page.groups.${group.id}`) }}</p>
      <RouterLink
        v-for="item in group.sections"
        :key="item.id"
        :to="{ name: 'settings', params: { section: item.id } }"
        :aria-current="item.id === section ? 'page' : undefined"
        class="section-link"
      >
        <HugeiconsIcon :icon="item.icon" :stroke-width="2" aria-hidden="true" />
        <span class="name">{{ t(`settings.section.${item.id}`) }}</span>
        <Badge
          v-if="counts[item.id]"
          variant="count"
          :aria-label="t('settings.changes', { n: counts[item.id] })"
          >{{ counts[item.id] }}</Badge
        >
        <span v-else-if="missing.has(item.id)" class="missing"
          ><span class="sr-only">{{ t("settings.setup.missing") }}</span></span
        >
      </RouterLink>
    </div>
  </nav>
</template>
<style scoped>
.sections {
  position: sticky;
  top: 16px;
  display: grid;
  gap: 14px;
  /* The last links must not lie behind the fixed save bar. */
  max-height: calc(100dvh - 32px - var(--save-bar, 0px));
  overflow-y: auto;
  padding: 14px 10px;
}
.group {
  display: grid;
  gap: 2px;
}
.group .hint {
  padding: 0 12px 2px;
}
.section-link {
  position: relative;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 8px 12px;
  border-radius: 11px;
  font-size: 14px;
  font-weight: 580;
  color: var(--foreground);
  text-decoration: none;
}
.section-link svg {
  width: 17px;
  height: 17px;
  flex: none;
  color: var(--quiet);
}
.section-link:hover,
.section-link[aria-current] {
  background: var(--muted);
}
.section-link[aria-current],
.section-link[aria-current] svg {
  color: var(--primary);
}
.name {
  flex: 1;
  min-width: 0;
}
.missing {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--sun);
}

@media (max-width: 860px) {
  .sections {
    position: static;
    max-height: none;
    display: flex;
    gap: 4px;
    overflow-x: auto;
    scrollbar-width: none;
    padding: 6px;
    border-radius: 14px;
  }
  .group {
    display: flex;
  }
  .group .hint {
    display: none;
  }
  .section-link {
    flex: none;
    padding: 8px 10px;
  }
}
</style>
