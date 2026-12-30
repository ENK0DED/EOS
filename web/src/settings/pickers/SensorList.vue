<script setup lang="ts">
/** Every measured value with its sensor, grouped by what it measures. */
import { computed, defineAsyncComponent, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting, useSettings } from "../context";
import { deviceValues, isMain, linkOf, slotAt } from "../measurements";
import type { Path } from "../schema";
import SettingsEntryForm from "../SettingsEntryForm.vue";
import { usePickerWords } from "./words";

const SettingRow = defineAsyncComponent(() => import("../SettingRow.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { value, disabled } = useSetting(() => props.path);
const { draft } = useSettings();
const { measured } = usePickerWords();
/** Named, but without a sensor yet. */
const added = shallowRef<readonly string[]>([]);
const keys = computed(() => {
  const main = deviceValues(draft.value)
    .filter(isMain)
    .map(({ key }) => linkOf(draft.value, key) ?? key);
  const linked = Object.keys((value.value as object | null) ?? {});
  return [...new Set([...main, ...linked, ...added.value])];
});
const order = ["charge", "power", "temperature", "presence", "flag", "counter", "energy", "any"];
const groups = computed(() => {
  const all = keys.value.map((key) => {
    const purpose = slotAt(draft.value, [...props.path, key])?.purpose ?? "any";
    return { key, purpose: purpose === "flow" ? "power" : purpose };
  });
  return order.flatMap((purpose) => {
    const rows = all.filter((row) => row.purpose === purpose);
    return rows.length ? [{ purpose, rows }] : [];
  });
});
</script>
<template>
  <p v-if="groups.length === 0" class="muted">{{ t("settings.picker.noReadings") }}</p>
  <section v-for="{ purpose, rows } in groups" :key="purpose" class="grid min-w-0 gap-2">
    <h5>{{ t(`settings.picker.measures.${purpose}`) }}</h5>
    <div class="border-t">
      <SettingRow
        v-for="{ key } in rows"
        :key="key"
        :path="[...path, key]"
        :name="measured(key)"
        about=""
      />
    </div>
  </section>
  <details>
    <summary>{{ t("settings.picker.addReading") }}</summary>
    <div class="grid gap-2 pt-2">
      <p class="hint">{{ t("settings.picker.addReadingHint") }}</p>
      <SettingsEntryForm
        :label="t('settings.picker.program.short')"
        :entries="keys"
        :disabled="disabled"
        @add="(name) => (added = [...added, name])"
      />
    </div>
  </details>
</template>
<style scoped>
h5 {
  font-size: 14px;
  font-weight: 650;
}
summary {
  font-size: 14px;
  font-weight: 600;
  cursor: pointer;
}
</style>
