<script setup lang="ts">
/** Device pages and the planning form. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { PlayIcon } from "@hugeicons/core-free-icons";
import { computed, nextTick, onMounted, reactive, ref, shallowRef, useTemplateRef } from "vue";
import { Button } from "@/components/ui/button";
import AbsencesPanel from "@/devices/AbsencesPanel.vue";
import DeviceDetail from "@/devices/DeviceDetail.vue";
import DeviceGlyph from "@/devices/DeviceGlyph.vue";
import PlanButton from "@/devices/PlanButton.vue";
import PlanNotice from "@/devices/PlanNotice.vue";
import ReadingForm from "@/devices/ReadingForm.vue";
import RunCharge from "@/devices/RunCharge.vue";
import RunDialog from "@/devices/RunDialog.vue";
import RunPeriod from "@/devices/RunPeriod.vue";
import WorkloadText from "@/devices/WorkloadText.vue";
import { kindOrder, readingKeys } from "@/devices/model";
import type { HomeStore } from "@/state";
import { useHome } from "@/state";
import { Message } from "@/components/ui/message";
import HomeState from "./HomeState.vue";
import Specimen from "./Specimen.vue";
import { clickAll, fill } from "./act";
import { config } from "./sample";

const { model } = useHome();
const devices = computed(() =>
  kindOrder.flatMap((kind) => model.value.devices.filter((device) => device.kind === kind)),
);
const battery = computed(() => devices.value.find((device) => device.kind === "battery"));
const expired = { expired: computed(() => true) };
const planning = { busy: shallowRef("run") };
const noPlan = { plan: shallowRef(null) };

const readings = readingKeys(config, "battery", "bat1");
const notices = [
  {
    code: "battery_soc_missing",
    message: "No usable fresh state of charge for bat1. It is planned as 35 %.",
    devices: ["bat1"],
  },
  { code: "future_note", message: "A sentence of a newer server.", devices: ["bat1"] },
];
const workloads = [
  "Each live forecast needs 1500 slots. Reduce prediction.hours to limit memory use.",
  "Heat source boiler will be omitted. Set its maximum power.",
  "A sentence of a newer server.",
];
const nameOf = (id: string) => (id === "boiler" ? "Boiler" : id);
const noAbsences = { absences: [], active: null, next: null };
const panels: Record<string, Partial<HomeStore>> = {
  "nothing reported": { read: async () => noAbsences as never },
  "list not loaded": { read: () => Promise.reject(new Error("The server did not answer.")) },
};
// The form asks for a review when its room or time zone changes after the input.
const zones = shallowRef(["living", "guest room"]);
const timezone = shallowRef("Europe/Berlin");
const moved = { timezone: computed(() => timezone.value) };
const review = useTemplateRef("review");
const reversed = useTemplateRef("reversed");
const emptyReading = useTemplateRef("emptyReading");
onMounted(async () => {
  void clickAll(emptyReading.value, '[type="submit"]');
  void fill(reversed.value, '[name="end"]', "2026-09-16T08:00").then(() =>
    clickAll(reversed.value, '[type="submit"]'),
  );
  await clickAll(review.value, '.choice:last-of-type [data-slot="checkbox"]');
  zones.value = ["living"];
  timezone.value = "Europe/Lisbon";
  await nextTick();
});

const open = shallowRef(false);
const slow = shallowRef(false);
const failing = shallowRef(false);
const slowRun = {
  run: () => new Promise<boolean>((done) => setTimeout(() => done(true), 5000)),
};
const failingRun = {
  run: async () => false,
  error: shallowRef("The optimizer found no plan."),
};
const item = { id: "bat1", kind: "battery", min: 10, max: 100, socKey: null } as const;
const charges = reactive([
  { enabled: false, value: "" },
  { enabled: true, value: "64" },
  { enabled: true, value: "140", problem: { field: "soc.bat1", code: "soc" } as const },
]);
const start = "2026-09-16T12:20";
const periods = ref([
  { enabled: false, start, end: "2026-09-16T20:00" },
  { enabled: true, start, end: "2026-09-16T20:00", endHint: "Leave empty for an open end." },
  {
    enabled: true,
    start,
    end: "2026-09-16T08:00",
    problem: { field: "absence", code: "order" } as const,
  },
]);
</script>

<template>
  <Specimen component="DeviceGlyph" title="every kind" panel>
    <div class="flex flex-wrap gap-4">
      <span v-for="kind in kindOrder" :key="kind" class="grid justify-items-center gap-1 text-sm">
        <DeviceGlyph :kind="kind" />{{ kind }}
      </span>
    </div>
  </Specimen>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen
      v-for="device in devices"
      :key="device.id"
      component="DeviceDetail"
      :title="device.kind"
      :source="device.kind"
    >
      <div class="devices">
        <DeviceDetail
          :id="device.id"
          :kind="device.kind"
          :name="device.name"
          :device="device"
          :warnings="device.notices"
          @plan="open = true"
        />
      </div>
    </Specimen>
    <template v-if="battery">
      <Specimen
        v-for="(changes, title) in { 'expired plan': expired, 'no plan': noPlan }"
        :key="title"
        component="DeviceDetail"
        :title="title"
      >
        <div class="devices">
          <HomeState :changes="changes">
            <DeviceDetail
              :id="battery.id"
              kind="battery"
              :name="battery.name"
              :device="title === 'no plan' ? { ...battery, entries: [], reading: null } : battery"
              :warnings="[]"
            />
          </HomeState>
        </div>
      </Specimen>
    </template>
  </div>
  <div class="grid items-start gap-6 lg:grid-cols-2">
    <Specimen
      v-for="(changes, title) in panels"
      :key="title"
      component="AbsencesPanel"
      :title="title"
    >
      <div class="devices">
        <HomeState :changes="changes"><AbsencesPanel :zones="['living']" /></HomeState>
      </div>
    </Specimen>
    <Specimen component="AbsencesPanel" title="room removed and time zone changed">
      <div ref="review" class="devices">
        <HomeState :changes="moved"><AbsencesPanel :zones="zones" /></HomeState>
      </div>
    </Specimen>
    <Specimen component="AbsencesPanel" title="end before start">
      <div ref="reversed" class="devices"><AbsencesPanel :zones="['living']" /></div>
    </Specimen>
    <Specimen component="ReadingForm" title="value missing">
      <div ref="emptyReading" class="devices">
        <ReadingForm :readings="readings" />
      </div>
    </Specimen>
    <Specimen component="ReadingForm" title="nothing to enter">
      <div class="devices"><ReadingForm :readings="[]" /></div>
    </Specimen>
    <Specimen component="RunCharge" title="off, on, refused" panel>
      <div data-form class="grid gap-4" data-source="charge">
        <RunCharge
          v-for="(charge, index) in charges"
          :key="index"
          v-model:enabled="charge.enabled"
          v-model:value="charge.value"
          :item="item"
          name="Home battery"
          :problem="charge.problem"
        />
      </div>
    </Specimen>
    <Specimen component="RunPeriod" title="off, on with a hint, refused" panel>
      <div data-form class="grid gap-4" data-source="period">
        <RunPeriod
          v-for="(period, index) in periods"
          :key="index"
          v-model:enabled="period.enabled"
          v-model:start="period.start"
          v-model:end="period.end"
          label="Family car is plugged in"
          :end-hint="period.endHint"
          :problem="period.problem"
        />
      </div>
    </Specimen>
    <Specimen component="PlanButton" title="ready, while the server plans" panel>
      <div class="flex gap-3">
        <PlanButton
          ><HugeiconsIcon :icon="PlayIcon" :stroke-width="2" aria-hidden="true" />Plan
          now</PlanButton
        >
        <HomeState :changes="planning"
          ><PlanButton
            ><HugeiconsIcon :icon="PlayIcon" :stroke-width="2" aria-hidden="true" />Plan
            now</PlanButton
          ></HomeState
        >
      </div>
    </Specimen>
    <Specimen component="PlanNotice" title="known, new to this page" panel>
      <div class="grid gap-4">
        <PlanNotice v-for="notice in notices" :key="notice.code" :notice="notice" named />
      </div>
    </Specimen>
    <Specimen component="WorkloadText" title="known, with a reason, new to this page" panel>
      <Message tone="warning">
        <WorkloadText v-for="text in workloads" :key="text" :text="text" :name-of="nameOf" />
      </Message>
    </Specimen>
    <Specimen component="RunDialog" title="opens on click" panel>
      <div class="flex flex-wrap gap-3">
        <Button variant="secondary" @click="open = true"
          ><HugeiconsIcon :icon="PlayIcon" :stroke-width="2" aria-hidden="true" />Plan now</Button
        >
        <Button variant="secondary" @click="slow = true"
          ><HugeiconsIcon :icon="PlayIcon" :stroke-width="2" aria-hidden="true" />A run of 5
          seconds</Button
        >
        <Button variant="secondary" @click="failing = true"
          ><HugeiconsIcon :icon="PlayIcon" :stroke-width="2" aria-hidden="true" />A run that
          fails</Button
        >
      </div>
      <RunDialog v-model:open="open" :changed="['bat1']" />
      <HomeState :changes="slowRun"><RunDialog v-model:open="slow" /></HomeState>
      <HomeState :changes="failingRun"><RunDialog v-model:open="failing" /></HomeState>
    </Specimen>
  </div>
</template>
