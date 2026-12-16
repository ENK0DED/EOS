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
import { dialogLooks } from "@/components/ui/dialog";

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
    <AlertDialogBackdrop :class="dialogLooks.overlay" />
    <AlertDialogContent :class="dialogLooks.content">
      <div :class="dialogLooks.header">
        <AlertDialogTitle :class="dialogLooks.title">{{ title }}</AlertDialogTitle>
        <AlertDialogDescription :class="dialogLooks.description">{{
          description
        }}</AlertDialogDescription>
      </div>
      <div :class="dialogLooks.footer">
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
