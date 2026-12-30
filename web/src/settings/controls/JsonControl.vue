<script setup lang="ts">
/** The last resort for a value this page has no control for: its text as JSON. */
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { Textarea } from "@ui-sdk/vue/textarea";
import { useSetting, useSettings } from "../context";
import { deepEqual } from "../draft";
import type { Path } from "../schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { jsonDrafts } = useSettings();
const { value, label, disabled, set } = useSetting(() => props.path);
const invalid = computed(() => jsonDrafts.text(props.path));
// Keep the caret stable while typing valid JSON. Only format it on blur.
const editing = shallowRef<string>();
const text = computed(
  () =>
    editing.value ??
    invalid.value ??
    (value.value === null || value.value === undefined ? "" : JSON.stringify(value.value, null, 2)),
);
function edit(next: string) {
  editing.value = next;
  let parsed: unknown;
  try {
    parsed = next.trim() === "" ? null : JSON.parse(next);
  } catch {
    jsonDrafts.change(props.path, next);
    return;
  }
  jsonDrafts.change(props.path);
  if (!deepEqual(parsed, value.value)) set(parsed);
}
</script>
<template>
  <Textarea
    class="control code"
    rows="4"
    spellcheck="false"
    :value="text"
    :aria-label="label"
    :aria-invalid="invalid !== undefined ? true : undefined"
    :disabled="disabled"
    @value-change="edit"
    @blur="editing = undefined"
  />
  <p v-if="invalid !== undefined" class="problem" role="alert">
    {{ t("settings.problem.json") }}
  </p>
  <p v-else class="hint">{{ t("settings.json") }}</p>
</template>
<style scoped>
.code {
  min-height: 72px;
  padding: 9px 12px;
  resize: vertical;
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
}
@media (min-width: 640px) {
  .code {
    font-size: 14px;
  }
}
</style>
