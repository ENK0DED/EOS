<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon, RotateLeft01Icon } from "@hugeicons/core-free-icons";
import type { Model, ModelAction } from "@/api";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";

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
      <Dialog v-for="action in model.actions" :key="action">
        <DialogTrigger as-child>
          <Button variant="outline" size="lg" :disabled="disabled">
            <HugeiconsIcon
              :icon="action === 'reset' ? RotateLeft01Icon : RefreshCwIcon"
              :stroke-width="2"
              aria-hidden="true"
            />
            {{ t("models." + action + ".label") }}
          </Button>
        </DialogTrigger>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{{ t("models." + action + ".title", { name }) }}</DialogTitle>
            <DialogDescription>{{
              t(
                action === "reset" && model.id === "residual-load"
                  ? "models.reset.month"
                  : "models." + action + ".hint",
              )
            }}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <DialogClose as-child
              ><Button variant="outline">{{ t("ui.cancel") }}</Button></DialogClose
            >
            <DialogClose as-child>
              <Button
                :disabled="disabled"
                :variant="action === 'reset' ? 'destructive' : 'default'"
                @click="$emit('confirm', action)"
              >
                {{ t("models." + action + ".label") }}
              </Button>
            </DialogClose>
          </DialogFooter>
        </DialogContent>
      </Dialog>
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
  .actions button {
    flex: 1;
  }
}
@media (max-width: 350px) {
  .actions svg {
    display: none;
  }
}
</style>
