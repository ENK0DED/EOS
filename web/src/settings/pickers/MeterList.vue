<script setup lang="ts">
/** The meters of one kind: from Home Assistant and from other programs. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSetting, useSettings } from "../context";
import { entityNamed } from "../entities";
import { dashboardOf, useHomeAssistant } from "../home";
import { chooseMeters, listAt, meterKeys, meterOf } from "../measurements";
import type { Path } from "../schema";
import EntityPicker from "./EntityPicker.vue";
import MeterKeys from "./MeterKeys.vue";
import SensorDoubt from "./SensorDoubt.vue";
import { wishOf } from "./wishes";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { label, disabled } = useSetting(() => props.path);
const { draft, update } = useSettings();
const { home } = useHomeAssistant();
const meter = computed(() => meterOf(props.path)!);
const chosen = computed(() => listAt(draft.value, props.path));
const known = computed(() =>
  meter.value === "load" ? undefined : dashboardOf(home.value)[meter.value],
);
const doubtful = computed(() => chosen.value.flatMap((id) => entityNamed(id) ?? []));
const choose = (ids: readonly string[]) =>
  chooseMeters(draft.value, meter.value, ids).forEach(([path, next]) => update(path, next));
</script>
<template>
  <h5>{{ t("settings.picker.meters.entities") }}</h5>
  <EntityPicker
    :chosen="chosen"
    purpose="energy"
    :label="label"
    :wish="{ ...wishOf(path), known }"
    :disabled="disabled"
    multiple
    @choose="choose"
  />
  <SensorDoubt
    v-for="entity in doubtful"
    :key="entity.entity_id"
    :entity="entity"
    :slot="{ key: entity.entity_id, purpose: 'energy' }"
  />
  <h5>{{ t("settings.picker.meters.keys") }}</h5>
  <MeterKeys :path="meterKeys(meter)" inside />
</template>
<style scoped>
h5 {
  font-size: 0.875rem;
  font-weight: 600;
}
</style>
