<script setup lang="ts">
/** One part of a settings page with its heading. */
import { computed } from "vue";
import { useCatalog } from "./catalog";
import { leadsTo, useSettings } from "./context";
import MapControl from "./controls/MapControl.vue";
import { getAt } from "./draft";
import RoofEditor from "./RoofEditor.vue";
import SettingRows from "./SettingRows.vue";
import SolarQuestion from "./SolarQuestion.vue";
import SourcePart from "./SourcePart.vue";
import { nodeAt } from "./schema";
import { blockRows, type Block } from "./sections";
import { hasNoPanels } from "./sources";

const props = defineProps<{ block: Block }>();
const { labelOf } = useCatalog();
const { draft, target } = useSettings();
/** An older server does not report the settings of a newer part and would refuse them. */
const known = computed(
  () => props.block.path.length === 1 || getAt(draft.value, props.block.path) !== undefined,
);
/** Without solar panels, the rest of the solar page has nothing to say, unless a link leads there. */
const silent = computed(
  () =>
    props.block.path[0] === "pvforecast" &&
    props.block.kind !== "panels" &&
    hasNoPanels(draft.value) &&
    !leadsTo(target.value, props.block.path),
);
const rows = computed(() => blockRows(props.block));
</script>
<template>
  <section v-if="known && !silent && nodeAt(block.path)" class="block">
    <h3 v-if="block.kind !== 'panels'">{{ labelOf(block.path) }}</h3>
    <SolarQuestion v-if="block.kind === 'panels'" />
    <SourcePart v-else-if="block.kind === 'provider'" :section="block.path[0]!" />
    <MapControl v-else-if="block.kind === 'entries'" :path="block.path" />
    <RoofEditor v-else-if="block.kind === 'planes'" :path="block.path" />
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
  font-size: 1rem;
  font-weight: 600;
}
</style>
