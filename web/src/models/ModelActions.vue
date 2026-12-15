<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon, RotateLeft01Icon } from "@hugeicons/core-free-icons";
import type { Model, ModelAction } from "@/api";
import ConfirmDialog from "@/components/ConfirmDialog.vue";

defineProps<{
  model: Model;
  name: string;
  disabled: boolean;
  pending?: ModelAction;
  completed?: ModelAction;
}>();
defineEmits<{ confirm: [action: ModelAction] }>();

const { t } = useI18n();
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
        @confirm="$emit('confirm', action)"
      >
        <template #trigger>
          <HugeiconsIcon
            :icon="action === 'reset' ? RotateLeft01Icon : RefreshCwIcon"
            :stroke-width="2"
            aria-hidden="true"
          />
          {{ t("models." + action + ".label") }}
        </template>
      </ConfirmDialog>
    </div>
  </header>
  <p v-if="pending || completed" role="status" class="status">
    {{
      pending
        ? t("models." + pending + ".pending")
        : completed === "retrain" && model.state === "training"
          ? t("models.retrain.started")
          : t("models." + completed + ".done")
    }}
  </p>
</template>
<style scoped>
.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}
.status {
  color: var(--good);
}
@media (max-width: 880px) {
  header {
    flex-wrap: wrap;
  }
  .actions {
    flex-basis: 100%;
  }
}
@media (max-width: 570px) {
  .actions :deep([data-slot="alert-dialog-trigger"]) {
    flex: 1;
  }
}
@media (max-width: 350px) {
  .actions svg {
    display: none;
  }
}
</style>
