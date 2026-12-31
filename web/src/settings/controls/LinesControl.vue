<script setup lang="ts">
/** One value for each named line of a chart, in short rows. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import IconButton from "@/components/IconButton.vue";
import { entryAt } from "../catalog";
import { useSetting, useSettings } from "../context";
import { entryFor, kindOf, nodeAt, type Path } from "../schema";
import SettingsEntryForm from "../SettingsEntryForm.vue";
import { controlFor } from "./index";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { update } = useSettings();
const { node, value, disabled, set, id } = useSetting(() => props.path);
const entries = computed(() => (value.value ?? {}) as Readonly<Record<string, unknown>>);
const names = computed(() => Object.keys(entries.value));
const at = (name: string): Path => [...props.path, name];
const isSwitch = computed(() => kindOf(node.value.map ?? {}) === "boolean");
const control = (name: string) => controlFor(nodeAt(at(name)) ?? {}, entryAt(at(name)));
/** "battery1_soc_factor" and "mode_SELF_CONSUMPTION" as words. */
function nameOf(key: string): string {
  const mode = /^mode_(.+)$/.exec(key)?.[1];
  const words = (mode ?? key).replaceAll("_", " ").toLowerCase();
  const name = words.charAt(0).toUpperCase() + words.slice(1);
  return mode ? t("settings.control.lines.mode", { name }) : name;
}
const add = (name: string) =>
  set({
    ...entries.value,
    [name]: isSwitch.value
      ? true
      : entryAt(at(name)).input === "color"
        ? "#2061e6"
        : entryFor(node.value, name),
  });
function remove(name: string) {
  const { [name]: _removed, ...rest } = entries.value;
  set(rest);
}
</script>
<template>
  <p v-if="names.length === 0" class="muted">{{ t("settings.control.lines.none") }}</p>
  <ul v-else class="lines">
    <li v-for="name in names" :key="name">
      <div class="name">
        <component
          :is="isSwitch ? 'label' : 'b'"
          :for="isSwitch ? `${id}-${name}` : undefined"
          class="font-semibold"
          >{{ nameOf(name) }}</component
        >
        <code>{{ name }}</code>
      </div>
      <div class="value">
        <Switch
          v-if="isSwitch"
          :id="`${id}-${name}`"
          :checked="entries[name] === true"
          :disabled="disabled"
          :aria-label="nameOf(name)"
          @checked-change="(next: boolean) => update(at(name), next)"
          ><SwitchThumb
        /></Switch>
        <component :is="control(name)" v-else :path="at(name)" />
      </div>
      <IconButton
        variant="ghost"
        size="icon"
        :disabled="disabled"
        :label="t('settings.control.remove', { name: nameOf(name) })"
        @click="remove(name)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
      /></IconButton>
    </li>
  </ul>
  <SettingsEntryForm :entries="names" :disabled="disabled" @add="add" />
</template>
<style scoped>
.lines {
  display: grid;
  gap: 10px;
}
.lines li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 260px) auto;
  align-items: center;
  gap: 6px 12px;
}
.name {
  display: grid;
  font-size: 1rem;
  overflow-wrap: anywhere;
}
.name code {
  color: var(--on-surface-variant);
  font-size: 0.875rem;
}
@media (width < 600px) {
  .lines li {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .value {
    grid-row: 2;
    grid-column: 1 / -1;
  }
}
</style>
