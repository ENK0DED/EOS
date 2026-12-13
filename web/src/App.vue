<script setup lang="ts">
import { computed, watchEffect, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useRoute } from "vue-router";
import { usePreferredDark, useStorage } from "@vueuse/core";
import {
  Sun,
  Moon,
  Info,
  ChartSpline,
  LayoutDashboard,
  Cable,
  Settings,
  Server,
  LoaderCircle,
  CloudOff,
  AlertCircle,
  X,
} from "@lucide/vue";
import Brand from "./components/Brand.vue";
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
  refresh,
  busy,
  unsaved,
  incomplete,
  timezone,
  expired,
} = provideHome();
const currency = computed(() => formats(locale.value, timezone.value).currency);
const route = useRoute();
const language = useStorage("wattwerk-language", locale.value);
const theme = useStorage("wattwerk-theme", "auto");
const preferred = usePreferredDark();
const dark = computed(() => (theme.value === "auto" ? preferred.value : theme.value === "dark"));
const about = shallowRef(false);
const navigation = {
  overview: LayoutDashboard,
  forecast: ChartSpline,
  devices: Cable,
  settings: Settings,
  system: Server,
};
const setup = computed(() => !plan.value && config.value && needsSetup(config.value));
watchEffect(() => {
  locale.value = language.value === "de" ? "de" : "en";
  document.documentElement.lang = locale.value;
  document.documentElement.classList.toggle("dark", dark.value);
  document.title =
    "Wattwerk · " + t("ui." + (route.name === "device" ? "devices" : String(route.name)));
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
          <component :is="icon" />{{ t("ui." + name)
          }}<i v-if="name === 'settings' && unsaved" :aria-label="t('ui.dirty')" />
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
          ><Sun v-if="dark" /><Moon v-else
        /></Button>
        <Button size="icon-lg" variant="ghost" :aria-label="t('ui.about')" @click="about = true"
          ><Info
        /></Button>
      </div>
    </div>
  </header>
  <main class="wrap" :data-page="route.path">
    <div v-if="loading" role="status" class="notice">
      <LoaderCircle class="animate-spin" />{{ t("ui.loading") }}
    </div>
    <div v-if="loadError || incomplete" role="alert" class="notice warning">
      <CloudOff v-if="offline" /><AlertCircle v-else />
      <span
        >{{ loadError || t("ui.partial") }}
        <b v-if="loadError && config">{{ t("ui.cached") }}</b></span
      >
      <Button variant="outline" :disabled="!!busy" @click="refresh()">{{ t("ui.retry") }}</Button>
    </div>
    <div v-if="error" role="alert" class="notice warning">
      <AlertCircle /><span>{{ error }}</span
      ><Button variant="ghost" size="icon" :aria-label="t('ui.close')" @click="error = null"
        ><X
      /></Button>
    </div>
    <div v-if="busy" class="notice" role="status">
      <LoaderCircle class="animate-spin" />{{ t(busy === "run" ? "ui.running" : "ui.saving") }}
    </div>
    <template v-if="config">
      <div v-if="setup && route.name !== 'settings'" class="notice">
        <Settings /><span>{{ t("ui.intro") }}</span
        ><Button as-child><RouterLink to="/settings/setup">{{ t("ui.setup") }}</RouterLink></Button>
      </div>
      <div v-if="expired" class="notice warning"><AlertCircle />{{ t("ui.expired") }}</div>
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
      ></DialogContent
    >
  </Dialog>
</template>
