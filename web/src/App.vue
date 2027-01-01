<script setup lang="ts">
import { computed, watchEffect, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useRoute } from "vue-router";
import { usePreferredDark, useStorage } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  BrainCircuitIcon,
  Cancel01Icon,
  ChartSplineIcon,
  CloudOffIcon,
  DashboardSquare02Icon,
  ElectricPlugsIcon,
  File01Icon,
  InformationCircleIcon,
  LoaderCircleIcon,
  Moon02Icon,
  PaintBoardIcon,
  RefreshCwIcon,
  Settings01Icon,
  Sun03Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import Brand from "./components/Brand.vue";
import { Badge } from "./components/ui/badge";
import IconButton from "@/components/IconButton.vue";
import { Message } from "@/components/ui/message";
import { Button } from "./components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "./components/ui/dialog";
import { ToastHost } from "./components/ui/toast";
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
};
/** The page of the navigation that the open one belongs to. */
const page = computed(() => {
  const name = String(route.name);
  return name === "device" ? "devices" : name === "system" ? "settings" : name;
});
const setup = computed(() => !plan.value && config.value && needsSetup(config.value));
/** What came out of the last run, once it does not run any more. */
const runTone = computed(() =>
  runtime.value?.running
    ? "info"
    : recovery.value === "completed"
      ? "success"
      : recovery.value === "unknown"
        ? "warning"
        : "info",
);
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
      <nav class="main-nav" :aria-label="t('ui.pages')">
        <RouterLink
          v-for="(icon, name) in navigation"
          :key="name"
          :to="{ name }"
          :aria-current="route.name === name ? 'page' : page === name ? 'true' : undefined"
          :class="{ active: page === name }"
        >
          <span class="icon"
            ><HugeiconsIcon
              :icon="icon"
              :stroke-width="page === name ? 2.75 : 2"
              aria-hidden="true" /><i
              v-if="name === 'settings' && saved === false"
              class="unsaved"
              aria-hidden="true"
          /></span>
          {{ t("ui." + name) }}
          <span v-if="name === 'settings' && saved === false" class="word"
            ><Badge variant="secondary">{{ t("ui.dirty") }}</Badge></span
          >
        </RouterLink>
      </nav>
      <div class="tools">
        <IconButton
          :label="t(dark ? 'ui.light' : 'ui.dark')"
          @click="theme = dark ? 'light' : 'dark'"
          ><HugeiconsIcon
            :icon="dark ? Sun03Icon : Moon02Icon"
            :stroke-width="2"
            aria-hidden="true"
        /></IconButton>
        <IconButton :label="t('ui.about')" @click="about = true"
          ><HugeiconsIcon :icon="InformationCircleIcon" :stroke-width="2" aria-hidden="true"
        /></IconButton>
      </div>
    </div>
  </header>
  <main class="wrap" :data-page="route.path">
    <div v-if="loading" role="status">
      <span class="sr-only">{{ t("ui.loading") }}</span>
      <div v-if="!config" class="page-skeleton" aria-hidden="true"><i /><i /><i /></div>
    </div>
    <Message
      v-if="pendingRun || runtime?.running || recovery === 'completed'"
      role="status"
      page
      :tone="runTone"
      :busy="!!runtime?.running"
      :icon="runtime?.running ? LoaderCircleIcon : undefined"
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
      <template #actions>
        <Button
          v-if="recovery === 'unknown' && !busy && !runtime?.running"
          variant="secondary"
          @click="forgetRun"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("ui.checkedRun")
          }}</Button
        >
        <Button
          v-if="recovery === 'completed' && !busy && !runtime?.running"
          variant="text"
          @click="forgetRun"
          ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />{{
            t("ui.close")
          }}</Button
        >
      </template></Message
    >
    <Message
      v-if="loadError || incomplete"
      role="alert"
      :tone="loadError && !offline ? 'error' : 'warning'"
      page
      :icon="offline ? CloudOffIcon : undefined"
    >
      <span
        >{{ loadError || t("ui.partial") }}
        <b v-if="lastCharts">{{ t("ui.cached") }} ({{ format.fullStamp(lastCharts) }})</b>
        <b v-else-if="loadError && config">{{ t("ui.cached") }}</b></span
      >
      <template #actions>
        <Button variant="secondary" :disabled="!!busy" @click="refresh()"
          ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
            t("ui.retry")
          }}</Button
        >
      </template></Message
    >
    <Message v-if="error" role="alert" class="sticky top-2 z-10" tone="error" page
      ><span>{{ error }}</span>
      <template #actions
        ><Button v-if="errorReport" as-child variant="secondary"
          ><RouterLink :to="{ name: 'system', query: { report: errorReport } }"
            ><HugeiconsIcon :icon="File01Icon" :stroke-width="2" aria-hidden="true" />{{
              t("ui.openReport")
            }}</RouterLink
          ></Button
        ><IconButton :label="t('ui.close')" @click="error = null"
          ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true"
        /></IconButton> </template
    ></Message>
    <Message
      v-if="busy && !(busy === 'run' && pendingRun)"
      role="status"
      page
      busy
      :icon="LoaderCircleIcon"
      >{{ t(busy === "run" ? "ui.running" : "ui.saving") }}
    </Message>
    <template v-if="config">
      <Message v-if="setup && route.name !== 'settings'" page :icon="Settings01Icon"
        ><span>{{ t("ui.intro") }}</span>
        <template #actions
          ><Button as-child variant="secondary"
            ><RouterLink to="/settings/setup"
              ><HugeiconsIcon :icon="Settings01Icon" :stroke-width="2" aria-hidden="true" />{{
                t("ui.setup")
              }}</RouterLink
            ></Button
          >
        </template></Message
      >
      <Message v-if="expired" tone="warning" page>{{ t("ui.expired") }} </Message>
      <Message
        v-if="!currency && (route.name === 'overview' || route.name === 'forecast')"
        tone="warning"
        page
      >
        {{ t("ui.unknownCurrency") }}
      </Message>
      <RouterView />
    </template>
  </main>
  <ToastHost />
  <Dialog v-model:open="about">
    <DialogContent
      ><DialogHeader
        ><DialogTitle>{{ t("ui.about") }}</DialogTitle
        ><DialogDescription>{{ t("ui.credit") }}</DialogDescription></DialogHeader
      >
      <p v-if="health?.version" class="muted">{{ t("ui.version") }} {{ health.version }}</p>
      <Button as-child variant="text" size="sm" class="justify-self-start"
        ><RouterLink to="/gallery"
          ><HugeiconsIcon :icon="PaintBoardIcon" :stroke-width="2" aria-hidden="true" />{{
            t("ui.gallery")
          }}</RouterLink
        ></Button
      ></DialogContent
    >
  </Dialog>
</template>
