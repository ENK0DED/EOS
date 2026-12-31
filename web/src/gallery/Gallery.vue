<script setup lang="ts">
/** Every component in every variant, and every element that is no component yet. */
import { nextTick, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Button } from "@/components/ui/button";
import uses from "virtual:uses";
import ControlSamples from "./ControlSamples.vue";
import DeviceSamples from "./DeviceSamples.vue";
import EnergySamples from "./EnergySamples.vue";
import ModelSamples from "./ModelSamples.vue";
import OneOffs from "./OneOffs.vue";
import PaletteSamples from "./PaletteSamples.vue";
import PickerSamples from "./PickerSamples.vue";
import SettingsSamples from "./SettingsSamples.vue";
import SharedSamples from "./SharedSamples.vue";
import SourceSamples from "./SourceSamples.vue";
import SystemSamples from "./SystemSamples.vue";
import ValueControlSamples from "./ValueControlSamples.vue";
import "@/devices/form.css";

const { t } = useI18n();
const parts = [
  { id: "palette", title: "Colors", samples: PaletteSamples },
  { id: "shared", title: "Shared looks", samples: SharedSamples },
  { id: "controls", title: "Controls", samples: ControlSamples },
  { id: "energy", title: "Energy", samples: EnergySamples },
  { id: "devices", title: "Devices", samples: DeviceSamples },
  { id: "models", title: "Models", samples: ModelSamples },
  { id: "settings", title: "Settings", samples: SettingsSamples },
  { id: "sources", title: "Sources and devices", samples: SourceSamples },
  { id: "values", title: "Times, directions and tables", samples: ValueControlSamples },
  { id: "pickers", title: "Pickers", samples: PickerSamples },
  { id: "system", title: "System", samples: SystemSamples },
];
const show = (id: string) => document.getElementById("part-" + id)?.scrollIntoView();

/** Samples must not navigate away. */
function stay(event: MouseEvent) {
  if ((event.target as Element).closest("a")) event.preventDefault();
}
/** Components that only show up inside the samples of others, with the files that use them. */
function withoutSample() {
  const files = new Map<string, Set<string>>();
  for (const { tag, file } of uses) {
    if (document.querySelector(`[data-specimen="${tag}"]`)) continue;
    files.set(tag, (files.get(tag) ?? new Set()).add(file));
  }
  return Array.from(files, ([tag, found]) => ({ tag, files: [...found].join(", ") })).sort(
    (left, right) => left.tag.localeCompare(right.tag),
  );
}
const nested = shallowRef<ReturnType<typeof withoutSample>>([]);
// The table of the large forecast is closed at first. Open it so that it can be copied.
onMounted(async () => {
  nested.value = withoutSample();
  await nextTick();
  document.querySelector<HTMLElement>('[data-source="forecast"] .table-wrap button')?.click();
});
</script>

<template>
  <div class="grid gap-10" @click.capture="stay" @submit.capture.prevent>
    <header class="grid gap-3">
      <h1>{{ t("ui.gallery") }}</h1>
      <p class="muted">
        Every sample is the real component with a made-up home. Nothing here reads or changes your
        household.
      </p>
      <nav aria-label="Gallery" class="flex flex-wrap gap-1">
        <Button
          v-for="{ id, title } in [
            ...parts,
            { id: 'nested', title: 'Inside other samples' },
            { id: 'oneoffs', title: 'Not componentized' },
          ]"
          :key="id"
          variant="text"
          size="sm"
          @click="show(id)"
        >
          <HugeiconsIcon :icon="ArrowDown01Icon" :stroke-width="2" aria-hidden="true" />{{ title }}
        </Button>
      </nav>
    </header>
    <section
      v-for="{ id, title, samples } in parts"
      :id="'part-' + id"
      :key="id"
      class="grid gap-6"
    >
      <h2 class="border-b pb-2">{{ title }}</h2>
      <component :is="samples" />
    </section>
    <section id="part-nested" class="grid gap-3">
      <div class="border-b pb-2">
        <h2>Inside other samples</h2>
        <p class="muted">
          These components have no sample of their own. The samples above show them as part of the
          files named here.
        </p>
      </div>
      <dl class="grid gap-x-6 gap-y-2 text-sm sm:grid-cols-2 lg:grid-cols-3">
        <div v-for="{ tag, files } in nested" :key="tag" class="min-w-0 wrap-anywhere">
          <dt class="font-semibold">{{ tag }}</dt>
          <dd class="text-on-surface-variant">{{ files }}</dd>
        </div>
      </dl>
    </section>
    <section id="part-oneoffs" class="grid gap-8">
      <div class="border-b pb-2">
        <h2>Not componentized</h2>
        <p class="muted">
          One-off elements and one-off styles, grouped by what they look like. The last line shows
          the measured size and weight of the first text, radius and padding.
        </p>
      </div>
      <OneOffs />
    </section>
  </div>
</template>
