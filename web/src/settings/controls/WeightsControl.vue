<script setup lang="ts">
/** Numbers by name, each with what it means. A name without a number has its preset. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { entryAt, useCatalog } from "../catalog";
import { useSetting } from "../context";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { optionOf } = useCatalog();
const { value, disabled, fallback, set } = useSetting(() => props.path);
const plain = { factor: 1, unit: "", digits: 6 };
const stored = computed(() => (value.value ?? {}) as Readonly<Record<string, unknown>>);
const presets = computed(() => (fallback.value ?? {}) as Readonly<Record<string, unknown>>);
const known = computed(() => Object.keys(entryAt([...props.path, "*"]).options ?? {}));
const unknown = computed(() =>
  Object.keys(stored.value).filter((name) => !known.value.includes(name)),
);
/** The configuration also takes a number as text. */
const numberOf = (name: string) => {
  const item = stored.value[name];
  const number = typeof item === "string" && item.trim() ? Number(item) : item;
  return typeof number === "number" && Number.isFinite(number) ? number : null;
};
const wrong = (name: string) => name in stored.value && (numberOf(name) ?? -1) < 0;
function change(name: string, next: number | null) {
  const { [name]: _removed, ...rest } = stored.value;
  set(next === null ? rest : { ...stored.value, [name]: next });
}
</script>
<template>
  <ul class="weights">
    <li v-for="name in known" :key="name">
      <div>
        <b>{{ optionOf(path, name).label }}</b>
        <p class="hint">{{ optionOf(path, name).help }}</p>
      </div>
      <AmountInput
        :value="numberOf(name)"
        :unit="plain"
        :label="optionOf(path, name).label"
        :placeholder="String(presets[name] ?? '')"
        :invalid="wrong(name)"
        :disabled="disabled"
        @change="(next) => change(name, next)"
      />
      <p v-if="wrong(name)" class="problem" role="alert">
        {{ t("settings.control.weights.invalid") }}
      </p>
    </li>
    <li v-for="name in unknown" :key="name">
      <div>
        <code>{{ name }}: {{ stored[name] }}</code>
        <p class="hint">{{ t("settings.control.weights.unknown") }}</p>
      </div>
      <Button
        variant="ghost"
        size="sm"
        :disabled="disabled"
        :aria-label="t('settings.control.remove', { name })"
        @click="change(name, null)"
        ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("settings.entry.removeShort")
        }}</Button
      >
    </li>
  </ul>
</template>
<style scoped>
.weights {
  display: grid;
  gap: 14px;
}
.weights li {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 130px;
  align-items: center;
  gap: 4px 16px;
  font-size: 15px;
}
.problem {
  grid-column: 1 / -1;
}
code {
  font-size: 13px;
  overflow-wrap: anywhere;
}
@media (max-width: 520px) {
  .weights li {
    grid-template-columns: minmax(0, 1fr) 96px;
  }
}
</style>
