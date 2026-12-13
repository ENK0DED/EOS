<script setup lang="ts">
import { Effect } from "effect";
import { computed, shallowRef, watchEffect } from "vue";
import { useRoute, useRouter } from "vue-router";
import { usePreferredDark } from "@vueuse/core";
import {
  Moon,
  Sun,
  Info,
  ChartSpline,
  LayoutDashboard,
  PanelsTopLeft,
  Cable,
  CircleCheck,
} from "@lucide/vue";
import { parseVariant, devices, isSkipped, toggle, time, type Device, type Variant } from "./plan";
import { Button } from "./components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "./components/ui/dialog";
import Overview from "./components/Overview.vue";
import Planner from "./components/Planner.vue";
import Devices from "./components/Devices.vue";
import Forecast from "./components/Forecast.vue";
import Flow from "./components/Flow.vue";
import Brand from "./components/Brand.vue";
import Switcher from "./components/Switcher.vue";
import DeviceIcon from "./components/DeviceIcon.vue";
import "./style.css";

const comparison = import.meta.env.DEV || import.meta.env.MODE === "prototype";
const route = useRoute();
const router = useRouter();
const variant = computed(() => parseVariant(route.query.variant));
const manual = shallowRef<boolean>();
const systemDark = usePreferredDark();
const dark = computed(() => manual.value ?? (variant.value === "B" || systemDark.value));
const modal = shallowRef<"forecast" | "plan" | "about" | "flow" | "price" | null>(null);
const device = shallowRef<Device>();
const mainPage = computed(() => ({ A: "flow", B: "forecast", C: "plan" } as const)[variant.value]);
const pages = [
  { id: "flow", label: "Overview", icon: LayoutDashboard },
  { id: "forecast", label: "Forecast", icon: ChartSpline },
  { id: "plan", label: "Devices", icon: Cable },
] as const;
const menu = computed(() =>
  [...pages].sort((a, b) => Number(b.id === mainPage.value) - Number(a.id === mainPage.value)),
);
function scrollHome() {
  window.scrollTo(0, 0);
}
function inspect(d?: Device) {
  device.value = d;
  modal.value = "plan";
}
function select(value: Variant) {
  void Effect.runPromise(
    Effect.promise(async () => {
      await router.replace({ query: { ...route.query, variant: value }, hash: route.hash });
      if (location.protocol === "file:") {
        const url = new URL(location.href);
        url.searchParams.set("variant", value);
        history.replaceState(null, "", url);
      }
      window.scrollTo(0, 0);
    }),
  );
}
watchEffect(() => {
  document.documentElement.dataset.design = variant.value;
  document.documentElement.classList.toggle("dark", dark.value);
});
</script>
<template>
  <div class="shell">
    <header>
      <div class="wrap header-inner">
        <Brand />
        <nav aria-label="Home energy">
          <button
            v-for="page in menu"
            :key="page.id"
            :aria-current="page.id === mainPage ? 'page' : undefined"
            @click="
              page.id === mainPage
                ? scrollHome()
                : page.id === 'plan'
                  ? inspect()
                  : (modal = page.id)
            "
          >
            <component :is="page.icon" />{{
              page.id === mainPage && variant === "B" ? "Day planner" : page.label
            }}
          </button>
        </nav>
        <div class="tools">
          <span>Demo · 12:00</span>
          <Button
            variant="ghost"
            size="icon-lg"
            :aria-label="dark ? 'Light mode' : 'Dark mode'"
            @click="manual = !dark"
            ><Sun v-if="dark" /><Moon v-else
          /></Button>
          <Button
            variant="ghost"
            size="icon-lg"
            aria-label="About Wattwerk"
            @click="modal = 'about'"
            ><Info
          /></Button>
        </div>
      </div>
    </header>
    <main class="wrap">
      <Overview
        v-if="variant === 'A'"
        @inspect="inspect"
        @plan="inspect()"
        @price="modal = 'price'"
      />
      <Planner v-else-if="variant === 'B'" @inspect="inspect" />
      <Devices v-else @forecast="modal = 'forecast'" />
    </main>
  </div>
  <Dialog
    :open="modal !== null"
    @update:open="
      (open) => {
        if (!open) modal = null;
      }
    "
  >
    <DialogContent
      :class="modal === 'plan' || modal === 'about' ? 'p-6 sm:max-w-md' : 'p-6 sm:max-w-2xl'"
    >
      <DialogHeader>
        <DialogTitle>{{
          modal === "about"
            ? "About Wattwerk"
            : modal === "plan"
              ? (device?.name ?? "Edit today’s plan")
              : "Wednesday, 16 September"
        }}</DialogTitle>
        <DialogDescription>{{
          modal === "about"
            ? "A home energy dashboard based on Akkudoktor-EOS and the work of its contributors."
            : "Demo data. Changes stay in this tab until you reload."
        }}</DialogDescription>
      </DialogHeader>
      <template v-if="modal === 'about'">
        <p>
          Explore a simulated day with solar panels, a home battery and three flexible loads. All
          times are local to the example home. No devices are connected.
        </p>
        <p v-if="comparison" class="flex gap-2">
          <PanelsTopLeft class="size-5 shrink-0" />Use the bottom arrows or your keyboard’s left and
          right keys to compare designs.
        </p>
      </template>
      <template v-else-if="modal === 'plan'">
        <div v-for="d in device ? [device] : devices" :key="d.id" class="edit-row">
          <DeviceIcon :device="d" />
          <div>
            <b>{{ d.name }}</b>
            <p>{{ isSkipped(d) ? "Skipped today" : time(d.start) + " – " + time(d.end) }}</p>
          </div>
          <Button size="lg" variant="outline" @click="toggle(d)">{{
            isSkipped(d) ? "Restore" : "Skip today"
          }}</Button>
        </div>
        <p v-if="device">
          {{ device.reason }} The scheduled cycle uses
          {{ (device.kw * (device.end - device.start)).toFixed(1) }} kWh.
        </p>
        <Button size="lg" @click="modal = null"
          ><CircleCheck data-icon="inline-start" />Done</Button
        >
      </template>
      <Flow v-else-if="modal === 'flow'" />
      <Forecast v-else :price="modal === 'price'" />
    </DialogContent>
  </Dialog>
  <Switcher v-if="comparison" :variant="variant" :blocked="!!modal" @select="select" />
</template>
