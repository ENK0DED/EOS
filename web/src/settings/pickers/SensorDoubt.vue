<script setup lang="ts">
/** Why an entity does not supply the value as it is, and what helps. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon } from "@hugeicons/core-free-icons";
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { HomeAssistantEntity } from "@/api";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useSettings } from "../context";
import { templateOf } from "../home";
import { arrivalOf, doubtOf, type Slot } from "../measurements";

const props = defineProps<{
  entity: HomeAssistantEntity;
  slot: Pick<Slot, "key" | "purpose">;
  /** New readings can start under another key. */
  renewable?: boolean;
}>();
const emit = defineEmits<{ again: [] }>();
const { t, te } = useI18n();
const { draft, disabled } = useSettings();
const doubt = computed(() => doubtOf(draft.value, props.slot, props.entity));
const yesNo = computed(() => ["presence", "flag"].includes(props.slot.purpose));
const wanted = computed(() => {
  const { unit } = arrivalOf(draft.value, props.slot);
  const key = `settings.picker.wanted.${unit}`;
  return unit && te(key) ? t(key) : (unit ?? "");
});
</script>
<template>
  <Message v-if="doubt === 'words' && yesNo" role="status">
    <b>{{ t("settings.picker.helper.title", { name: entity.name }) }}</b>
    <p>{{ t("settings.picker.helper.text") }}</p>
    <code class="template">{{ templateOf(entity) }}</code>
    <p>{{ t("settings.picker.helper.after") }}</p>
  </Message>
  <Message v-else-if="doubt" role="status" tone="warning">
    <p>
      {{
        t(`settings.picker.doubt.${doubt}`, { name: entity.name, unit: entity.unit ?? "", wanted })
      }}
    </p>
    <template v-if="doubt === 'unconverted' && renewable">
      <Button
        variant="secondary"
        size="sm"
        class="justify-self-start"
        :disabled="disabled"
        @click="emit('again')"
        ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.picker.doubt.again")
        }}</Button
      >
      <p class="hint">{{ t("settings.picker.doubt.againHint") }}</p>
    </template>
  </Message>
</template>
<style scoped>
.template {
  display: block;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--surface-container);
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
  font-size: 0.875rem;
  overflow-wrap: anywhere;
  user-select: all;
}
</style>
