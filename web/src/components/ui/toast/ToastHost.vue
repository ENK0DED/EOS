<script setup lang="ts">
/** Short results at the bottom of the window, one at a time. Errors stay in the page. */
import { Toast, ToastRegion, ToastTitle } from "@ui-sdk/vue/toast";
</script>
<template>
  <ToastRegion
    v-slot="{ toast: item }"
    side="bottom"
    align="center"
    :max-visible="1"
    class="toasts"
  >
    <Toast :toast="item" class="toast"><ToastTitle /></Toast>
  </ToastRegion>
</template>
<style>
/* Above the pages of a phone and the save bar. The base styles center it. */
.toasts {
  bottom: calc(max(16px, env(safe-area-inset-bottom)) + var(--nav-bar) + var(--save-bar));
  margin-block: 0;
}
.toasts [data-slot="toast-list"] {
  align-items: center;
}
.toast {
  width: max-content;
  max-width: min(560px, 100vw - 32px);
  padding: 14px 16px;
  border: none;
  border-radius: 8px;
  background: var(--inverse-surface);
  color: var(--inverse-on-surface);
  font-size: 0.875rem;
  box-shadow: 0 8px 28px oklch(0.225 0.052 262 / 0.15);
  translate: 0 var(--toast-swipe-y, 0px);
  transition:
    opacity 0.15s,
    translate 0.15s;
}
.toast[data-swiping] {
  transition: none;
}
.toast:is([data-starting-style], [data-ending-style]) {
  opacity: 0;
  translate: 0 8px;
}
</style>
