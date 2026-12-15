<script setup lang="ts">
import { computed, shallowRef, watch, useTemplateRef } from "vue";
import { useElementSize } from "@vueuse/core";
import { useI18n } from "vue-i18n";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import ForecastPlot from "./ForecastPlot.vue";
import ForecastTracks from "./ForecastTracks.vue";
import ForecastTable from "./ForecastTable.vue";
import { useForecastFormat } from "./forecastformat";
import { Button } from "./ui/button";
import Choices from "./Choices.vue";
import { chart, colors, origin, type Metric } from "./chart";

const props = defineProps<{ large?: boolean; initial?: string }>();
const { t } = useI18n();
const { model, now } = useHome();
const { day } = useFormat();
const { text, channelLabel, stamp } = useForecastFormat();
const metric = shallowRef<Metric>(props.initial === "prices" ? "prices" : "power");
const modes = computed<Metric[]>(() =>
  props.large ? ["power", "prices", "soc", "grid", "money"] : ["power", "prices"],
);
const options = computed(() => modes.value.map((m) => t("ui." + m)));
const choice = computed({
  get: () => t("ui." + metric.value),
  set: (label: string) => {
    metric.value = modes.value[options.value.indexOf(label)] ?? "power";
  },
});
const slots = computed(() => {
  const all = model.value.slots;
  if (props.large) return all;
  const today = day(now.value);
  return all.filter((slot) => day(slot.start) === today);
});
const plot = computed(() => chart(slots.value, metric.value));
const instant = shallowRef<number | null>(null);
const position = computed({
  get: () => {
    return plot.value.indexAt(instant.value ?? now.value);
  },
  set: (i: number) => {
    instant.value = slots.value[i]?.start ?? null;
  },
});
watch(slots, () => {
  if (instant.value != null && !slots.value.some((s) => s.start === instant.value))
    instant.value = null;
});
const selected = computed(() => slots.value[position.value]);
const section = useTemplateRef("section");
const { width } = useElementSize(section);
</script>
<template>
  <section ref="section" class="forecast" :class="{ large }">
    <div class="line">
      <h2>{{ t("ui.energy") }}</h2>
      <Choices :label="t('ui.forecast')" v-model="choice" :options="options" />
    </div>
    <div v-if="!selected || plot.empty" class="empty">{{ t("ui.missing") }}</div>
    <template v-if="selected">
      <div v-if="!plot.empty" class="legend">
        <span v-for="k in plot.keys" :key="k"
          ><i :style="{ background: colors[k] }" />{{ channelLabel(k) }}
          <strong>{{ text(selected, k) }}</strong>
          <small>{{ t("ui." + origin(selected, k)) }}</small>
        </span>
        <b>{{ stamp(selected.start) }}</b>
      </div>
      <div
        v-if="!plot.empty || large"
        class="horizon"
        :style="{ '--cursor': plot.x(selected.start) + '%' }"
      >
        <ForecastPlot
          :plot="plot"
          :position="position"
          :selected="selected"
          :large="large"
          :width="width"
          @select="position = $event"
        />
        <ForecastTracks v-if="large" :devices="model.devices" :selected="selected" :x="plot.x" />
      </div>
      <div v-if="large && !plot.empty" class="line foot">
        <span class="muted">{{ t("ui.explanation") }}</span>
        <Button variant="outline" @click="instant = null">{{ t("ui.current") }}</Button>
      </div>
      <ForecastTable v-if="large" :slots="slots" :selected="selected" />
    </template>
  </section>
</template>
<style scoped>
.forecast {
  min-width: 0;
}
.line {
  flex-wrap: wrap;
}
.empty {
  font-size: 14px;
  color: var(--quiet);
  padding: 24px 0;
}
.legend {
  display: flex;
  align-items: center;
  gap: 12px 24px;
  flex-wrap: wrap;
  font-size: 13px;
  color: var(--quiet);
  margin: 18px 0 42px;
}
.legend span {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.legend i {
  width: 9px;
  height: 9px;
  border-radius: 50%;
}
.legend strong {
  color: var(--foreground);
  font-weight: 650;
}
.legend b {
  margin-left: auto;
  color: var(--primary);
}
.horizon {
  margin: 0 23px 0 43px;
}
.horizon :deep(.cursor) {
  left: var(--cursor);
  position: absolute;
  inset-block: 0;
  border-left: 1.5px dashed var(--quiet);
}
.foot,
.table-wrap {
  border-top: 1px solid var(--border);
  padding-top: 16px;
  margin-top: 18px;
}
@media (max-width: 600px) {
  .legend {
    font-size: 12px;
    gap: 6px 12px;
  }
  .legend b {
    margin-left: 0;
  }
  .horizon {
    margin-inline: 37px 20px;
  }
  .large :deep([data-slot="segmented-control"]) {
    max-width: 100%;
    flex-wrap: wrap;
  }
  .large :deep([data-slot="segmented-control-item"]) {
    font-size: 11px;
    padding-inline: 6px;
  }
}
</style>
