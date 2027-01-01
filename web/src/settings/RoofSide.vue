<script setup lang="ts">
/** One side of the roof: where it faces, how steep it is and the panels on it. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon, Copy01Icon, Delete02Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { leadsTo, useSetting, useSettings } from "./context";
import { useDescribe } from "./describe";
import { getAt } from "./draft";
import { rowsOf } from "./rows";
import type { Path } from "./schema";
import SettingField from "./SettingField.vue";
import SettingRows from "./SettingRows.vue";
import { directionOf } from "./controls/levels";
import { useSideName } from "./summaries";

const props = defineProps<{ path: Path; index: number }>();
const emit = defineEmits<{ copy: [name: string]; remove: [] }>();
const { t, locale } = useI18n();
const describe = useDescribe();
const sideName = useSideName();
const { draft, target } = useSettings();
const { value, changed, error, errorBelow, disabled } = useSetting(() => props.path);
const part = (key: string) => getAt(value.value, [key]) ?? null;
const name = computed(() => sideName(value.value, props.index));
const missing = computed(() =>
  ["surface_azimuth", "surface_tilt", "peakpower"].some((key) => part(key) === null),
);
const summary = computed(() => {
  const say = (key: string) => describe([...props.path, key], part(key));
  const [tilt, limit] = [part("surface_tilt"), part("inverter_paco")];
  const azimuth = part("surface_azimuth");
  return [
    typeof azimuth === "number" ? t(`settings.control.compass.${directionOf(azimuth)}`) : "",
    typeof tilt === "number" ? `${tilt.toLocaleString(locale.value)}°` : "",
    part("peakpower") === null ? "" : say("peakpower"),
    limit === null ? "" : t("settings.source.roof.limit", { power: say("inverter_paco") }),
  ]
    .filter(Boolean)
    .join(", ");
});
/** What a person knows about the roof. A calculation from module data needs more. */
const questions = computed(() => [
  "name",
  "surface_azimuth",
  "surface_tilt",
  "peakpower",
  "inverter_paco",
  ...(getAt(draft.value, ["pvforecast", "provider"]) === "PVForecastPVLib"
    ? ["module_model", "inverter_model", "modules_per_string", "strings_per_inverter"]
    : []),
]);
const rows = computed(() =>
  rowsOf(props.path, (at) => questions.value.includes(at[props.path.length] ?? "")),
);
const open = shallowRef(missing.value);
watch(
  [target, () => Boolean(error.value) || errorBelow.value],
  ([path, wrong]) => {
    if (wrong || leadsTo(path, props.path)) open.value = true;
  },
  { immediate: true },
);
</script>
<template>
  <Collapsible
    class="side"
    :open="open"
    :data-changed="changed || undefined"
    @update:open="(next: boolean) => (open = next)"
  >
    <div class="head">
      <div>
        <div class="named">
          <h4>{{ name }}</h4>
          <Badge v-if="changed" variant="secondary">{{ t("settings.changed") }}</Badge>
        </div>
        <p v-if="summary" class="hint">{{ summary }}</p>
        <p v-if="missing" class="problem">{{ t("settings.source.roof.incomplete") }}</p>
      </div>
      <CollapsibleTrigger class="toggle" :aria-label="t('settings.source.roof.edit', { name })">
        <HugeiconsIcon
          :icon="ArrowDown01Icon"
          :stroke-width="2"
          aria-hidden="true"
          class="chevron"
        />
      </CollapsibleTrigger>
    </div>
    <CollapsiblePanel class="body">
      <p v-if="part('surface_azimuth') === null || part('surface_tilt') === null" class="hint">
        {{ t("settings.source.roof.needsAngles") }}
      </p>
      <SettingField v-for="key in questions" :key="key" :path="[...path, key]" />
      <SettingRows :rows="rows" />
      <div class="actions">
        <Button
          variant="secondary"
          size="sm"
          :disabled="disabled"
          :aria-label="t('settings.source.roof.copyNamed', { name })"
          @click="emit('copy', name)"
          ><HugeiconsIcon :icon="Copy01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.roof.copy")
          }}</Button
        >
        <Button
          variant="text"
          size="sm"
          :disabled="disabled"
          :aria-label="t('settings.entry.remove', { name })"
          @click="emit('remove')"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.entry.remove")
          }}</Button
        >
      </div>
    </CollapsiblePanel>
  </Collapsible>
</template>
<style scoped>
.side {
  min-width: 0;
  border: 1px solid var(--outline-variant);
  border-radius: 12px;
}
.head {
  position: relative;
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px;
  padding: 14px 16px;
}
h4 {
  font-size: 1rem;
  font-weight: 600;
  overflow-wrap: anywhere;
}
.named {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
}
/* The whole head opens the side. */
.toggle::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: 12px;
}
.toggle:focus-visible {
  outline: none;
}
.toggle:focus-visible::after {
  outline: 3px solid var(--ring);
}
.chevron {
  width: 18px;
  height: 18px;
  color: var(--on-surface-variant);
}
.toggle[aria-expanded="true"] .chevron {
  rotate: 180deg;
}
.body {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 20px;
  padding: 2px 16px 16px;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
</style>
