<script setup lang="ts">
/** A sentence of the server as it is. It is English in every language of the page. */
import { useI18n } from "vue-i18n";

defineProps<{ text: string; open?: boolean }>();
const { t } = useI18n();
</script>
<template>
  <details :open="open">
    <summary>{{ t("ui.technicalDetail") }}</summary>
    <p lang="en" class="hint">{{ text }}</p>
  </details>
</template>
