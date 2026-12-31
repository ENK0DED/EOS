<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon, RotateCcwIcon } from "@hugeicons/core-free-icons";
import type { Model, ModelAction } from "@/api";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import { Message } from "@/components/ui/message";

const props = defineProps<{
  model: Model;
  name: string;
  disabled: boolean;
  pending?: ModelAction;
  completed?: ModelAction;
}>();
defineEmits<{ confirm: [action: ModelAction] }>();

const { t } = useI18n();
/** The training itself runs on in the background. */
const started = computed(() => props.completed === "retrain" && props.model.state === "training");
</script>
<template>
  <header class="line">
    <slot />
    <div v-if="model.actions.length" class="actions">
      <ConfirmDialog
        v-for="action in model.actions"
        :key="action"
        :disabled="disabled"
        :danger="action === 'reset'"
        :title="t('models.' + action + '.title', { name })"
        :description="
          t(
            action === 'reset' && model.id === 'residual-load'
              ? 'models.reset.month'
              : 'models.' + action + '.hint',
          )
        "
        :confirm-label="t('models.' + action + '.label')"
        :icon="action === 'reset' ? RotateCcwIcon : RefreshCwIcon"
        @confirm="$emit('confirm', action)"
      >
        <template #trigger>
          <HugeiconsIcon
            :icon="action === 'reset' ? RotateCcwIcon : RefreshCwIcon"
            :stroke-width="2"
            aria-hidden="true"
          />
          {{ t("models." + action + ".label") }}
        </template>
      </ConfirmDialog>
    </div>
  </header>
  <Message
    v-if="pending || completed"
    role="status"
    :tone="pending || started ? 'info' : 'success'"
  >
    {{
      pending
        ? t("models." + pending + ".pending")
        : started
          ? t("models.retrain.started")
          : t("models." + completed + ".done")
    }}
  </Message>
</template>
<style scoped>
.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
@media (width < 840px) {
  header {
    flex-wrap: wrap;
  }
  .actions {
    flex-basis: 100%;
  }
}
@media (width < 600px) {
  .actions :deep([data-slot="alert-dialog-trigger"]) {
    flex: 1;
  }
}
</style>
