<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { Message } from "@/components/ui/message";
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
import IconButton from "@/components/IconButton.vue";
import { Button } from "@/components/ui/button";
import ModelActions from "./ModelActions.vue";
import ModelEvidence from "./ModelEvidence.vue";
import ReasonText from "./ReasonText.vue";
import { reasonTone, stateVariants } from "./states";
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
  presence: { icon: UserGroupIcon, section: "presence" },
  thermal: { icon: ThermometerIcon, section: "heating" },
};
const detail = computed(() => details[props.model.id]);
const settingsLabel = computed(() =>
  t("models.settings", { section: t("settings.section." + detail.value.section) }),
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
          <Badge :variant="stateVariants[model.state]">{{
            t("models.state." + model.state)
          }}</Badge>
        </div>
      </div>
      <Button v-if="model.state === 'disabled'" as-child variant="secondary">
        <RouterLink :to="'/settings/' + detail.section" :aria-label="settingsLabel">
          <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
          {{ t("ui.settings") }}
        </RouterLink>
      </Button>
      <IconButton v-else as-child :label="settingsLabel">
        <RouterLink :to="'/settings/' + detail.section">
          <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />
        </RouterLink>
      </IconButton>
    </ModelActions>
    <Message v-if="model.reason && reasonTone(model.state)" :tone="reasonTone(model.state)"
      ><ReasonText :text="model.reason"
    /></Message>
    <ReasonText v-else-if="model.reason" :text="model.reason" class="muted" />
    <ModelEvidence :model="model" />
  </section>
</template>

<style scoped>
.panel {
  display: grid;
  gap: 12px;
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}
.identity {
  display: flex;
  align-items: center;
  gap: 12px;
  flex: 1;
}
.adaptive-pv {
  --icon: var(--success);
}
.residual-load {
  --icon: var(--tariff);
}
.thermal {
  --icon: var(--error);
}
</style>
