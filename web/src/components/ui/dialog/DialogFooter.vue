<script setup lang="ts">
import { HugeiconsIcon } from "@hugeicons/vue";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import type { HTMLAttributes } from "vue";
import { cn } from "@/lib/utils";
import { dialogLooks } from "./looks";
import { DialogClose } from "reka-ui";
import { Button } from "@/components/ui/button";

const props = withDefaults(
  defineProps<{
    class?: HTMLAttributes["class"];
    showCloseButton?: boolean;
  }>(),
  {
    showCloseButton: false,
  },
);
</script>

<template>
  <div
    data-slot="dialog-footer"
    :class="cn(dialogLooks.footer, '-mx-6 border-t px-6 pt-4', props.class)"
  >
    <slot />
    <DialogClose v-if="showCloseButton" as-child>
      <Button variant="text"
        ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />{{
          $t("ui.close")
        }}</Button
      >
    </DialogClose>
  </div>
</template>
