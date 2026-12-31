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
import { HugeiconsIcon } from "@hugeicons/vue";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { dialogLooks } from "@/components/ui/dialog";

defineProps<{
  title: string;
  description: string;
  confirmLabel: string;
  icon: typeof Cancel01Icon;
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
        ><Button v-bind="trigger" variant="secondary"><slot name="trigger" /></Button></template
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
            ><Button v-bind="close" variant="text"
              ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />{{
                t("ui.cancel")
              }}</Button
            ></template
          ></AlertDialogClose
        >
        <AlertDialogClose value="confirm" :action="() => !disabled && emit('confirm')"
          ><template #render="{ props: close }"
            ><Button
              v-bind="close"
              :disabled="disabled"
              :variant="danger ? 'destructive' : 'default'"
              ><HugeiconsIcon :icon="icon" :stroke-width="2" aria-hidden="true" />{{
                confirmLabel
              }}</Button
            ></template
          ></AlertDialogClose
        >
      </div>
    </AlertDialogContent>
  </AlertDialog>
</template>
