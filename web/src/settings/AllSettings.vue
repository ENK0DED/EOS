<script setup lang="ts">
/** Every setting of the configuration in one searchable list. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { UnfoldMoreIcon } from "@hugeicons/core-free-icons";
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useDebounce } from "@vueuse/core";
import SearchInput from "@/components/SearchInput.vue";
import { Select } from "@ui-sdk/vue/select";
import SelectOptions from "@/components/SelectOptions.vue";
import { Button } from "@/components/ui/button";
import { useCatalog } from "./catalog";
import { leadsTo, useSettings } from "./context";
import { useStepName } from "./labels";
import { changesIn, sectionOf } from "./sections";
import type { Change } from "./draft";
import { everyRow, matches } from "./rows";
import { rootNode } from "./schema";
import SettingRow from "./SettingRow.vue";

const props = defineProps<{ pending: readonly Pick<Change, "path">[]; part: string | null }>();
const emit = defineEmits<{ choose: [part: string | null] }>();
const { t } = useI18n();
const { labelOf, language } = useCatalog();
const { draft, target } = useSettings();
const stepName = useStepName(() => draft.value);
const query = shallowRef("");
const words = useDebounce(query, 150);
const all = "all";
const parts = Object.keys(rootNode().props ?? {});
const options = computed(() => [
  { value: all, label: t("settings.page.allParts") },
  ...parts.map((part) => ({
    value: part,
    label: labelOf([part]),
    changed: changesIn(props.pending, [[part]]).length > 0,
  })),
]);
/** The devices, rooms and roof sides around a setting. */
const ownersOf = (path: readonly string[]): string[] =>
  path
    .slice(0, -1)
    .map((_, index) => stepName(path.slice(0, index + 1)))
    .flatMap(({ name, field }) => (field ? [] : [name]));
const found = computed(() => {
  const rows = everyRow(draft.value, props.part ? [props.part] : parts);
  const text = words.value.trim();
  if (!text) return rows;
  const named = (label: string) => label.toLocaleLowerCase().includes(text.toLocaleLowerCase());
  return rows
    .filter((row) => matches(row, text, language.value, ownersOf(row.path).join(" ")))
    .toSorted((a, b) => Number(named(labelOf(b.path))) - Number(named(labelOf(a.path))));
});
const step = 40;
const shown = shallowRef(step);
/** A link can lead to a setting far down in the list. */
const linked = computed(() =>
  target.value ? found.value.findLastIndex((row) => leadsTo(target.value, row.path)) + 1 : 0,
);
watch([words, () => props.part, target], () => (shown.value = Math.max(step, linked.value)), {
  immediate: true,
});

/** Page and, for a device or room, its name. */
const placeOf = (path: readonly string[]): string => {
  const page = t(`settings.section.${sectionOf(path)}`);
  const around = path.slice(0, -1);
  const names = around
    .map((_, index) => around.slice(0, index + 1))
    .slice(1)
    .map((at) => stepName(at).name);
  return [page, ...names.slice(-2)].filter((name, i, list) => name !== list[i - 1]).join(", ");
};
</script>
<template>
  <div class="search">
    <SearchInput
      v-model="query"
      :aria-label="t('settings.page.find')"
      :placeholder="t('settings.page.findExample')"
    />
    <Select
      :value="part ?? all"
      @value-change="(next: unknown) => emit('choose', next === all ? null : String(next))"
    >
      <SelectOptions :options="options" :label="t('settings.partLabel')" />
    </Select>
  </div>
  <p class="muted" role="status">{{ t("settings.page.found", { n: found.length }) }}</p>
  <div v-if="found.length" class="lines">
    <SettingRow
      v-for="row in found.slice(0, shown)"
      :key="row.path.join('/')"
      :path="row.path"
      :place="placeOf(row.path)"
    />
  </div>
  <p v-else class="muted">{{ t("settings.page.noMatch") }}</p>
  <Button
    v-if="found.length > shown"
    variant="secondary"
    class="justify-self-start"
    @click="shown += step"
    ><HugeiconsIcon :icon="UnfoldMoreIcon" :stroke-width="2" aria-hidden="true" />{{
      t("settings.page.showMore", { n: Math.min(step, found.length - shown) })
    }}</Button
  >
</template>
<style scoped>
.search {
  display: grid;
  grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
  gap: 10px;
}
.lines {
  border-top: 1px solid var(--outline-variant);
}
@media (width < 600px) {
  .search {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
