<script setup lang="ts">
import { useI18n } from "vue-i18n";
import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
} from "@ui-sdk/vue/alert-dialog";
import { buttonVariants } from "@/components/ui/button";

defineProps<{ title: string; description: string; confirmLabel: string; danger?: boolean }>();
const open = defineModel<boolean>("open", { required: true });
const emit = defineEmits<{ confirm: [] }>();
const { t } = useI18n();
</script>

<template>
  <AlertDialog v-model:open="open" :pending-announcement="t('ui.saving')">
    <AlertDialogBackdrop class="backdrop" />
    <AlertDialogContent class="dialog">
      <AlertDialogTitle class="title">{{ title }}</AlertDialogTitle>
      <AlertDialogDescription class="description">{{ description }}</AlertDialogDescription>
      <div class="actions">
        <AlertDialogClose :class="buttonVariants({ variant: 'outline', size: 'lg' })">{{
          t("ui.cancel")
        }}</AlertDialogClose>
        <AlertDialogClose
          value="confirm"
          :class="buttonVariants({ variant: danger ? 'destructive' : 'default', size: 'lg' })"
          :action="() => emit('confirm')"
          >{{ confirmLabel }}</AlertDialogClose
        >
      </div>
    </AlertDialogContent>
  </AlertDialog>
</template>

<style scoped>
.backdrop {
  position: fixed;
  inset: 0;
  z-index: 60;
  background: #0b162a80;
}
.dialog {
  position: fixed;
  z-index: 61;
  left: 50%;
  top: 50%;
  transform: translate(-50%, -50%);
  width: min(440px, calc(100vw - 32px));
  background: var(--card);
  color: var(--foreground);
  border: 1px solid var(--border);
  border-radius: 20px;
  padding: 24px;
  box-shadow: 0 18px 50px #0e1b3440;
  display: grid;
  gap: 10px;
}
.title {
  font-size: 19px;
  font-weight: 680;
  letter-spacing: -0.03em;
}
.description {
  color: var(--quiet);
  font-size: 14px;
}
.actions {
  display: flex;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 10px;
}
</style>
