<script setup lang="ts">
/** What the readings mean that no setting of Wattwerk explains by itself. */
import { computed, defineAsyncComponent } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { useSetting, useSettings } from "../context";
import { usesOf } from "../measurements";
import { rowsOf } from "../rows";
import { entryFor, type Path } from "../schema";
import SettingsEntryForm from "../SettingsEntryForm.vue";
import { usePickerWords } from "./words";

const SettingRows = defineAsyncComponent(() => import("../SettingRows.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { node, value, disabled, set } = useSetting(() => props.path);
const { draft } = useSettings();
const { channel, usedAt } = usePickerWords();
const channels = computed(() => (value.value ?? {}) as Readonly<Record<string, unknown>>);
const entries = computed(() =>
  Object.entries(channels.value).map(([key, stored]) => {
    const names = [...new Set(usesOf(draft.value, key).map(usedAt))];
    return { key, what: channel(stored), names: names.join(", ") };
  }),
);
function remove(key: string) {
  const { [key]: _gone, ...rest } = channels.value;
  set(rest);
}
</script>
<template>
  <p v-if="entries.length === 0" class="muted">{{ t("settings.picker.channels.none") }}</p>
  <div v-for="{ key, what, names } in entries" :key="key" class="channel">
    <div class="line gap-3">
      <div class="min-w-0">
        <h4>{{ what ?? key }}</h4>
        <code v-if="what">{{ key }}</code>
      </div>
      <Button
        variant="ghost"
        size="sm"
        :disabled="disabled"
        :aria-label="t('settings.entry.remove', { name: key })"
        @click="remove(key)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.entry.removeShort")
        }}</Button
      >
    </div>
    <p class="hint">
      {{
        names
          ? t("settings.picker.channels.usedBy", { names })
          : t("settings.picker.channels.unused")
      }}
    </p>
    <SettingRows :rows="rowsOf([...path, key])" />
  </div>
  <details>
    <summary>{{ t("settings.picker.channels.add") }}</summary>
    <SettingsEntryForm
      :label="t('settings.picker.program.short')"
      class="pt-2"
      :entries="Object.keys(channels)"
      :disabled="disabled"
      @add="(name) => set({ ...channels, [name]: entryFor(node, name) })"
    />
  </details>
</template>
<style scoped>
.channel {
  display: grid;
  gap: 8px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--border);
  border-radius: 14px;
}
h4 {
  font-size: 15px;
  font-weight: 650;
  overflow-wrap: anywhere;
}
code {
  color: var(--quiet);
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
  font-size: 12px;
  overflow-wrap: anywhere;
}
summary {
  font-size: 14px;
  font-weight: 600;
  cursor: pointer;
}
</style>
