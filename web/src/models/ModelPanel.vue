<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  ChartLineIcon,
  Settings01Icon,
  SolarPanel01Icon,
  ThermometerIcon,
  UserGroupIcon,
} from "@hugeicons/core-free-icons";
import type { Model, ModelAction } from "@/api";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import ModelActions from "./ModelActions.vue";
import ModelEvidence from "./ModelEvidence.vue";
const props = defineProps<{
  model: Model;
  disabled: boolean;
  pending?: ModelAction;
  completed?: ModelAction;
}>();
defineEmits<{ confirm: [action: ModelAction] }>();
const { t } = useI18n();
const name = computed(() => t("models.name." + props.model.id));
const details = {
  "adaptive-pv": { icon: SolarPanel01Icon, section: "solar" },
  "residual-load": { icon: ChartLineIcon, section: "prices" },
  presence: { icon: UserGroupIcon, section: "advanced?part=presence" },
  thermal: { icon: ThermometerIcon, section: "heating" },
};
const detail = computed(() => details[props.model.id]);
const settingsLabel = computed(() =>
  t("models.settings", {
    section: t(
      props.model.id === "presence"
        ? "settings.part.presence"
        : "settings.section." + detail.value.section,
    ),
  }),
);
</script>

<template>
  <section class="panel" :aria-labelledby="'model-' + model.id">
    <ModelActions
      :model="model"
      :name="name"
      :disabled="disabled"
      :pending="pending"
      :completed="completed"
      @confirm="$emit('confirm', $event)"
    >
      <div class="identity">
        <span class="device-icon" :class="model.id">
          <HugeiconsIcon :icon="detail.icon" :stroke-width="2" aria-hidden="true" />
        </span>
        <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
          <h2 :id="'model-' + model.id">{{ name }}</h2>
          <Badge variant="secondary" :class="model.state">{{
            t("models.state." + model.state)
          }}</Badge>
        </div>
      </div>
      <Button
        as-child
        :variant="model.state === 'disabled' ? 'outline' : 'ghost'"
        :size="model.state === 'disabled' ? 'lg' : 'icon-lg'"
      >
        <RouterLink
          :to="'/settings/' + detail.section"
          :aria-label="settingsLabel"
          :title="settingsLabel"
        >
          <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
          <span v-if="model.state === 'disabled'" class="hidden sm:inline">{{
            t("ui.settings")
          }}</span>
        </RouterLink>
      </Button>
    </ModelActions>
    <p v-if="model.reason" lang="en" :class="{ error: model.state === 'error' }">
      {{ model.reason }}
    </p>
    <ModelEvidence :model="model" />
  </section>
</template>

<style scoped>
.panel {
  display: grid;
  gap: 12px;
  font-size: 14px;
  overflow-wrap: anywhere;
}
.identity {
  display: flex;
  align-items: center;
  gap: 12px;
  flex: 1;
}
.adaptive-pv {
  --icon: var(--good);
}
.residual-load {
  --icon: var(--tariff);
}
.thermal {
  --icon: var(--danger);
}
.ready {
  color: var(--good);
  background: color-mix(in srgb, var(--good) 10%, var(--card));
}
.error {
  color: var(--danger);
}
.learning,
.training {
  color: var(--primary);
}
</style>
