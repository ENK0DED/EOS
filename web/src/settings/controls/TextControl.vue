<script setup lang="ts">
/** A free text. An empty one counts as not set where the setting allows it. */
import { useI18n } from "vue-i18n";
import { Input } from "@ui-sdk/vue/input";
import { useSetting } from "../context";
import type { Path } from "../schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { id, node, value, label, error, disabled, fallback, set } = useSetting(() => props.path);
</script>
<template>
  <Input
    class="control"
    :value="typeof value === 'string' ? value : ''"
    :aria-label="label"
    :aria-invalid="error ? true : undefined"
    :aria-describedby="`help-${id} error-${id}`"
    :disabled="disabled"
    :placeholder="
      typeof fallback === 'string' && fallback
        ? fallback
        : node.nullable
          ? t('settings.unset')
          : undefined
    "
    autocomplete="off"
    @value-change="(next: string) => set(next === '' && node.nullable ? null : next)"
  />
</template>
