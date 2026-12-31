<script setup lang="ts">
/** A button that is only an icon. Its name shows under the mouse and on keyboard focus. */
import { mergeProps, useTemplateRef } from "vue";
import { Tooltip, TooltipContent, TooltipTrigger } from "@ui-sdk/vue/tooltip";
import { Button, type ButtonVariants } from "@/components/ui/button";

defineOptions({ inheritAttrs: false });
const {
  label,
  size = "icon",
  variant = "ghost",
} = defineProps<{
  label: string;
  size?: ButtonVariants["size"];
  variant?: ButtonVariants["variant"];
}>();
const button = useTemplateRef<InstanceType<typeof Button>>("button");
defineExpose({
  focus: () => (button.value?.$el as HTMLElement | undefined)?.focus({ preventScroll: true }),
});
</script>
<template>
  <Tooltip type="label">
    <TooltipTrigger
      ><template #render="{ props: trigger }"
        ><Button
          ref="button"
          :size="size"
          :variant="variant"
          v-bind="mergeProps($attrs, trigger)"
          :aria-label="label"
          ><slot /></Button></template
    ></TooltipTrigger>
    <TooltipContent class="name-tip">{{ label }}</TooltipContent>
  </Tooltip>
</template>
<style>
.name-tip {
  z-index: 60;
  max-width: 320px;
  padding: 4px 8px;
  border-radius: 6px;
  background: var(--inverse-surface);
  color: var(--inverse-on-surface);
  font-size: 0.75rem;
  font-weight: 500;
  overflow-wrap: anywhere;
}
</style>
