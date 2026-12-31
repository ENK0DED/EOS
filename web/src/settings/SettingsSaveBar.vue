<script setup lang="ts">
import { onUnmounted, useTemplateRef, watch } from "vue";
import { useElementSize } from "@vueuse/core";
import { useI18n } from "vue-i18n";
import { RouterLink, type RouteLocationRaw } from "vue-router";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Undo02Icon, FloppyDiskIcon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";

defineProps<{
  pending: number;
  problems: number;
  /** The first value to correct, with the way to it. */
  first?: { label: string; to: RouteLocationRaw } | null;
  refused: { path: string; message?: string } | null;
  automatic: boolean;
  /** The automatic save should have happened by now. */
  overdue?: boolean;
  saveInterval: number | null;
  disabled: boolean;
}>();
const emit = defineEmits<{ discard: []; save: [] }>();
const { t } = useI18n();

// The page leaves room for the bar, whose height depends on its text and the window.
const bar = useTemplateRef("bar");
const { height } = useElementSize(bar, undefined, { box: "border-box" });
const room = "--save-bar";
watch(
  height,
  (next) => {
    if (bar.value && getComputedStyle(bar.value).position === "fixed")
      document.documentElement.style.setProperty(room, `${next}px`);
  },
  { flush: "post" },
);
onUnmounted(() => document.documentElement.style.removeProperty(room));
</script>
<template>
  <div ref="bar" class="bar" role="region" :aria-label="t('settings.changesRegion')">
    <div class="wrap bar-inner">
      <p class="bar-text">
        <template v-if="pending > 0">
          {{ t("settings.pending", { n: pending }) }}
          <span v-if="problems > 0" class="problem block"
            >{{ t("settings.fixFirst", { n: problems })
            }}<template v-if="first"
              >{{ " "
              }}<RouterLink class="underline" :to="first.to">{{
                first.label
              }}</RouterLink></template
            ></span
          >
          <span v-else-if="refused" class="problem block" role="alert">{{
            t("settings.refused", refused)
          }}</span>
        </template>
        <template v-else-if="automatic && overdue">{{ t("settings.autosaveOverdue") }}</template>
        <template v-else-if="automatic">{{
          t("settings.autosave", { n: saveInterval ?? 0 })
        }}</template>
        <template v-else>{{ t("settings.notSaved") }}</template>
      </p>
      <div class="bar-actions">
        <template v-if="pending > 0">
          <Button variant="text" :disabled="disabled" @click="emit('discard')"
            ><HugeiconsIcon :icon="Undo02Icon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.discard")
            }}</Button
          >
        </template>
        <Button :disabled="disabled || problems > 0" @click="emit('save')"
          ><HugeiconsIcon :icon="FloppyDiskIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.save")
          }}</Button
        >
      </div>
    </div>
  </div>
</template>
<style scoped>
.bar {
  max-height: 48dvh;
  overflow: auto;
}
.bar-text {
  overflow-wrap: anywhere;
}

.bar {
  position: fixed;
  left: 0;
  right: 0;
  bottom: var(--nav-bar);
  z-index: 20;
  background: var(--surface);
  border-top: 1px solid var(--outline-variant);
  box-shadow: 0 -6px 24px oklch(0.225 0.052 262 / 0.08);
  padding: 12px 0 max(12px, env(safe-area-inset-bottom));
}
.bar-inner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
}
.bar-text {
  font-size: 0.875rem;
  font-weight: 600;
}
.bar-actions {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}

@media (width < 600px) {
  .bar-actions {
    width: 100%;
  }
  .bar-actions > * {
    flex: 1;
  }
}
</style>
