<script setup lang="ts">
/** A direction on a compass: one of eight, or exact degrees where the setting takes them. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Radio, RadioGroup } from "@ui-sdk/vue/radio";
import { useSetting } from "../context";
import type { Path } from "../schema";
import AmountInput from "./AmountInput.vue";
import { degreesOf, directionOf } from "./levels";
import { useWords } from "./words";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { direction } = useWords();
const { node, value, label, unit, error, disabled, fallback, set } = useSetting(() => props.path);
/** Some settings store the name of the direction, all others degrees clockwise from north. */
const named = computed(() => node.value.enum !== undefined);
const degreesIn = (stored: unknown): number | null =>
  typeof stored === "number" ? stored : typeof stored === "string" ? degreesOf(stored) : null;
const degrees = computed(() => degreesIn(value.value));
/** The hand also shows what applies without an entry, but paler. */
const hand = computed(() => degrees.value ?? degreesIn(fallback.value));
/** In the order of a square around the middle. */
const around = ["NW", "N", "NE", "W", null, "E", "SW", "S", "SE"] as const;
const chosen = computed(() =>
  degrees.value === null || degrees.value % 45 ? null : directionOf(degrees.value),
);
const choose = (next: string | null) => {
  if (next) set(named.value ? next : degreesOf(next));
};
</script>
<template>
  <div class="compass">
    <RadioGroup
      class="dial"
      :value="chosen"
      :disabled="disabled"
      :aria-label="label"
      @value-change="(next: string | null) => choose(next)"
    >
      <template v-for="point in around" :key="point ?? 'middle'">
        <Radio v-if="point" :value="point" :aria-label="t(`settings.control.compass.${point}`)">{{
          t(`settings.control.compass.short.${point}`)
        }}</Radio>
        <svg v-else viewBox="0 0 60 60" aria-hidden="true">
          <circle cx="30" cy="30" r="28" class="face" />
          <g
            v-if="hand !== null"
            :transform="`rotate(${hand} 30 30)`"
            :data-preset="degrees === null || undefined"
            class="hand"
          >
            <path d="M30 7 L38 24 H22 Z" />
            <rect x="19" y="26" width="22" height="16" rx="2" />
          </g>
        </svg>
      </template>
    </RadioGroup>
    <div class="exact">
      <b aria-live="polite">{{ hand === null ? t("settings.unset") : direction(hand) }}</b>
      <template v-if="!named">
        <AmountInput
          :value="value"
          :unit="unit"
          :label="t('settings.control.compass.degrees')"
          :placeholder="fallback === null ? undefined : String(fallback)"
          :invalid="Boolean(error)"
          :disabled="disabled"
          @change="set"
        />
        <p class="hint">{{ t("settings.control.compass.hint") }}</p>
      </template>
    </div>
  </div>
</template>
<style scoped>
.compass {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 16px 28px;
}
.dial {
  display: grid;
  grid-template-columns: repeat(3, 56px);
  grid-auto-rows: 56px;
  gap: 4px;
}
.dial :deep([role="radio"]) {
  width: 48px;
  height: 48px;
  place-self: center;
  border-radius: 50%;
  background: var(--secondary-container);
  font-size: 1rem;
  font-weight: 600;
  color: var(--on-secondary-container);
  cursor: pointer;
}
.dial :deep([role="radio"]:not([data-disabled]):hover) {
  background: color-mix(in oklab, var(--on-secondary-container) 8%, var(--secondary-container));
}
.dial :deep([role="radio"]:not([data-disabled]):active) {
  background: color-mix(in oklab, var(--on-secondary-container) 16%, var(--secondary-container));
}
.dial :deep([role="radio"][data-checked]:is(*, :hover, :active)) {
  background: var(--primary);
  color: var(--on-primary);
}
.dial :deep([role="radio"])[data-disabled] {
  opacity: 0.6;
  cursor: not-allowed;
}
.face {
  fill: var(--surface-container);
}
.hand {
  fill: var(--primary);
}
.hand[data-preset] {
  opacity: 0.35;
}
.exact {
  display: grid;
  flex: 1 1 200px;
  gap: 8px;
}
</style>
