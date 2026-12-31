<script setup lang="ts">
/** The names under which meter readings arrive. Those of Home Assistant are here by themselves. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import IconButton from "@/components/IconButton.vue";
import { useSetting, useSettings } from "../context";
import { entityOf, listAt, meterEntities, meterOf } from "../measurements";
import type { Path } from "../schema";
import SettingsEntryForm from "../SettingsEntryForm.vue";
import { usePickerWords } from "./words";

const props = defineProps<{
  path: Path;
  /** Below the meters of Home Assistant, which are not repeated then. */
  inside?: boolean;
}>();
const { t } = useI18n();
const { error, disabled, set } = useSetting(() => props.path);
const { draft } = useSettings();
const { nameOf } = usePickerWords();
const keys = computed(() => listAt(draft.value, props.path));
const meters = computed(() => listAt(draft.value, meterEntities(meterOf(props.path)!)));
const rows = computed(() =>
  keys.value
    .map((key) => {
      const entity = entityOf(draft.value, key);
      const own = meters.value.includes(key);
      const leftover = entity === null && /^(sensor|input_number)\./.test(key);
      return { key, own, leftover, name: nameOf(entity ?? key), linked: entity !== null };
    })
    .filter(({ own }) => !own || !props.inside),
);
const remove = (key: string) => {
  const next = keys.value.filter((other) => other !== key);
  set(next.length ? next : null);
};
</script>
<template>
  <p class="hint">{{ t("settings.picker.meters.keysHint") }}</p>
  <p v-if="rows.length === 0" class="muted">{{ t("settings.picker.meters.none") }}</p>
  <ul v-else class="keys">
    <li v-for="{ key, own, leftover, name, linked } in rows" :key="key">
      <div class="min-w-0">
        <b>{{ name }}</b>
        <span v-if="linked" class="hint"> {{ t("settings.picker.meters.fromHomeAssistant") }}</span>
        <code v-if="name !== key">{{ key }}</code>
        <p v-if="leftover" class="hint">{{ t("settings.picker.meters.leftover") }}</p>
      </div>
      <IconButton
        v-if="!own"
        variant="ghost"
        size="icon"
        :disabled="disabled"
        :label="t('settings.picker.removeId', { name })"
        @click="remove(key)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
      /></IconButton>
    </li>
  </ul>
  <SettingsEntryForm
    :label="t('settings.picker.program.short')"
    :entries="keys"
    :disabled="disabled"
    @add="(name) => set([...keys, name])"
  />
  <p v-if="inside && error" class="problem" role="alert">{{ error }}</p>
</template>
<style scoped>
.keys {
  border-top: 1px solid var(--outline-variant);
}
li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
  min-height: 48px;
  padding-block: 6px;
  border-bottom: 1px solid var(--outline-variant);
  font-size: 1rem;
}
b {
  font-weight: 600;
  overflow-wrap: anywhere;
}
code {
  display: block;
  color: var(--on-surface-variant);
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
  font-size: 0.75rem;
  overflow-wrap: anywhere;
}
</style>
