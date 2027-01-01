<script setup lang="ts">
/** A setting with its control always open, where a few answers belong together. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Badge } from "@/components/ui/badge";
import { provideDescription, useSetting } from "./context";
import { controlFor } from "./controls";
import HelpTip from "./HelpTip.vue";
import type { Path } from "./schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { id, label, help, entry, node, changed, error, missing } = useSetting(() => props.path);
const control = computed(() => controlFor(node.value, entry.value));
provideDescription(
  () => id.value,
  () => ({ help: help.value, error: error.value }),
);
</script>
<template>
  <div :id="'field-' + id" class="setting-field" :data-changed="changed || undefined">
    <div class="name">
      <span class="label"><span>{{ label }}</span><HelpTip :path="path" /></span>
      <span v-if="missing" class="missing">{{ t("settings.page.missing") }}</span>
      <Badge v-if="changed" variant="secondary">{{ t("settings.changed") }}</Badge>
    </div>
    <p v-if="help" :id="'help-' + id" class="hint">{{ help }}</p>
    <component :is="control" :path="path" />
    <p v-if="error" :id="'error-' + id" class="problem" role="alert">{{ error }}</p>
  </div>
</template>
<style scoped>
.setting-field {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  align-content: start;
  gap: 8px;
  min-width: 0;
}
.setting-field > .hint {
  max-width: 68ch;
}
.name {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 6px;
  font-size: 1rem;
  font-weight: 600;
}
.label {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.missing {
  color: var(--error);
  font-size: 0.875rem;
}
</style>
