<script setup lang="ts">
/** One note of the planner in plain words, with the sentence of the server below it. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import TechnicalDetail from "@/components/TechnicalDetail.vue";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import type { Notice } from "@/domain/types";

const props = defineProps<{
  notice: Notice;
  /** Say which devices the note is about, where the page does not. */
  named?: boolean;
}>();
const { t, te } = useI18n();
const { num } = useFormat();
const { model } = useHome();
const names = computed(() =>
  props.notice.devices
    .map((id) => model.value.devices.find((device) => device.id === id)?.name ?? id)
    .join(", "),
);
const known = computed(() => te(`devices.warning.${props.notice.code}`));
const text = computed(() => {
  const { code, message } = props.notice;
  // The server names the target and what the plan reaches only in its sentence.
  const [, ...shares] = /\(([\d.]+) %\).* reaches ([\d.]+) %/.exec(message) ?? [];
  if (code === "vehicle_target_unreachable" && shares.length) {
    const digits = shares.every((share) => Number.isInteger(Number(share))) ? 0 : 1;
    const [target, reached] = shares.map((share) => num(Number(share), digits));
    return t("devices.warningText.vehicle_target_reached", { target, reached });
  }
  // One code stands for a replaced plan and for attempts that failed before a plan was found.
  if (code === "thermal_heat_plan_failed" && message.includes("during the search"))
    return t("devices.warningText.thermal_heat_plan_search");
  return t(`devices.warningText.${code}`);
});
</script>
<template>
  <div class="grid min-w-0 gap-1">
    <strong
      >{{ known ? t(`devices.warning.${notice.code}`) : t("devices.warningOther")
      }}<template v-if="named && names">: {{ names }}</template></strong
    >
    <p v-if="known">{{ text }}</p>
    <TechnicalDetail
      v-if="notice.message || !known"
      :text="notice.message || notice.code"
      :open="!known"
    />
  </div>
</template>
