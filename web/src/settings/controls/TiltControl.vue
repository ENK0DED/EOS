<script setup lang="ts">
/** How steep something lies, as a drawing, in degrees and in words. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting } from "../context";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import ToggleRow from "./ToggleRow.vue";
import { tiltKind } from "./levels";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { value, label, unit, error, disabled, fallback, set } = useSetting(() => props.path);
const tilt = computed(() => (typeof value.value === "number" ? value.value : null));
const shown = computed(
  () => tilt.value ?? (typeof fallback.value === "number" ? fallback.value : null),
);
const presets = computed(() =>
  [0, 15, 30, 45, 90].map((degrees) => ({
    value: String(degrees),
    label:
      degrees === 0
        ? t("settings.control.tilt.pickFlat")
        : degrees === 90
          ? t("settings.control.tilt.pickWall")
          : `${degrees}°`,
  })),
);
const end = computed(() => {
  const angle = (Math.min(90, Math.max(0, shown.value ?? 0)) * Math.PI) / 180;
  return `${14 + 62 * Math.cos(angle)} ${72 - 62 * Math.sin(angle)}`;
});
</script>
<template>
  <div class="tilt">
    <svg viewBox="0 0 96 80" aria-hidden="true" class="drawing">
      <path d="M4 74 H92" class="ground" />
      <path
        v-if="shown !== null"
        :d="`M14 72 L${end}`"
        class="panel"
        :data-preset="tilt === null || undefined"
      />
    </svg>
    <div class="exact">
      <b aria-live="polite">{{
        shown === null ? t("settings.unset") : t(`settings.control.tilt.${tiltKind(shown)}`)
      }}</b>
      <ToggleRow
        :label="t('settings.control.tilt.presets')"
        :options="presets"
        :chosen="tilt === null ? [] : [String(tilt)]"
        single
        :disabled="disabled"
        @choose="([next]) => next !== undefined && set(Number(next))"
      />
      <AmountInput
        :value="value"
        :unit="unit"
        :label="label"
        :placeholder="fallback === null ? undefined : String(fallback)"
        :invalid="Boolean(error)"
        :disabled="disabled"
        @change="set"
      />
    </div>
  </div>
</template>
<style scoped>
.tilt {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px 28px;
}
.drawing {
  width: 132px;
}
.ground,
.panel {
  fill: none;
  stroke: var(--control-edge);
  stroke-width: 2;
  stroke-linecap: round;
}
.panel {
  stroke: var(--primary);
  stroke-width: 6;
}
.panel[data-preset] {
  opacity: 0.35;
}
.exact {
  display: grid;
  flex: 1 1 220px;
  gap: 8px;
}
</style>
