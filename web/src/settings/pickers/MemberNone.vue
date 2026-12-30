<script setup lang="ts">
/** There is nothing to choose from yet, and where to add it. */
import { useI18n } from "vue-i18n";
import { pageOf, type Group } from "./members";

defineProps<{ group: Group }>();
const { t } = useI18n();
</script>
<template>
  <p class="muted">
    {{ t(`settings.picker.nothing.${group}`) }}
    <RouterLink
      :to="{ name: 'settings', params: { section: pageOf[group] } }"
      class="font-semibold underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
      >{{
        t("settings.picker.goThere", { name: t(`settings.section.${pageOf[group]}`) })
      }}</RouterLink
    >
  </p>
</template>
