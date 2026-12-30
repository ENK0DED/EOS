<script setup lang="ts">
/** A device, room or area: its name, the questions that come first, then all other settings. */
import { computed, nextTick, shallowRef, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon, PencilEdit02Icon } from "@hugeicons/core-free-icons";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import { Button } from "@/components/ui/button";
import { useSetting, useSettings } from "./context";
import { getAt } from "./draft";
import {
  firstQuestions,
  freeInverters,
  idFor,
  kindOfGroup,
  looseBatteries,
  longestName,
  namePath,
  nameValue,
  newEntry,
  removal,
  storedName,
  takenIds,
  useNames,
  usesOf,
} from "./entries";
import DeviceSensors from "./pickers/DeviceSensors.vue";
import { rowsOf } from "./rows";
import { keyField, nodeAt, type Path } from "./schema";
import SettingField from "./SettingField.vue";
import SettingRows from "./SettingRows.vue";

const props = defineProps<{ path: Path }>();
const emit = defineEmits<{ removed: [] }>();
const { t } = useI18n();
const page = useSettings();
const { draft, update } = page;
const { base, changed, error, disabled } = useSetting(() => props.path);
const { nameOf } = useNames(() => draft.value);
const group = computed(() => props.path.slice(0, -1));
const id = computed(() => props.path.at(-1)!);
const kind = computed(() => kindOfGroup(group.value));
const name = computed(() => nameOf(props.path));
const naming = computed(() => namePath(draft.value, props.path));

/** Until it is saved, the questions that count stay in front. */
const fresh = computed(() => base.value === undefined);
const first = computed(() => (fresh.value ? firstQuestions(group.value) : []));
const rows = computed(() => {
  const key = keyField(nodeAt(group.value) ?? {});
  return rowsOf(props.path, (path) => {
    const inside = path.slice(props.path.length).join("/");
    return inside === key || first.value.includes(inside);
  });
});

const renaming = shallowRef(false);
const card = useTemplateRef("card");
async function rename() {
  renaming.value = !renaming.value;
  await nextTick();
  card.value
    ?.querySelector<HTMLElement>(renaming.value ? ".naming input" : "[aria-expanded]")
    ?.focus();
}
const typed = computed(() => (naming.value ? getAt(draft.value, naming.value) : undefined));
/** An empty name goes away, so that the readable form of the id counts again. */
function setName(next: string) {
  const path = naming.value;
  if (!path) return;
  const value = next.trim() ? Array.from(next).slice(0, longestName).join("") : null;
  if (value !== null) return update(path, value);
  const { [id.value]: _gone, ...rest } = getAt(draft.value, path.slice(0, -1)) as object & {
    [id: string]: unknown;
  };
  update(path.slice(0, -1), rest);
}
/** The server refuses spaces at the ends. While typing they have to stay. */
const tidy = () => {
  if (naming.value && typeof typed.value === "string") update(naming.value, nameValue(typed.value));
};

const loose = computed(
  () => kind.value === "battery" && looseBatteries(draft.value).includes(id.value),
);
const inverters = ["devices", "inverters"];
const connect = (inverter: string) => update([...inverters, inverter, "battery_id"], id.value);
function createInverter() {
  const inverter = idFor(
    t("settings.source.kinds.inverter.one"),
    "inverter",
    takenIds(draft.value),
  );
  update([...inverters, inverter], {
    ...newEntry(inverters, inverter),
    battery_id: id.value,
  });
}

const removing = shallowRef(false);
const uses = computed(() =>
  removing.value
    ? usesOf(draft.value, props.path).map(({ use, entry }) =>
        t(`settings.source.uses.${use}`, { name: entry ? nameOf(entry) : "" }),
      )
    : [],
);
const consequences = computed(() =>
  [
    t("settings.source.entry.removeText"),
    ...(uses.value.length
      ? [
          `${t("settings.source.entry.usedBy")} ${uses.value.join("; ")}.`,
          t("settings.source.entry.letsGo"),
        ]
      : []),
  ].join(" "),
);
function remove() {
  emit("removed");
  for (const [path, value] of removal(draft.value, page.base.value, props.path))
    update(path, value);
}
</script>
<template>
  <article
    :id="'field-' + path.join('/')"
    ref="card"
    class="card"
    :data-changed="changed || undefined"
  >
    <div class="head">
      <div class="title">
        <h4>{{ name }}<span v-if="changed" class="dot" :title="t('settings.changed')" /></h4>
        <p class="hint">
          <template v-if="fresh">{{ t("settings.source.entry.fresh") }} · </template
          >{{ t("settings.source.entry.id") }} <code>{{ id }}</code>
        </p>
      </div>
      <div class="actions">
        <Button
          v-if="naming"
          variant="ghost"
          size="sm"
          :disabled="disabled"
          :aria-expanded="renaming"
          :aria-label="t('settings.source.entry.renameNamed', { name })"
          @click="rename"
          ><HugeiconsIcon :icon="PencilEdit02Icon" :stroke-width="2" aria-hidden="true" />{{
            t(`settings.source.entry.${renaming ? "done" : "rename"}`)
          }}</Button
        >
        <Button
          variant="ghost"
          size="sm"
          :disabled="disabled"
          :aria-label="t('settings.entry.remove', { name })"
          @click="removing = true"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.entry.remove")
          }}</Button
        >
      </div>
    </div>
    <Field v-if="renaming && naming" class="naming" :disabled="disabled">
      <FieldLabel class="label">{{ t("settings.source.entry.name") }}</FieldLabel>
      <Input
        class="control"
        :value="typeof typed === 'string' ? typed : (storedName(draft, path) ?? '')"
        :maxlength="longestName"
        :placeholder="name"
        autocomplete="off"
        @value-change="setName"
        @blur="tidy"
      />
      <p class="hint">{{ t("settings.source.entry.idWhy") }}</p>
    </Field>
    <p v-if="error" class="problem" role="alert">{{ error }}</p>
    <div v-if="loose" class="callout loose">
      <p>{{ t("settings.source.entry.noInverter") }}</p>
      <div class="actions">
        <Button
          v-for="inverter in freeInverters(draft)"
          :key="inverter"
          variant="outline"
          size="sm"
          :disabled="disabled"
          @click="connect(inverter)"
          >{{
            t("settings.source.entry.connect", { name: nameOf([...inverters, inverter]) })
          }}</Button
        >
        <Button variant="outline" size="sm" :disabled="disabled" @click="createInverter">{{
          t("settings.source.entry.newInverter")
        }}</Button>
      </div>
      <p class="hint">
        {{ t("settings.source.entry.newInverterHint", { page: t("settings.section.inverter") }) }}
      </p>
    </div>
    <section v-if="first.length" class="first">
      <h5>{{ t("settings.source.entry.first") }}</h5>
      <SettingField
        v-for="question in first"
        :key="question"
        :path="[...path, ...question.split('/')]"
      />
    </section>
    <SettingRows v-if="rows.length" :rows="rows" />
    <DeviceSensors v-if="path[0] === 'devices'" :path="path" />
    <ConfirmDialog
      v-model:open="removing"
      :title="t('settings.source.entry.removeTitle', { name })"
      :description="consequences"
      :confirm-label="t('settings.source.entry.remove')"
      danger
      :disabled="disabled"
      @confirm="remove"
    />
  </article>
</template>
<style scoped>
.card {
  display: grid;
  gap: 12px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--border);
  border-radius: 14px;
}
.head {
  display: flex;
  flex-wrap: wrap;
  align-items: flex-start;
  justify-content: space-between;
  gap: 4px 12px;
}
.title {
  min-width: 0;
}
h4 {
  font-size: 16px;
  font-weight: 660;
  overflow-wrap: anywhere;
}
h5 {
  font-size: 14px;
  font-weight: 650;
}
.dot {
  display: inline-block;
  width: 7px;
  height: 7px;
  margin-inline-start: 7px;
  border-radius: 50%;
  background: var(--sun);
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 8px;
}
.naming {
  display: grid;
  gap: 6px;
  max-width: 420px;
}
.label {
  font-size: 14px;
  font-weight: 620;
}
.loose {
  display: grid;
  gap: 8px;
}
.first {
  display: grid;
  gap: 20px;
}
code {
  font:
    12px/1.5 ui-monospace,
    "SFMono-Regular",
    Menlo,
    monospace;
}
</style>
