<script setup lang="ts">
/** The sides of the roof with their panels. */
import { computed, nextTick, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Add01Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useCatalog } from "./catalog";
import { useSetting, useSettings } from "./context";
import { useDescribe } from "./describe";
import { getAt } from "./draft";
import { sideAdded, sideRemoved } from "./entries";
import type { Edit } from "./measurements";
import RoofSide from "./RoofSide.vue";
import type { Path } from "./schema";
import { planesUsed } from "./sections";
import { copyOfSide, newSide, totalPower } from "./sources";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { optionOf } = useCatalog();
const describe = useDescribe();
const { draft, update } = useSettings();
const { value, error, disabled, set } = useSetting(() => props.path);
const sides = computed(() => (Array.isArray(value.value) ? (value.value as unknown[]) : []));
const at = (index: number): Path => [...props.path, String(index)];
const total = computed(() => totalPower(sides.value));
const overview = computed(() => {
  const count = t("settings.source.roof.sides", { n: sides.value.length }, sides.value.length);
  if (!total.value) return count;
  const power = describe([...at(0), "peakpower"], total.value);
  return t("settings.source.roof.total", { sides: count, power });
});
const source = computed(() => getAt(draft.value, ["pvforecast", "provider"]));

const list = useTemplateRef("list");
/** Go to the side at the place, else to the button for a new one. */
async function show(index: number) {
  await nextTick();
  const place = list.value?.children[index] ?? list.value?.nextElementSibling;
  place?.querySelector<HTMLElement>("input, button")?.focus();
}
/** The connections belong to the place of a side, so they move with it. */
const connect = (edits: readonly Edit[]) =>
  edits.forEach(([path, value]) => void update(path, value));
function add(side: Record<string, unknown>, index: number) {
  connect(sideAdded(draft.value, index));
  set(sides.value.toSpliced(index, 0, side));
  void show(index);
}
function copy(index: number, name: string) {
  const next = t("settings.source.roof.copyOf", { name });
  add(copyOfSide(sides.value[index], next), index + 1);
}
function remove(index: number) {
  connect(sideRemoved(draft.value, index));
  set(sides.value.toSpliced(index, 1));
  void show(Math.max(0, index - 1));
}
</script>
<template>
  <div :id="'field-' + path.join('/')" class="roof">
    <Message v-if="!planesUsed(draft) && source && sides.length" tone="warning">
      {{
        t("settings.source.roof.unused", {
          name: optionOf([...path.slice(0, 1), "provider"], String(source)).label,
        })
      }}
    </Message>
    <p class="muted">{{ t("settings.source.roof.hint") }}</p>
    <p class="hint">{{ t("settings.source.roof.strings") }}</p>
    <p v-if="sides.length === 0">{{ t("settings.source.roof.empty") }}</p>
    <p v-else class="total">{{ overview }}</p>
    <div ref="list" class="sides">
      <RoofSide
        v-for="(_, index) in sides"
        :key="index"
        :path="at(index)"
        :index="index"
        @copy="(name) => copy(index, name)"
        @remove="remove(index)"
      />
    </div>
    <div>
      <Button variant="secondary" :disabled="disabled" @click="add(newSide(), sides.length)"
        ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.source.roof.add")
        }}</Button
      >
    </div>
    <Message v-if="error" role="alert" tone="error">{{ error }}</Message>
  </div>
</template>
<style scoped>
.roof,
.sides {
  display: grid;
  gap: 12px;
  min-width: 0;
}
.sides:empty {
  display: none;
}
.total {
  font-weight: 600;
}
</style>
