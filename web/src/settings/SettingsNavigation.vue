<script setup lang="ts">
import { Badge } from "@/components/ui/badge";
import { computed, onMounted, shallowRef, useTemplateRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useMediaQuery } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import { AlertCircleIcon, ArrowDown01Icon, Activity01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { sectionGroups, type SectionId } from "./sections";

const props = defineProps<{
  section: SectionId;
  /** The pages on which something is missing. */
  missing: ReadonlySet<SectionId>;
  /** Open changes by page. */
  counts: Readonly<Partial<Record<SectionId, number>>>;
}>();
const { t } = useI18n();
const current = computed(() =>
  sectionGroups.flatMap((group) => [...group.sections]).find(({ id }) => id === props.section),
);
const small = useMediaQuery("(width < 840px)");
/** On small screens the list opens only to choose another page. */
const open = shallowRef(false);
const box = useTemplateRef<HTMLElement>("box");
/** Bring the open page into view inside the list, without moving the page itself. */
function reveal() {
  const link = box.value?.querySelector<HTMLElement>("a[aria-current]");
  if (box.value && link) box.value.scrollTop = link.offsetTop - box.value.clientHeight / 2;
}
watch(
  () => props.section,
  () => {
    open.value = false;
    reveal();
  },
  { flush: "post" },
);
onMounted(reveal);
/** The marks of the pages that are not in view while the list is closed. */
const elsewhere = computed(() => ({
  changes: Object.values(props.counts).reduce((sum, n) => sum + n, 0),
  missing: props.missing.size > 0,
}));
</script>
<template>
  <nav ref="box" class="sections panel" :aria-label="t('settings.sections')">
    <Collapsible :open="open || !small" @update:open="(next: boolean) => (open = next)">
      <CollapsibleTrigger
        class="section-link chooser"
        :aria-label="`${t('settings.choosePage')}: ${t(`settings.section.${section}`)}`"
      >
        <HugeiconsIcon v-if="current" :icon="current.icon" :stroke-width="2" aria-hidden="true" />
        <span class="name">{{ t(`settings.section.${section}`) }}</span>
        <Badge v-if="elsewhere.changes" variant="count" aria-hidden="true">{{
          elsewhere.changes
        }}</Badge>
        <HugeiconsIcon
          v-else-if="elsewhere.missing"
          :icon="AlertCircleIcon"
          :stroke-width="2"
          aria-hidden="true"
          class="missing"
        />
        <HugeiconsIcon
          :icon="ArrowDown01Icon"
          :stroke-width="2"
          aria-hidden="true"
          class="chevron"
        />
      </CollapsibleTrigger>
      <CollapsiblePanel class="groups">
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
            <template v-else-if="missing.has(item.id)">
              <HugeiconsIcon
                :icon="AlertCircleIcon"
                :stroke-width="2"
                aria-hidden="true"
                class="missing"
              /><span class="sr-only">{{ t("settings.setup.missing") }}</span>
            </template>
          </RouterLink>
          <!-- No settings, but the state of the server that they belong to. -->
          <RouterLink v-if="group.id === 'wattwerk'" :to="{ name: 'system' }" class="section-link">
            <HugeiconsIcon :icon="Activity01Icon" :stroke-width="2" aria-hidden="true" />
            <span class="name">{{ t("ui.system") }}</span>
          </RouterLink>
        </div>
      </CollapsiblePanel>
    </Collapsible>
  </nav>
</template>
<style scoped>
.sections {
  position: sticky;
  top: 16px;
  /* The last links must not lie behind the fixed save bar. */
  max-height: max(176px, calc(100dvh - 190px - var(--save-bar)));
  overflow-y: auto;
  padding: 14px 10px;
}
.groups {
  display: grid;
  gap: 14px;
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
  border-radius: 20px;
  font-size: 0.875rem;
  font-weight: 500;
  color: var(--on-surface);
  text-decoration: none;
}
.section-link svg {
  width: 20px;
  height: 20px;
  flex: none;
  color: var(--on-surface-variant);
}
.section-link:hover {
  background: var(--surface-container);
}
.section-link[aria-current] {
  background: var(--secondary-container);
  font-weight: 600;
}
.section-link[aria-current],
.section-link[aria-current] svg:not(.missing) {
  color: var(--on-secondary-container);
}
.name {
  flex: 1;
  min-width: 0;
}
.section-link .missing {
  color: var(--mode-discharge);
}
.chooser {
  display: none;
}

@media (pointer: coarse) {
  .section-link {
    min-height: 44px;
  }
}
@media (width < 840px) {
  .sections {
    position: static;
    max-height: none;
    padding: 6px;
  }
  .chooser {
    display: flex;
    width: 100%;
    text-align: start;
    font-weight: 600;
  }
  .chooser:hover {
    background: none;
  }
  .chevron {
    transition: rotate 0.15s;
  }
  .chooser[aria-expanded="true"] .chevron {
    rotate: 180deg;
  }
  .groups {
    padding-top: 14px;
  }
}
</style>
