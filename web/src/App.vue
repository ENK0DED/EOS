<script setup lang="ts">
import { computed, watchEffect, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useRoute } from "vue-router";
import { usePreferredDark, useStorage } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Sun03Icon,
  Moon02Icon,
  InformationCircleIcon,
  ChartSplineIcon,
  DashboardSquare02Icon,
  ElectricPlugsIcon,
  BrainCircuitIcon,
  Settings01Icon,
  ServerStack01Icon,
  LoaderCircleIcon,
  CloudOffIcon,
  AlertCircleIcon,
  Cancel01Icon,
  FloppyDiskIcon,
} from "@hugeicons/core-free-icons";
import Brand from "./components/Brand.vue";
import { Badge } from "./components/ui/badge";
import { Button } from "./components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "./components/ui/dialog";
import { formats } from "./format";
import { provideHome } from "./state";
import { needsSetup } from "./settings/setup";

const { t, locale } = useI18n();
const {
  loading,
  config,
  plan,
  offline,
  loadError,
  error,
  errorReport,
  health,
  refresh,
  busy,
  saved,
  incomplete,
  lastCharts,
  pendingRun,
  recovery,
  recoveryMessage,
  runtime,
  forgetRun,
  timezone,
  expired,
} = provideHome();
const format = computed(() => formats(locale.value, timezone.value));
const currency = computed(() => format.value.currency);
const route = useRoute();
const language = useStorage("wattwerk-language", locale.value);
const theme = useStorage("wattwerk-theme", "auto");
const preferred = usePreferredDark();
const dark = computed(() => (theme.value === "auto" ? preferred.value : theme.value === "dark"));
const about = shallowRef(false);
const navigation = {
  overview: DashboardSquare02Icon,
  forecast: ChartSplineIcon,
  devices: ElectricPlugsIcon,
  models: BrainCircuitIcon,
  settings: Settings01Icon,
  system: ServerStack01Icon,
};
const setup = computed(() => !plan.value && config.value && needsSetup(config.value));
watchEffect(() => {
  locale.value = language.value === "de" ? "de" : "en";
  document.documentElement.lang = locale.value;
  document.documentElement.classList.toggle("dark", dark.value);
  document.title =
    t("ui." + (route.name === "device" ? "devices" : String(route.name))) + " | Wattwerk";
});
</script>
<template>
  <header class="app-header">
    <div class="wrap header-inner">
      <RouterLink to="/"><Brand /></RouterLink>
      <nav class="main-nav" aria-label="Wattwerk">
        <RouterLink
          v-for="(icon, name) in navigation"
          :key="name"
          :to="{ name }"
          :class="{
            active: route.name === name || (name === 'devices' && route.name === 'device'),
          }"
        >
          <HugeiconsIcon :icon="icon" :stroke-width="2" aria-hidden="true" />{{ t("ui." + name)
          }}<span v-if="name === 'settings' && saved === false" class="unsaved"
            ><Badge variant="secondary"
              ><HugeiconsIcon :icon="FloppyDiskIcon" :stroke-width="2" aria-hidden="true" /><span
                class="word"
                >{{ t("ui.dirty") }}</span
              ></Badge
            ></span
          >
        </RouterLink>
      </nav>
      <div class="tools">
        <Button
          size="icon-lg"
          variant="ghost"
          :aria-label="t('ui.language')"
          @click="language = locale === 'en' ? 'de' : 'en'"
          >{{ locale === "en" ? "DE" : "EN" }}</Button
        >
        <Button
          size="icon-lg"
          variant="ghost"
          :aria-label="t(dark ? 'ui.light' : 'ui.dark')"
          @click="theme = dark ? 'light' : 'dark'"
          ><HugeiconsIcon
            :icon="dark ? Sun03Icon : Moon02Icon"
            :stroke-width="2"
            aria-hidden="true"
            class="size-4.75"
        /></Button>
        <Button size="icon-lg" variant="ghost" :aria-label="t('ui.about')" @click="about = true"
          ><HugeiconsIcon
            :icon="InformationCircleIcon"
            :stroke-width="2"
            aria-hidden="true"
            class="size-4.75"
        /></Button>
      </div>
    </div>
  </header>
  <main class="wrap" :data-page="route.path">
    <div v-if="loading" role="status">
      <span class="sr-only">{{ t("ui.loading") }}</span>
      <div v-if="!config" class="page-skeleton" aria-hidden="true"><i /><i /><i /></div>
    </div>
    <div
      v-if="pendingRun || runtime?.running || recovery === 'completed'"
      role="status"
      class="notice flex-wrap"
    >
      <span
        >{{
          (runtime?.running ? null : recoveryMessage) ??
          t(
            runtime?.running && runtime.stage && runtime.stage !== "IDLE"
              ? `ui.${runtime.stage}`
              : "ui.runActive",
          )
        }}
        <code v-if="pendingRun">{{ pendingRun }}</code></span
      >
      <Button
        v-if="recovery === 'unknown' && !busy && !runtime?.running"
        variant="outline"
        @click="forgetRun"
        >{{ t("ui.checkedRun") }}</Button
      >
      <Button
        v-if="recovery === 'completed' && !busy && !runtime?.running"
        variant="ghost"
        @click="forgetRun"
        >{{ t("ui.close") }}</Button
      >
    </div>
    <div v-if="loadError || incomplete" role="alert" class="notice warning">
      <HugeiconsIcon
        :icon="offline ? CloudOffIcon : AlertCircleIcon"
        :stroke-width="2"
        aria-hidden="true"
      />
      <span
        >{{ loadError || t("ui.partial") }}
        <b v-if="lastCharts">{{ t("ui.cached") }} ({{ format.fullStamp(lastCharts) }})</b>
        <b v-else-if="loadError && config">{{ t("ui.cached") }}</b></span
      >
      <Button variant="outline" :disabled="!!busy" @click="refresh()">{{ t("ui.retry") }}</Button>
    </div>
    <div v-if="error" role="alert" class="notice warning">
      <HugeiconsIcon :icon="AlertCircleIcon" :stroke-width="2" aria-hidden="true" /><span>{{
        error
      }}</span
      ><Button v-if="errorReport" as-child variant="outline"
        ><RouterLink :to="{ name: 'system', query: { report: errorReport } }">{{
          t("ui.openReport")
        }}</RouterLink></Button
      ><Button variant="ghost" size="icon" :aria-label="t('ui.close')" @click="error = null"
        ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true"
      /></Button>
    </div>
    <div v-if="busy" class="notice" role="status">
      <HugeiconsIcon
        :icon="LoaderCircleIcon"
        :stroke-width="2"
        aria-hidden="true"
        class="animate-spin"
      />{{ t(busy === "run" ? "ui.running" : "ui.saving") }}
    </div>
    <template v-if="config">
      <div v-if="setup && route.name !== 'settings'" class="notice">
        <HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" /><span>{{
          t("ui.intro")
        }}</span
        ><Button as-child><RouterLink to="/settings/setup">{{ t("ui.setup") }}</RouterLink></Button>
      </div>
      <div v-if="expired" class="notice warning">
        <HugeiconsIcon :icon="AlertCircleIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.expired")
        }}
      </div>
      <div
        v-if="!currency && (route.name === 'overview' || route.name === 'forecast')"
        class="notice warning"
      >
        {{ t("ui.unknownCurrency") }}
      </div>
      <RouterView />
    </template>
  </main>
  <Dialog v-model:open="about">
    <DialogContent
      ><DialogHeader
        ><DialogTitle>{{ t("ui.about") }}</DialogTitle
        ><DialogDescription>{{ t("ui.credit") }}</DialogDescription></DialogHeader
      >
      <p v-if="health?.version" class="muted">{{ t("ui.version") }} {{ health.version }}</p>
      <Button as-child variant="link" size="inline" class="justify-self-start"
        ><RouterLink to="/gallery">{{ t("ui.gallery") }}</RouterLink></Button
      ></DialogContent
    >
  </Dialog>
</template>
