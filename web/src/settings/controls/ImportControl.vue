<script setup lang="ts">
/** Own forecasts or prices as text, or the path of a file with them: explained, checked, previewed. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { BracesIcon } from "@hugeicons/core-free-icons";
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Input } from "@ui-sdk/vue/input";
import { Textarea } from "@ui-sdk/vue/textarea";
import { Button } from "@/components/ui/button";
import { useSetting } from "../context";
import type { Path } from "../schema";
import { exampleFor, readImport, seriesFor } from "./importdata";
import { useWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { describe } = useWords();
const { entry, value, label, error, disabled, set, described } = useSetting(() => props.path);
const isFile = computed(() => entry.value.input === "import:file");
const text = computed(() => (typeof value.value === "string" ? value.value : ""));
const series = computed(() => seriesFor(props.path));
const example = computed(() => exampleFor(series.value));
const reading = computed(() =>
  isFile.value || text.value.trim() === "" ? null : readImport(text.value, series.value),
);
const wrong = computed(() => reading.value !== null && "problem" in reading.value);
const change = (next: string) => set(next === "" ? null : next);
const unitText = (unit: string) =>
  unit === "amount/Wh" ? t("settings.control.import.perWh") : unit;
</script>
<template>
  <Input
    v-if="isFile"
    class="control"
    :value="text"
    placeholder="/data/forecast.json"
    spellcheck="false"
    autocomplete="off"
    :aria-label="label"
    :aria-invalid="error ? true : undefined"
    :aria-describedby="described"
    :disabled="disabled"
    @value-change="change"
  />
  <template v-else>
    <Textarea
      class="control text"
      rows="5"
      spellcheck="false"
      :value="text"
      :aria-label="label"
      :aria-invalid="wrong || error ? true : undefined"
      :aria-describedby="described"
      :disabled="disabled"
      @value-change="change"
    />
    <!-- The row says it when the text cannot be read at all. -->
    <p v-if="reading && !error" :class="wrong ? 'problem' : 'status'" aria-live="polite">
      {{ describe(path, text) }}
    </p>
    <Button
      v-if="text.trim() === ''"
      variant="secondary"
      size="sm"
      class="justify-self-start"
      :disabled="disabled"
      @click="set(example)"
      ><HugeiconsIcon :icon="BracesIcon" :stroke-width="2" aria-hidden="true" />{{
        t("settings.control.import.example")
      }}</Button
    >
  </template>
  <div class="explain">
    <b>{{ t(`settings.control.import.${isFile ? "whatFile" : "what"}`) }}</b>
    <p class="hint">{{ t("settings.control.import.list") }}</p>
    <ul>
      <li v-for="item in series" :key="item.key">
        <code>{{ item.key }}</code>
        <span class="hint"
          >{{ t(`settings.control.import.names.${item.key}`) }}, {{ unitText(item.unit) }}</span
        >
      </li>
    </ul>
    <p class="hint">{{ t("settings.control.import.options") }}</p>
    <template v-if="isFile">
      <p class="hint">{{ t("settings.control.import.exampleFile") }}</p>
      <pre>{{ example }}</pre>
      <p class="hint">{{ t("settings.control.import.fileHint") }}</p>
    </template>
  </div>
</template>
<style scoped>
@media (width >= 600px) {
  .text {
    font-size: 0.875rem;
  }
}
.text {
  min-height: 96px;
  padding: 8px 12px;
  resize: vertical;
  font-family: ui-monospace, "SFMono-Regular", Menlo, monospace;
}
.explain {
  display: grid;
  gap: 6px;
  min-width: 0;
  font-size: 0.875rem;
}
.explain li {
  display: flex;
  flex-wrap: wrap;
  gap: 0 10px;
  padding-block: 2px;
}
code,
pre {
  font-size: 0.875rem;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}
pre {
  margin: 0;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--surface-container);
}
</style>
