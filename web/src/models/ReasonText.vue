<script setup lang="ts">
/** Why a model or a forecast is in its state, in the language of the page. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import TechnicalDetail from "@/components/TechnicalDetail.vue";
import { useProviders } from "@/settings/providernames";
import { reasonText } from "./reasons";

const props = defineProps<{ text: string }>();
const { t, locale } = useI18n();
const { nameOf } = useProviders();
const known = computed(() => reasonText(props.text, locale.value, nameOf));
</script>
<template>
  <p v-if="known">{{ known }}</p>
  <div v-else class="grid gap-1">
    <p>{{ t("models.reasonOther") }}</p>
    <TechnicalDetail :text="text" open />
  </div>
</template>
