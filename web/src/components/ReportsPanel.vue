<script setup lang="ts">
/** Diagnostic reports of failed runs: read one, then download it to share. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Download04Icon } from "@hugeicons/core-free-icons";
import { api, type FailureReports } from "@/api";
import { useFormat } from "@/format";
import { downloadJson } from "@/download";
import { useHome } from "@/state";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "./ui/dialog";

const props = defineProps<{
  /** Newest first, null when the list could not be read. */
  reports: FailureReports | null;
  /** Show this report at once, such as the one of the run that just failed. */
  initial?: string;
}>();
const { t } = useI18n();
const { read } = useHome();
const { stamp } = useFormat();

const selected = shallowRef<string | null>(null);
/** The report as text, null while it is read and undefined when that failed. */
const text = shallowRef<string | null>();
const title = computed(() => {
  const at = props.reports?.find((report) => report.report_id === selected.value)?.timestamp;
  return at ? `${t("ui.report")} · ${stamp(Date.parse(at))}` : t("ui.report");
});

async function show(id: string) {
  selected.value = id;
  text.value = null;
  const report = await read(api.failureReport(id)).catch(() => undefined);
  if (selected.value === id) text.value = report && JSON.stringify(report, null, 2);
}
watch(
  () => props.initial,
  (id) => id && void show(id),
  { immediate: true },
);
</script>

<template>
  <section class="panel grid gap-3">
    <h2>{{ t("ui.reports") }}</h2>
    <p v-if="!reports" class="muted">{{ t("ui.unavailable") }}</p>
    <p v-else-if="!reports.length" class="muted">{{ t("ui.noReports") }}</p>
    <template v-else>
      <ul class="max-h-75 divide-y overflow-auto">
        <li
          v-for="{ report_id: id, timestamp } in reports"
          :key="id"
          class="flex items-center gap-3 py-2"
        >
          <time class="grow text-sm font-semibold" :datetime="timestamp">{{
            stamp(Date.parse(timestamp))
          }}</time>
          <Button
            variant="outline"
            size="sm"
            :aria-label="t('ui.viewReport', { time: stamp(Date.parse(timestamp)) })"
            @click="show(id)"
            >{{ t("ui.view") }}</Button
          >
        </li>
      </ul>
      <p class="muted">{{ t("ui.reportsHint") }}</p>
    </template>
    <Dialog :open="selected !== null" @update:open="(open) => !open && (selected = null)">
      <DialogContent class="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{{ title }}</DialogTitle>
          <DialogDescription>{{ t("ui.reportPrivacy") }}</DialogDescription>
        </DialogHeader>
        <p v-if="text === null" class="muted" role="status">{{ t("ui.loading") }}</p>
        <p v-else-if="text === undefined" class="problem" role="alert">
          {{ t("ui.reportUnavailable") }}
        </p>
        <pre
          v-else
          tabindex="0"
          class="max-h-96 min-w-0 overflow-auto rounded-lg bg-muted p-3 text-xs"
          >{{ text }}</pre>
        <DialogFooter v-if="text">
          <Button size="lg" @click="downloadJson(selected!, text)">
            <HugeiconsIcon :icon="Download04Icon" :stroke-width="2" aria-hidden="true" />{{
              t("ui.download")
            }}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </section>
</template>
