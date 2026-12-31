<script setup lang="ts">
import type { DialogContentEmits, DialogContentProps } from "reka-ui";

import type { HTMLAttributes } from "vue";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { reactiveOmit } from "@vueuse/core";
import { cn } from "@/lib/utils";
import { dialogLooks } from "./looks";
import { DialogClose, DialogContent, DialogPortal, useForwardPropsEmits } from "reka-ui";
import IconButton from "@/components/IconButton.vue";
import DialogOverlay from "./DialogOverlay.vue";

defineOptions({
  inheritAttrs: false,
});

const props = withDefaults(
  defineProps<
    DialogContentProps & { class?: HTMLAttributes["class"]; showCloseButton?: boolean }
  >(),
  {
    showCloseButton: true,
  },
);
const emits = defineEmits<DialogContentEmits>();

const delegatedProps = reactiveOmit(props, "class");

const forwarded = useForwardPropsEmits(delegatedProps, emits);
</script>

<template>
  <DialogPortal>
    <DialogOverlay />
    <DialogContent
      data-slot="dialog-content"
      v-bind="{ ...$attrs, ...forwarded }"
      :class="cn(dialogLooks.content, props.class)"
    >
      <slot />

      <DialogClose v-if="showCloseButton" data-slot="dialog-close" as-child>
        <IconButton :label="$t('ui.close')" class="absolute top-3 right-3" size="icon-sm">
          <HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />
        </IconButton>
      </DialogClose>
    </DialogContent>
  </DialogPortal>
</template>
