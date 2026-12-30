<script setup lang="ts">
/** What the server says about the size of a run, in plain words. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import TechnicalDetail from "@/components/TechnicalDetail.vue";
import { useFormat } from "@/format";
import { workloadNote } from "./workload";

const props = defineProps<{ text: string; nameOf: (id: string) => string }>();
const { t } = useI18n();
const { num } = useFormat();
const note = computed(() => workloadNote(props.text));
const known = computed(() => {
  if (!note.value) return t("devices.run.work.other");
  const { key, device, numbers } = note.value;
  const amounts = Object.entries(numbers).map(([name, value]) => [name, num(value, 0)]);
  return t(`devices.run.work.${key}`, {
    ...Object.fromEntries(amounts),
    name: device && props.nameOf(device),
  });
});
const detail = computed(() => (note.value ? note.value.detail : props.text));
</script>
<template>
  <p>{{ known }}</p>
  <TechnicalDetail v-if="detail" :text="detail" :open="!note" />
</template>
