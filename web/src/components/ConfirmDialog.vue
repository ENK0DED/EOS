<script setup lang="ts">
import { useI18n } from "vue-i18n";
import {
  AlertDialog,
  AlertDialogBackdrop,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@ui-sdk/vue/alert-dialog";
import { Button } from "@/components/ui/button";

defineProps<{
  title: string;
  description: string;
  confirmLabel: string;
  danger?: boolean;
  disabled?: boolean;
}>();
const open = defineModel<boolean>("open", { default: false });
const emit = defineEmits<{ confirm: [] }>();
const { t } = useI18n();
</script>

<template>
  <AlertDialog v-model:open="open" :pending-announcement="t('ui.saving')">
    <AlertDialogTrigger v-if="$slots.trigger" :disabled="disabled"
      ><template #render="{ props: trigger }"
        ><Button v-bind="trigger" variant="outline" size="lg"
          ><slot name="trigger" /></Button></template
    ></AlertDialogTrigger>
    <AlertDialogBackdrop class="backdrop" />
    <AlertDialogContent class="dialog">
      <AlertDialogTitle class="title">{{ title }}</AlertDialogTitle>
      <AlertDialogDescription class="description">{{ description }}</AlertDialogDescription>
      <div class="actions">
        <AlertDialogClose
          ><template #render="{ props: close }"
            ><Button v-bind="close" variant="outline" size="lg">{{
              t("ui.cancel")
            }}</Button></template
          ></AlertDialogClose
        >
        <AlertDialogClose value="confirm" :action="() => !disabled && emit('confirm')"
          ><template #render="{ props: close }"
            ><Button
              v-bind="close"
              :disabled="disabled"
              :variant="danger ? 'destructive' : 'default'"
              size="lg"
              >{{ confirmLabel }}</Button
            ></template
          ></AlertDialogClose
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
  max-height: calc(100dvh - 28px);
  overflow: auto;
  overflow-wrap: anywhere;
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
