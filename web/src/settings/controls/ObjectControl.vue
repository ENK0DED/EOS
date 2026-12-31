<script setup lang="ts">
/** A group of settings that can be missing as a whole, such as the data of a heat pump. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
import { computed, defineAsyncComponent } from "vue";
import { useI18n } from "vue-i18n";
import { Button } from "@/components/ui/button";
import { useSetting } from "../context";
import { withoutGuesses } from "../entries";
import { rowsOf, withRecommended } from "../rows";
import { template, type Path } from "../schema";

// The rows contain this control again.
const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { node, value, label, disabled, set } = useSetting(() => props.path);
const rows = computed(() => rowsOf(props.path));
const present = computed(() => value.value !== null && value.value !== undefined);
const start = () => {
  const empty = template({ ...node.value, default: undefined, nullable: false }) ?? {};
  set(withRecommended(props.path, withoutGuesses(props.path, empty)));
};
</script>
<template>
  <Button
    v-if="!present"
    variant="secondary"
    size="wrap"
    class="justify-self-start"
    :disabled="disabled"
    @click="start"
    ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
      t("settings.page.create", { name: label })
    }}</Button
  >
  <div v-else class="nested">
    <SettingRows :rows="rows" />
    <Button
      v-if="node.nullable"
      variant="text"
      size="wrap"
      class="justify-self-start"
      :disabled="disabled"
      @click="set(null)"
      ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
        t("settings.page.removeGroup", { name: label })
      }}</Button
    >
  </div>
</template>
<style scoped>
.nested {
  display: grid;
  gap: 12px;
  min-width: 0;
  padding-inline-start: 16px;
  border-inline-start: 2px solid var(--outline-variant);
}
</style>
