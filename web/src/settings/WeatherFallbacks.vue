<script setup lang="ts">
/** The weather services to ask in turn when the chosen one fails. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Add01Icon,
  ArrowUp01Icon,
  ArrowDown01Icon,
  Delete02Icon,
} from "@hugeicons/core-free-icons";
import IconButton from "@/components/IconButton.vue";
import { Button } from "@/components/ui/button";
import { useCatalog } from "./catalog";
import { useSetting, useSettings } from "./context";
import { getAt } from "./draft";
import { resolve, type Path } from "./schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { optionOf } = useCatalog();
const { draft } = useSettings();
const { node, value, disabled, set } = useSetting(() => props.path);
const providers = computed(() => (Array.isArray(value.value) ? value.value.map(String) : []));
const options = computed(() => resolve(node.value.items ?? {}).enum?.map(String) ?? []);
const primary = computed(() => getAt(draft.value, ["weather", "provider"]));
const available = computed(() =>
  options.value.filter((id) => id !== primary.value && !providers.value.includes(id)),
);
const nameOf = (id: string) => optionOf(props.path, id).label;

function move(name: string, index: number) {
  const order = providers.value.filter((provider) => provider !== name);
  order.splice(index, 0, name);
  set(order);
}
</script>

<template>
  <div class="grid gap-3 text-sm">
    <p v-if="!primary || !options.includes(String(primary))" class="muted">
      {{ t("settings.weather.inactive") }}
    </p>
    <ol v-if="providers.length" class="divide-y" aria-live="polite">
      <li v-for="(name, index) in providers" :key="name" class="flex items-center gap-1 py-1">
        <span class="muted me-1 tabular-nums">{{ index + 1 }}.</span>
        <span class="grow font-semibold wrap-anywhere"
          >{{ nameOf(name) }}
          <span v-if="name === primary" class="hint block font-normal">{{
            t("settings.weather.primary")
          }}</span>
        </span>
        <IconButton
          variant="ghost"
          size="icon"
          :label="t('settings.weather.up', { name: nameOf(name) })"
          :disabled="disabled || index === 0"
          @click="move(name, index - 1)"
          ><HugeiconsIcon :icon="ArrowUp01Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
        <IconButton
          variant="ghost"
          size="icon"
          :label="t('settings.weather.down', { name: nameOf(name) })"
          :disabled="disabled || index === providers.length - 1"
          @click="move(name, index + 1)"
          ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
        <IconButton
          variant="ghost"
          size="icon"
          :label="t('settings.entry.remove', { name: nameOf(name) })"
          :disabled="disabled"
          @click="set(providers.toSpliced(index, 1))"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
      </li>
    </ol>
    <p v-else class="muted">{{ t("settings.weather.empty") }}</p>
    <div v-if="available.length" class="flex flex-wrap gap-2">
      <Button
        v-for="name in available"
        :key="name"
        variant="secondary"
        :disabled="disabled"
        @click="set([...providers, name])"
      >
        <HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />
        {{ t("settings.weather.add", { name: nameOf(name) }) }}
      </Button>
    </div>
  </div>
</template>
