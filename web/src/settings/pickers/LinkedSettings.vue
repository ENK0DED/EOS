<script setup lang="ts">
/** Settings that Home Assistant decides: the setting on the left, its entity on the right. */
import { computed, defineAsyncComponent, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { entryAt } from "../catalog";
import { useSetting, useSettings } from "../context";
import SearchSelect from "../controls/SearchSelect.vue";
import { everyRow } from "../rows";
import { kindOf, nodeAt, rootNode, type Path } from "../schema";
import { sectionOf } from "../sections";
import { isSecretKey } from "../secrets";
import { usePickerWords } from "./words";

const SettingRow = defineAsyncComponent(() => import("../SettingRow.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { value, disabled } = useSetting(() => props.path);
const { draft } = useSettings();
const { place } = usePickerWords();
/** Picked, but without an entity yet. */
const added = shallowRef<readonly string[]>([]);
const links = computed(() => [
  ...new Set([...Object.keys((value.value as object | null) ?? {}), ...added.value]),
]);
const nameOf = (link: string) => (nodeAt(link.split("/")) ? place(link.split("/")) : link);
const parts = Object.keys(rootNode().props ?? {}).filter((part) => part !== "adapter");
/** Settings that one number or switch can decide. */
const options = computed(() =>
  everyRow(draft.value, parts).flatMap(({ path, node }) => {
    const link = path.join("/");
    const simple = ["number", "integer", "boolean"].includes(kindOf(node));
    if (!simple || links.value.includes(link) || isSecretKey(path.at(-1)!)) return [];
    const help = t(`settings.section.${sectionOf(path)}`);
    return [{ value: link, label: place(path), help, level: entryAt(path).level }];
  }),
);
</script>
<template>
  <p v-if="links.length === 0" class="muted">{{ t("settings.picker.linkedSettings.none") }}</p>
  <div v-else class="border-t">
    <SettingRow v-for="link in links" :key="link" :path="[...path, link]" :name="nameOf(link)" />
  </div>
  <div class="grid gap-1.5">
    <p class="hint">{{ t("settings.picker.linkedSettings.add") }}</p>
    <SearchSelect
      :key="links.length"
      :value="null"
      :options="options"
      :label="t('settings.picker.linkedSettings.add')"
      :disabled="disabled"
      @choose="(next) => next && (added = [...added, next])"
    />
  </div>
</template>
