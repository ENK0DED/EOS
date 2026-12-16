<script setup lang="ts">
import { computed, shallowRef, useTemplateRef, watch } from "vue";
import {
  useElementVisibility,
  useDocumentVisibility,
  usePreferredReducedMotion,
} from "@vueuse/core";
import type { RenderMode } from "@/domain/appearance";
import type { HomeView } from "./house/view";
import type { Orbit, Inspector } from "./house/orbit";
import HomeDrawing from "./house/HomeDrawing.vue";

const props = defineProps<
  HomeView & {
    mode?: RenderMode;
    weatherFrame?: HTMLElement | null;
    paused?: boolean;
    pose?: Orbit;
  }
>();
const villa = useTemplateRef("villa");
const host = useTemplateRef("host");
const visible = useElementVisibility(villa);
const visibility = useDocumentVisibility();
const reduced = usePreferredReducedMotion();
const frame = shallowRef<string>();
const live = shallowRef(false);
const project = shallowRef<Parameters<Inspector["project"]>[0]>();
defineExpose({ live, project });
let invalidate: (() => void) | undefined;
const view = computed<HomeView>(() => {
  const { mode, weatherFrame, paused, pose, vehiclePower, batteryPower, heatPower, ...rest } =
    props;
  return rest;
});
const mode = computed(() =>
  props.mode === "svg"
    ? "svg"
    : props.mode === "animated" && reduced.value !== "reduce"
      ? "animated"
      : "static",
);
watch(
  [() => props.pose, view],
  () => {
    if (props.pose) invalidate?.();
  },
  { flush: "post" },
);
const active = computed(() => !props.paused && visible.value && visibility.value === "visible");
watch(
  [
    active,
    mode,
    () => props.weatherFrame,
    () => (mode.value === "static" && !props.pose ? JSON.stringify(view.value) : ""),
  ],
  async ([shown, display], previous, onCleanup) => {
    live.value = false;
    invalidate = undefined;
    project.value = undefined;
    if (display !== "static" || props.pose) frame.value = undefined;
    if (!shown || display === "svg" || !navigator.gpu) return;
    const controller = new AbortController();
    const { signal } = controller;
    onCleanup(() => controller.abort());
    try {
      const { renderHome, animateHome } = await import("./house/render");
      if (signal.aborted) return;
      if ((display === "animated" || props.pose) && host.value) {
        const refresh = await animateHome(
          host.value,
          () => view.value,
          props.weatherFrame,
          signal,
          () => {
            live.value = true;
          },
          () => {
            live.value = false;
          },
          props.pose
            ? {
                pose: () => props.pose!,
                still: display === "static",
                project: (fn) => {
                  project.value = fn;
                },
              }
            : undefined,
        );
        if (!signal.aborted) invalidate = refresh;
      } else {
        const pixels = (host.value?.clientWidth ?? 600) * Math.min(2, window.devicePixelRatio || 1);
        const width = pixels < 310 ? 480 : pixels < 500 ? 660 : 900;
        const image = await renderHome(view.value, width);
        if (!signal.aborted) frame.value = image;
      }
    } catch {
      if (!signal.aborted) {
        live.value = false;
        frame.value = undefined;
      }
    }
  },
  { flush: "post", immediate: true },
);
</script>

<template>
  <div ref="villa" class="villa aspect-5/4" aria-hidden="true">
    <div ref="host" class="viewport" />
    <img v-if="frame" :src="frame" alt="" class="size-full object-contain" />
    <HomeDrawing v-else-if="!live" :pose="pose" :view="view" />
  </div>
</template>
<style scoped>
.villa {
  position: relative;
  min-width: 0;
}
.viewport {
  position: absolute;
  inset: 0;
  pointer-events: none;
  display: flex;
  align-items: center;
  justify-content: center;
}
.viewport :deep(canvas) {
  height: auto;
  max-width: none;
  flex: none;
}
</style>
