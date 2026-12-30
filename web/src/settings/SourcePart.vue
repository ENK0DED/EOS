<script setup lang="ts">
/** The choice of a source, for example of a forecast, with the settings the chosen one reads. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useCatalog } from "./catalog";
import { useSettings } from "./context";
import { getAt } from "./draft";
import { rowsOf } from "./rows";
import { activeSettings } from "./sections";
import SettingRow from "./SettingRow.vue";
import SettingRows from "./SettingRows.vue";
import { sectionOf } from "./sections";

const props = defineProps<{ section: string }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { draft } = useSettings();
const path = computed(() => [props.section, "provider"]);
const chosen = computed(() => {
  const value = getAt(draft.value, path.value);
  return Array.isArray(value) ? value.length > 0 : Boolean(value);
});
const parts = computed(() =>
  activeSettings(draft.value, props.section).map((at) => ({
    path: at,
    rows: rowsOf(at, (row) => sectionOf(row) !== sectionOf(path.value)),
  })),
);
/** Settings that count for every source. */
const common = computed(() =>
  rowsOf([props.section], (at) => at.length === 2 && at[1] === "provider").filter(
    (row) => row.path.length === 2,
  ),
);
</script>
<template>
  <div class="source"><SettingRow :path="path" /></div>
  <section v-for="part in parts" :key="part.path.join('/')" class="part">
    <h4>{{ labelOf(part.path) }}</h4>
    <SettingRows :rows="part.rows" />
  </section>
  <p v-if="chosen && parts.length === 0" class="muted">{{ t("settings.noProviderSettings") }}</p>
  <SettingRows v-if="common.length" :rows="common" />
</template>
<style scoped>
.source {
  display: block;
  border-top: 1px solid var(--border);
}
.part {
  display: grid;
  gap: 10px;
  min-width: 0;
}
h4 {
  font-size: 15px;
  font-weight: 650;
}
</style>
