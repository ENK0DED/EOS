<script setup lang="ts">
/** A message of one of four kinds, in full color for the whole page or softer inside a card. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { toneIcons, type Icon, type MessageTone } from "./tones";

const {
  tone = "info",
  page,
  icon,
  busy,
} = defineProps<{
  tone?: MessageTone;
  /** For the whole page, above its content. */
  page?: boolean;
  /** In place of the icon of the kind. */
  icon?: Icon;
  /** Something is running: the icon turns. */
  busy?: boolean;
}>();
const { t } = useI18n();
const sign = computed(() => icon ?? toneIcons[tone]);
</script>
<template>
  <div
    data-slot="message"
    class="message"
    :class="{ page, acts: $slots.actions }"
    :data-tone="tone"
  >
    <span class="mark" role="img" :aria-label="t(`ui.tone_${tone}`)"
      ><HugeiconsIcon
        :icon="sign"
        :stroke-width="2.75"
        aria-hidden="true"
        :class="{ 'animate-spin': busy }"
    /></span>
    <div class="text"><slot /></div>
    <div v-if="$slots.actions" class="actions"><slot name="actions" /></div>
  </div>
</template>
<style scoped>
.message {
  --vivid: var(--info-vivid);
  --on-vivid: var(--on-info-vivid);
  --soft: var(--primary-container);
  --ink: var(--on-primary-container);
  /* What lies in the message takes its colors. */
  --primary: var(--ink);
  --on-primary: var(--soft);
  --secondary-container: var(--ink);
  --on-secondary-container: var(--soft);
  --on-surface: var(--ink);
  --on-surface-variant: var(--ink);
  --ring: var(--ink);
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  gap: 8px 12px;
  min-width: 0;
  padding: 12px;
  border-radius: 12px;
  background: var(--soft);
  color: var(--ink);
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}
.message[data-tone="success"] {
  --vivid: var(--success-vivid);
  --on-vivid: var(--on-success-vivid);
  --soft: var(--success-container);
  --ink: var(--on-success-container);
}
.message[data-tone="warning"] {
  --vivid: var(--warning-vivid);
  --on-vivid: var(--on-warning-vivid);
  --soft: var(--warning-container);
  --ink: var(--on-warning-container);
}
.message[data-tone="error"] {
  --vivid: var(--error-vivid);
  --on-vivid: var(--on-error-vivid);
  --soft: var(--error-container);
  --ink: var(--on-error-container);
}
.message.page {
  --soft: var(--vivid);
  --ink: var(--on-vivid);
  align-items: center;
  gap: 8px 16px;
  margin-bottom: 20px;
  padding: 12px 16px;
  font-weight: 500;
}
.acts {
  align-items: center;
}
.mark {
  display: grid;
  flex: none;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: var(--vivid);
  color: var(--on-vivid);
}
.mark svg {
  width: 16px;
}
.page .mark {
  width: 32px;
  height: 32px;
  background: var(--on-vivid);
  color: var(--vivid);
}
.page .mark svg {
  width: 20px;
}
.text {
  flex: 1 1 150px;
  min-width: 0;
  padding-block: 2px;
  white-space: pre-line;
}
.text > :deep(* + :is(p, ul, div, button, code)) {
  margin-top: 8px;
}
/* It stays in view, so a long text must not cover the page. */
.sticky .text {
  max-height: 25dvh;
  overflow-y: auto;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  max-width: 100%;
}
/* A message can have actions that only some of its states show. */
.actions:empty {
  display: none;
}
</style>
