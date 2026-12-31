<script setup lang="ts">
/**
 * Choose entities of Home Assistant by name, room or device. The fitting ones come first. Without
 * a list from Home Assistant, the entity ID is entered as text.
 */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useIntervalFn, useNow } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Add01Icon,
  Delete02Icon,
  FilterHorizontalIcon,
  RefreshCwIcon,
  Unlink04Icon,
} from "@hugeicons/core-free-icons";
import { Input } from "@ui-sdk/vue/input";
import type { HomeAssistantEntity } from "@/api";
import SearchInput from "@/components/SearchInput.vue";
import IconButton from "@/components/IconButton.vue";
import { Button } from "@/components/ui/button";
import {
  finds,
  fitting,
  isOld,
  isSilent,
  useHomeAssistant,
  type Purpose,
  type Wish,
} from "../home";
import HomeStatus from "./HomeStatus.vue";
import PickList, { type Pick } from "./PickList.vue";
import { useReading } from "./reading";

const {
  chosen,
  purpose = "any",
  label,
  wish = {},
  multiple = false,
  disabled = false,
  fixed = false,
} = defineProps<{
  chosen: readonly string[];
  purpose?: Purpose;
  /** The name of the setting, for the search field and the list. */
  label: string;
  wish?: Wish;
  multiple?: boolean;
  disabled?: boolean;
  /** The setting cannot be empty. */
  fixed?: boolean;
}>();
const emit = defineEmits<{ choose: [ids: string[], entity?: HomeAssistantEntity] }>();
const { t } = useI18n();
const { state, home, load } = useHomeAssistant();
const reading = useReading();
const now = useNow({ scheduler: (tick) => useIntervalFn(tick, 30_000) });

const query = shallowRef("");
const all = shallowRef(false);
/** Chosen when the list opened. They stay on top, and nothing moves on a click. */
const first = chosen;
const entities = computed(() => home.value?.entities ?? []);
const known = computed(() => new Map(entities.value.map((entity) => [entity.entity_id, entity])));
const fits = computed(() => fitting(purpose, entities.value, wish).map(({ entity }) => entity));

const listed = computed(() => {
  const words = query.value.trim();
  const fit = new Set(fits.value);
  const others = all.value ? entities.value.filter((entity) => !fit.has(entity)) : [];
  const found = [...fits.value, ...others].filter(
    (entity) => !first.includes(entity.entity_id) && (words === "" || finds(entity, words)),
  );
  // What is chosen stays in view, whatever the search says.
  const missing = chosen.filter(
    (id) => !first.includes(id) && !found.some((entity) => entity.entity_id === id),
  );
  return [...new Set([...first, ...missing, ...found.map((entity) => entity.entity_id)])];
});
const others = computed(() => entities.value.length - fits.value.length);
/** Nothing in the list fits the search. A chosen entry stays there also without a match. */
const nothing = computed(() => {
  const words = query.value.trim();
  return (
    words !== "" &&
    !listed.value.some((id) => {
      const entity = known.value.get(id);
      return entity ? finds(entity, words) : id.includes(words);
    })
  );
});

function warningOf(entity: HomeAssistantEntity) {
  if (isSilent(entity)) return t("settings.picker.state.unavailable");
  return isOld(entity, purpose, now.value.getTime()) ? t("settings.picker.old") : undefined;
}
const items = computed(() =>
  listed.value.map((id): Pick => {
    const entity = known.value.get(id);
    if (!entity) return { value: id, label: id, warning: t("settings.picker.gone") };
    const { name, area, device, integration } = entity;
    // A name often begins with that of the device.
    const place = [area, device === name ? null : device, integration];
    const silent = isSilent(entity);
    return {
      value: id,
      label: name,
      help: [...place, silent ? null : reading.age(entity, now.value.getTime())]
        .filter(Boolean)
        .join(", "),
      detail: silent ? undefined : reading.value(entity),
      warning: warningOf(entity),
      note: wish.known?.includes(id) ? t("settings.picker.dashboard") : undefined,
      code: id,
    };
  }),
);
function choose(ids: string[]) {
  // One list in the order of the choice. The first meter stays the first.
  const kept = chosen.filter((id) => ids.includes(id));
  const added = ids.filter((id) => !chosen.includes(id));
  emit("choose", multiple ? [...kept, ...added] : ids, known.value.get(added[0] ?? ids[0] ?? ""));
}

// Without a list: one text field for each entity ID. An empty one is not stored.
const extra = shallowRef(false);
const fields = computed(() => (extra.value || chosen.length === 0 ? [...chosen, ""] : chosen));
const valid = (id: string) => id === "" || /^[a-z_]+\.[a-z0-9_]+$/.test(id);
function write(index: number, text: string) {
  const next = [...fields.value];
  next[index] = text.trim();
  if (index >= chosen.length && next[index]) extra.value = false;
  emit("choose", next.filter(Boolean));
}
const drop = (index: number) =>
  emit(
    "choose",
    chosen.filter((_, position) => position !== index),
  );
</script>
<template>
  <div class="picker">
    <template v-if="state === 'ready'">
      <SearchInput
        v-model="query"
        :placeholder="t('settings.picker.search')"
        :aria-label="t('settings.picker.searchIn', { name: label })"
        autocomplete="off"
      />
      <PickList
        :items="items"
        :chosen="chosen"
        :label="label"
        :multiple="multiple"
        :disabled="disabled"
        @choose="choose"
      />
      <p class="muted empty:hidden" role="status">
        {{
          nothing
            ? t("settings.picker.noMatch")
            : listed.length === 0
              ? t("settings.picker.noFit")
              : ""
        }}
      </p>
      <p v-if="others > 0" class="hint flex flex-wrap items-baseline gap-x-1">
        <template v-if="!all">{{ t("settings.picker.others", { n: others }) }} </template>
        <Button variant="text" size="wrap" @click="all = !all"
          ><HugeiconsIcon :icon="FilterHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
            t(all ? "settings.picker.onlyFitting" : "settings.picker.showAll")
          }}</Button
        >
      </p>
      <div class="actions">
        <Button
          v-if="!multiple && chosen.length && !fixed"
          variant="secondary"
          size="sm"
          :disabled="disabled"
          @click="emit('choose', [])"
          ><HugeiconsIcon :icon="Unlink04Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.picker.remove")
          }}</Button
        >
        <Button variant="text" size="sm" @click="load"
          ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.picker.reload")
          }}</Button
        >
      </div>
    </template>
    <template v-else>
      <HomeStatus />
      <div v-for="(id, index) in fields" :key="index" class="text">
        <Input
          class="control"
          :value="id"
          :aria-label="t('settings.picker.entityId', { name: label })"
          :aria-invalid="valid(id) ? undefined : true"
          :disabled="disabled"
          placeholder="sensor."
          autocomplete="off"
          spellcheck="false"
          @value-change="(next: string) => write(index, next)"
        />
        <IconButton
          v-if="multiple && index < chosen.length"
          variant="ghost"
          size="icon"
          :disabled="disabled"
          :label="t('settings.picker.removeId', { name: id })"
          @click="drop(index)"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
      </div>
      <p v-if="!fields.every(valid)" class="problem" role="alert">
        {{ t("settings.picker.idForm") }}
      </p>
      <Button
        v-if="multiple && chosen.length"
        variant="secondary"
        size="sm"
        class="justify-self-start"
        :disabled="disabled || extra"
        @click="extra = true"
        ><HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.picker.addId")
        }}</Button
      >
    </template>
  </div>
</template>
<style scoped>
.picker {
  display: grid;
  gap: 8px;
  min-width: 0;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.text {
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 8px;
}
</style>
