<script setup lang="ts">
/** The power of the panels on one roof side: in kilowatts, or as panels times watts. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import NumberField from "../NumberField.vue";
import { useSetting } from "../context";
import { useDescribe } from "../describe";
import { countProblem, modulesPower, wattsProblem } from "../modules";
import type { Path, Problem } from "../schema";
import Choices from "@/components/Choices.vue";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const describe = useDescribe();
const { value, label, unit, disabled, set } = useSetting(() => props.path);
const byModules = shallowRef(false);
const ways = computed(() => ["total", "modules"].map((way) => t(`settings.source.power.${way}`)));
const way = computed({
  get: () => ways.value[Number(byModules.value)]!,
  set: (next) => (byModules.value = next === ways.value[1]),
});
const count = shallowRef<number | null>(null);
const watts = shallowRef<number | null>(null);
const power = computed(() => modulesPower(count.value, watts.value));
const say = (problem: Problem | null) =>
  problem ? t(`settings.problem.${problem.code}`, problem) : undefined;
/** Only complete numbers count. Until then the stored power stays. */
watch(power, (next) => {
  if (next !== null) set(next);
});
/** Somebody else changed the power, so the panels entered before no longer explain it. */
watch(value, (next) => {
  if (power.value !== null && next !== power.value) count.value = watts.value = null;
});
</script>
<template>
  <div>
    <Choices v-model="way" :label="t('settings.source.power.how')" :options="ways" />
  </div>
  <div v-if="byModules" class="modules">
    <NumberField
      :label="t('settings.source.power.count')"
      :value="count"
      whole
      :problem="say(countProblem(count))"
      :disabled="disabled"
      @change="(next) => (count = next)"
    />
    <NumberField
      :label="t('settings.source.power.watts')"
      unit="Wp"
      :value="watts"
      :problem="say(wattsProblem(watts))"
      :disabled="disabled"
      @change="(next) => (watts = next)"
    />
    <p class="hint wide">{{ t("settings.source.power.where") }}</p>
    <p v-if="value !== null && value !== undefined" class="wide" aria-live="polite">
      {{ t("settings.source.power.result", { power: describe(path, value) }) }}
    </p>
  </div>
  <NumberField
    v-else
    :label="label"
    :unit="unit.unit"
    :value="typeof value === 'number' ? value : null"
    positive
    :disabled="disabled"
    @change="set"
  />
</template>
<style scoped>
.modules {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 190px), 1fr));
  gap: 20px 16px;
  max-width: 540px;
}
.wide {
  grid-column: 1 / -1;
}
</style>
