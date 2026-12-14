<script setup lang="ts">
import { computed, inject, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Add01Icon,
  ArrowUp01Icon,
  ArrowDown01Icon,
  Delete02Icon,
} from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";

const props = defineProps<{
  providers: readonly string[];
  options: readonly string[];
  disabled: boolean;
}>();
const emit = defineEmits<{ update: [providers: string[]] }>();
const { t } = useI18n();
const primary = inject<Ref<string | null | undefined>>("weatherProvider");
const available = computed(() =>
  props.options.filter((name) => name !== primary?.value && !props.providers.includes(name)),
);

function move(name: string, index: number) {
  const order = props.providers.filter((provider) => provider !== name);
  order.splice(index, 0, name);
  emit("update", order);
}
</script>

<template>
  <div class="grid gap-3 text-sm">
    <p v-if="!primary || !options.includes(primary)" class="muted">
      {{ t("settings.weather.inactive") }}
    </p>
    <ol v-if="providers.length" class="divide-y" aria-live="polite">
      <li v-for="(name, index) in providers" :key="name" class="flex items-center gap-1 py-1">
        <span class="muted me-1 tabular-nums">{{ index + 1 }}.</span>
        <span class="grow font-semibold wrap-anywhere"
          >{{ name }}
          <span v-if="name === primary" class="block muted font-normal">{{
            t("settings.weather.primary")
          }}</span>
        </span>
        <Button
          variant="ghost"
          size="icon"
          :aria-label="t('settings.weather.up', { name })"
          :disabled="disabled || index === 0"
          @click="move(name, index - 1)"
          ><HugeiconsIcon :icon="ArrowUp01Icon" :stroke-width="2" aria-hidden="true"
        /></Button>
        <Button
          variant="ghost"
          size="icon"
          :aria-label="t('settings.weather.down', { name })"
          :disabled="disabled || index === providers.length - 1"
          @click="move(name, index + 1)"
          ><HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true"
        /></Button>
        <Button
          variant="ghost"
          size="icon"
          :aria-label="t('settings.entry.remove', { name })"
          :disabled="disabled"
          @click="emit('update', providers.toSpliced(index, 1))"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true"
        /></Button>
      </li>
    </ol>
    <p v-else class="muted">{{ t("settings.weather.empty") }}</p>
    <div v-if="available.length" class="flex flex-wrap gap-2">
      <Button
        v-for="name in available"
        :key="name"
        variant="outline"
        :disabled="disabled"
        @click="emit('update', [...providers, name])"
      >
        <HugeiconsIcon :icon="Add01Icon" :stroke-width="2" aria-hidden="true" />
        {{ t("settings.weather.add", { name }) }}
      </Button>
    </div>
  </div>
</template>
