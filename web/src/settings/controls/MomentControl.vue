<script setup lang="ts">
/** A time of day, a date, or both in the time zone of the home. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Input } from "@ui-sdk/vue/input";
import { Button } from "@/components/ui/button";
import { useHomeZone, useSetting, useSettings } from "../context";
import { getAt } from "../draft";
import type { Path } from "../schema";
import { localOf, storedMoment } from "./moments";
import { clockOf, clockText } from "./windows";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { draft } = useSettings();
const zone = useHomeZone();
const { node, entry, value, base, label, error, disabled, set, described } = useSetting(
  () => props.path,
);
const type = computed(() =>
  entry.value.input === "time" ? "time" : entry.value.input === "date" ? "date" : "datetime-local",
);
const shown = computed(() => {
  if (type.value === "datetime-local") return localOf(value.value, zone.value);
  if (type.value === "date") return String(value.value ?? "").slice(0, 10);
  const clock = clockOf(value.value);
  return clock === null ? "" : clockText(clock);
});
/** The other end of an absence: both are stored in the same form. */
const partner = computed(() => {
  const other = { start: "end", end: "start" }[props.path.at(-1) ?? ""];
  return other && getAt(draft.value, [...props.path.slice(0, -1), other]);
});
function change(next: string) {
  if (next === shown.value) return;
  if (!next) return node.value.nullable ? set(null) : undefined;
  const same = typeof base.value === "string" && clockOf(base.value) === clockOf(next);
  set(
    type.value === "datetime-local"
      ? storedMoment(next, zone.value, base.value, partner.value)
      : type.value === "time" && same
        ? base.value
        : next,
  );
}
</script>
<template>
  <div class="moment">
    <Input
      class="control"
      :type="type"
      :value="shown"
      :aria-label="label"
      :aria-invalid="error ? true : undefined"
      :aria-describedby="described"
      :disabled="disabled"
      @value-change="change"
    />
    <Button v-if="node.nullable && value" variant="text" :disabled="disabled" @click="set(null)"
      ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />{{
        t("settings.control.clear")
      }}</Button
    >
  </div>
  <p v-if="type === 'datetime-local'" class="hint">{{ t("settings.control.zone", { zone }) }}</p>
</template>
<style scoped>
.moment {
  display: flex;
  container: moment / inline-size;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.control {
  flex: 1 1 200px;
  max-width: 260px;
}
/* Room for the date, the time and the button of the calendar. */
.control[type="datetime-local"] {
  flex-basis: 16.25rem;
  max-width: 16.25rem;
}
/* Smaller text keeps the button in a narrower field. */
@container moment (width < 15.75rem) {
  .control[type="datetime-local"] {
    --field-side: 11px;
    font-size: 0.875rem;
  }
}
</style>
