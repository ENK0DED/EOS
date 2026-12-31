<script setup lang="ts">
/** Why there is no list of entities, and what to do about it. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { RefreshCwIcon } from "@hugeicons/core-free-icons";
import { useI18n } from "vue-i18n";
import { Button } from "@/components/ui/button";
import { useHomeAssistant } from "../home";

const { t } = useI18n();
const { state, load } = useHomeAssistant();
</script>
<template>
  <p v-if="state === 'loading'" class="hint" role="status">
    {{ t("settings.picker.source.loading") }}
  </p>
  <div v-else-if="state !== 'ready'" class="grid gap-1">
    <p class="hint">{{ t(`settings.picker.source.${state}`) }}</p>
    <RouterLink
      v-if="state === 'none'"
      :to="{ name: 'settings', params: { section: 'adapters' } }"
      class="justify-self-start text-sm font-semibold underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
      >{{ t("settings.picker.source.connect") }}</RouterLink
    >
    <Button
      v-else-if="state === 'failed'"
      variant="secondary"
      size="sm"
      class="justify-self-start"
      @click="load"
      ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
        t("settings.picker.source.retry")
      }}</Button
    >
  </div>
</template>
