<script setup lang="ts">
/** One part of a settings page with its heading. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useCatalog } from "./catalog";
import { useSettings } from "./context";
import MapControl from "./controls/MapControl.vue";
import ListControl from "./controls/ListControl.vue";
import { getAt } from "./draft";
import SettingRows from "./SettingRows.vue";
import SourcePart from "./SourcePart.vue";
import { nodeAt } from "./schema";
import { blockRows, planesUsed, type Block } from "./sections";

const props = defineProps<{ block: Block }>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { draft } = useSettings();
/** An older server does not report the settings of a newer part and would refuse them. */
const known = computed(
  () => props.block.path.length === 1 || getAt(draft.value, props.block.path) !== undefined,
);
const rows = computed(() => blockRows(props.block));
</script>
<template>
  <section v-if="known && nodeAt(block.path)" class="block">
    <h3>{{ labelOf(block.path) }}</h3>
    <SourcePart v-if="block.kind === 'provider'" :section="block.path[0]!" />
    <MapControl v-else-if="block.kind === 'entries'" :path="block.path" />
    <template v-else-if="block.kind === 'planes'">
      <p v-if="!planesUsed(draft)" class="muted">{{ t("settings.planesUnused") }}</p>
      <ListControl :path="block.path" />
    </template>
    <SettingRows v-else :rows="rows" />
  </section>
</template>
<style scoped>
.block {
  display: grid;
  gap: 12px;
  min-width: 0;
}
h3 {
  font-size: 17px;
  font-weight: 680;
}
</style>
