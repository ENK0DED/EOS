<script setup lang="ts">
/** The entity of Home Assistant that decides a setting. The server takes its value as it is. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Message } from "@/components/ui/message";
import { entryAt } from "../catalog";
import { useSetting, useSettings } from "../context";
import { getAt } from "../draft";
import { entityNamed } from "../entities";
import { isSilent, numberOf, type Purpose } from "../home";
import { kindOf, nodeAt, resolve, type Path } from "../schema";
import { durationUnit } from "../units";
import EntityPicker from "./EntityPicker.vue";
import { settingLinksPath } from "../measurements";
import { usePickerWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { value, disabled } = useSetting(() => props.path);
const { draft, update } = useSettings();
const { place } = usePickerWords();
const target = computed(() => props.path.at(-1)!.split("/"));
const node = computed(() => resolve(nodeAt(target.value) ?? {}));
const known = computed(() => nodeAt(target.value) !== undefined);
const purpose = computed<Purpose>(() => {
  const kind = kindOf(node.value);
  if (kind === "boolean") return "switch";
  return kind === "number" || kind === "integer" ? "number" : "any";
});
/** The unit the configuration stores, which is not always the one the page shows. */
const unit = computed(() => {
  const entry = entryAt(target.value);
  const duration = durationUnit(entry);
  if (duration) return { s: "s", min: "min", h: "h", days: "d" }[duration];
  const share = (node.value.max ?? node.value.xmax ?? 100) <= 1;
  const units = { power: "W", energy: "Wh", temperature: "°C", percent: share ? "1" : "%" };
  return units[(entry.input ?? "") as keyof typeof units] ?? entry.unit;
});
const wanted = computed(() =>
  unit.value === "1" ? t("settings.picker.linkedSettings.factor") : (unit.value ?? ""),
);
const chosen = computed(() =>
  typeof value.value === "string" && value.value ? [value.value] : [],
);
const problem = computed(() => {
  const entity = chosen.value[0] ? entityNamed(chosen.value[0]) : undefined;
  if (!entity || isSilent(entity)) return undefined;
  const { name } = entity;
  if (purpose.value === "number" && numberOf(entity) === null)
    return t("settings.picker.doubt.words", { name });
  if (!unit.value || !entity.unit || entity.unit === unit.value) return undefined;
  return t("settings.picker.linkedSettings.mismatch", {
    name,
    unit: entity.unit,
    wanted: wanted.value,
  });
});
function choose([id]: readonly string[]) {
  if (id !== undefined) return update(props.path, id);
  const { [props.path.at(-1)!]: _gone, ...rest } = (getAt(draft.value, settingLinksPath) ??
    {}) as Record<string, unknown>;
  update(settingLinksPath, Object.keys(rest).length ? rest : null);
}
</script>
<template>
  <p v-if="!known" class="problem">{{ t("settings.picker.linkedSettings.unknown") }}</p>
  <p v-else-if="unit" class="hint">
    {{ t("settings.picker.linkedSettings.unit", { unit: wanted }) }}
  </p>
  <EntityPicker
    :chosen="chosen"
    :purpose="purpose"
    :label="known ? place(target) : path.at(-1)!"
    :disabled="disabled"
    @choose="choose"
  />
  <Message v-if="problem" role="status" tone="warning">{{ problem }}</Message>
</template>
