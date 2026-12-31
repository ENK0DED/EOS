<script setup lang="ts">
/** Add a device, room or area by the name people call it. */
import { computed, nextTick, shallowRef, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon, Cancel01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { Button } from "@/components/ui/button";
import { useSettings } from "./context";
import { idFor, longestName, takenIds, type EntryKind } from "./entries";

const props = defineProps<{ kind: EntryKind; disabled: boolean }>();
const emit = defineEmits<{ create: [id: string, name: string] }>();
const { t } = useI18n();
const { draft } = useSettings();
const naming = shallowRef(false);
const name = shallowRef("");
const id = computed(() => idFor(name.value, props.kind, takenIds(draft.value)));
const part = useTemplateRef("part");
async function show(next: boolean) {
  naming.value = next;
  name.value = "";
  await nextTick();
  part.value?.querySelector<HTMLElement>(next ? "input" : "button")?.focus();
}
function create() {
  if (props.disabled || !name.value.trim()) return;
  emit("create", id.value, name.value);
  naming.value = false;
  name.value = "";
}
</script>
<template>
  <div ref="part">
    <Button v-if="!naming" variant="secondary" :disabled="disabled" @click="show(true)"
      ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
        t(`settings.source.kinds.${kind}.add`)
      }}</Button
    >
    <form v-else class="new" @submit.prevent="create" @keydown.esc="show(false)">
      <Field class="naming" :disabled="disabled">
        <FieldLabel>{{ t("settings.source.entry.nameNew") }}</FieldLabel>
        <Input
          class="control"
          :value="name"
          :maxlength="longestName"
          autocomplete="off"
          :placeholder="t(`settings.source.kinds.${kind}.example`)"
          @value-change="(next: string) => (name = next)"
        />
        <p v-if="name.trim()" class="hint">
          {{ t("settings.source.entry.idWill") }} <code>{{ id }}</code>.
          {{ t("ui.tally", { n: name.length, limit: longestName }) }}
        </p>
        <p v-else class="hint">
          {{ t("settings.source.entry.nameHint", { n: longestName }) }}
        </p>
      </Field>
      <div class="actions">
        <Button type="submit" :disabled="disabled || !name.trim()"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.entry.create")
          }}</Button
        >
        <Button variant="text" @click="show(false)"
          ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.entry.cancel")
          }}</Button
        >
      </div>
    </form>
  </div>
</template>
<style scoped>
.new {
  display: grid;
  gap: 12px;
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid var(--outline-variant);
  border-radius: 12px;
}
/* The panel around it is frame enough on a phone. */
@media (width < 600px) {
  .new {
    padding: 16px 0 0;
    border-width: 1px 0 0;
    border-radius: 0;
  }
}
.naming {
  display: grid;
  gap: 6px;
  max-width: 420px;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
code {
  font:
    0.75rem/1.5 ui-monospace,
    "SFMono-Regular",
    Menlo,
    monospace;
}
</style>
