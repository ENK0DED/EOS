<script setup lang="ts">
/**
 * Which sensor measures this? One answer writes everything that belongs to it, see
 * `measurements.ts`. Without a sensor in Home Assistant, another program can send the value.
 */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Unlink04Icon } from "@hugeicons/core-free-icons";
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Field, FieldDescription, FieldError, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import type { HomeAssistantEntity } from "@/api";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useCatalog } from "../catalog";
import { useSetting, useSettings } from "../context";
import ChoiceCards from "../controls/ChoiceCards.vue";
import TextControl from "../controls/TextControl.vue";
import { useDescribe } from "../describe";
import { deepEqual, getAt } from "../draft";
import { entityNamed } from "../entities";
import { isSilent, numberOf } from "../home";
import {
  arrivalOf,
  choose,
  clear,
  disconnect,
  entityOf,
  guardLimit,
  keyProblem,
  linkOf,
  linksPath,
  receive,
  slotAt,
  usesOf,
  type Edit,
} from "../measurements";
import type { Path } from "../schema";
import EntityPicker from "./EntityPicker.vue";
import SensorDoubt from "./SensorDoubt.vue";
import { wishOf } from "./wishes";
import { isIn, usePickerWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t, te } = useI18n();
const { labelOf } = useCatalog();
const { draft, update } = useSettings();
const { label: setting, disabled, value } = useSetting(() => props.path);
const { nameOf, usedAt, measured } = usePickerWords();
const describe = useDescribe();

const label = computed(() =>
  isIn(props.path, linksPath) ? measured(props.path.at(-1)!) : setting.value,
);
const slot = computed(() => slotAt(draft.value, props.path));
const entity = computed(() => entityOf(draft.value, slot.value?.key ?? null));
const apply = (edits: readonly Edit[]) => edits.forEach(([path, next]) => update(path, next));

const ways = computed(() => [
  { value: "entity", label: t("settings.picker.way.entity") },
  {
    value: "program",
    label: t("settings.picker.way.program"),
    help: t("settings.picker.way.programHint"),
  },
]);
const sent = () => slot.value?.path != null && Boolean(value.value) && entity.value === null;
const way = shallowRef(sent() ? "program" : "entity");
// The answer can also change elsewhere, for example with "Discard".
watch(entity, (id) => {
  if (id !== null) way.value = "entity";
});

/** Home Assistant still supplies what a program would send. */
const linked = computed(
  () => slot.value?.key != null && linkOf(draft.value, slot.value.key) !== null,
);

/** Chosen, but it cannot supply the value. Nothing is stored then. */
const refused = shallowRef<HomeAssistantEntity | null>(null);
function pick(ids: readonly string[], found?: HomeAssistantEntity) {
  if (!slot.value) return;
  refused.value = null;
  const [id] = ids;
  if (id === undefined) apply(clear(draft.value, slot.value));
  else if (found && !isSilent(found) && numberOf(found) === null) refused.value = found;
  else apply(choose(draft.value, slot.value, found ?? id));
}
const chosen = computed(() => (entity.value ? entityNamed(entity.value) : undefined));
function again() {
  if (slot.value && chosen.value) apply(choose(draft.value, slot.value, chosen.value, true));
}

/** The other settings that read the same value. */
const shared = computed(() => {
  if (!slot.value?.key) return [];
  const own = slot.value.path ?? [...linksPath, slot.value.key];
  const uses = usesOf(draft.value, slot.value.key).filter((use) => !deepEqual(use, own));
  return [...new Set(uses.map(usedAt))];
});

const guard = computed(() => {
  const path = value.value ? guardLimit(props.path) : null;
  const limit = path && getAt(draft.value, path);
  if (!path || limit == null) return null;
  // The limit has the unit of the sensor, and a charge level is stored from 0 to 1.
  const share = typeof limit === "number" && String(value.value).endsWith("-soc-factor");
  return {
    value: share ? `${Number((limit * 100).toPrecision(6))} %` : describe(path, limit),
    name: labelOf(path),
  };
});

/** The name a program uses, while it is not complete or not possible. */
const typed = shallowRef<string | null>(null);
const problem = computed(() => (typed.value ? keyProblem(typed.value) : null));
function store() {
  if (!slot.value || typed.value === null) return;
  const key = typed.value.trim();
  if (key !== "" && keyProblem(key)) return;
  typed.value = null;
  apply(key === "" ? clear(draft.value, slot.value) : receive(draft.value, slot.value, key));
}
const sends = computed(() => {
  if (!slot.value) return undefined;
  const yesNo = ["presence", "flag"].includes(slot.value.purpose);
  const unit = yesNo ? "flag" : arrivalOf(draft.value, slot.value).unit;
  const key = `settings.picker.program.sends.${unit}`;
  return te(key) ? t("settings.picker.program.unit", { wanted: t(key) }) : undefined;
});
</script>
<template>
  <TextControl v-if="!slot" :path="path" />
  <div v-else class="sensor">
    <ChoiceCards
      class="ways"
      :value="way"
      :options="ways"
      :label="t('settings.picker.way.label')"
      :disabled="disabled"
      @choose="(next) => (way = next)"
    />
    <template v-if="way === 'entity'">
      <EntityPicker
        :chosen="entity ? [entity] : []"
        :purpose="slot.purpose"
        :label="label"
        :wish="wishOf(path)"
        :disabled="disabled"
        @choose="pick"
      />
      <SensorDoubt v-if="refused" :entity="refused" :slot="slot" />
      <SensorDoubt
        v-else-if="chosen"
        :entity="chosen"
        :slot="slot"
        :renewable="slot.path !== null"
        @again="again"
      />
    </template>
    <Message v-else-if="entity && linked">
      <p>{{ t("settings.picker.program.linked", { name: nameOf(entity) }) }}</p>
      <template #actions>
        <Button
          variant="secondary"
          size="sm"
          class="justify-self-start"
          :disabled="disabled"
          @click="apply(disconnect(draft, slot.key!))"
          ><HugeiconsIcon :icon="Unlink04Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.picker.program.unlink")
          }}</Button
        >
      </template></Message
    >
    <Field v-else-if="slot.path" :invalid="problem ? true : undefined">
      <FieldLabel>{{ t("settings.picker.program.name") }}</FieldLabel>
      <Input
        class="control"
        :value="typed ?? slot.key ?? ''"
        placeholder=" "
        :disabled="disabled"
        autocomplete="off"
        spellcheck="false"
        @value-change="(next: string) => (typed = next)"
        @change="store"
      />
      <FieldDescription>{{ t("settings.picker.program.hint") }} {{ sends }}</FieldDescription>
      <FieldError v-if="problem === 'invalid'" match>{{
        t("settings.picker.program.invalid")
      }}</FieldError>
    </Field>
    <p v-else class="hint">
      {{ t("settings.picker.program.fixed") }} <code>{{ slot.key }}</code><br />{{ sends }}
    </p>
    <p v-if="guard" class="hint">{{ t("settings.picker.guard", guard) }}</p>
    <div v-if="shared.length" class="hint">
      {{ t("settings.picker.shared") }}
      <ul class="list-disc ps-5">
        <li v-for="use in shared" :key="use">{{ use }}</li>
      </ul>
    </div>
  </div>
</template>
<style scoped>
.sensor {
  display: grid;
  gap: 12px;
  min-width: 0;
}
.ways {
  grid-template-columns: repeat(auto-fit, minmax(min(240px, 100%), 1fr));
}
code {
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
  overflow-wrap: anywhere;
}
</style>
