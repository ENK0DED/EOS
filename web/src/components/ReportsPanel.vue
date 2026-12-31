<script setup lang="ts">
/** Diagnostic reports of failed runs: read one, then download it to share. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowRight01Icon, Download04Icon } from "@hugeicons/core-free-icons";
import { api, type FailureReports } from "@/api";
import { useFormat } from "@/format";
import { downloadJson } from "@/download";
import { useHome } from "@/state";
import { Message } from "@/components/ui/message";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogBody,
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
  return at ? t("ui.reportAt", { time: stamp(Date.parse(at)) }) : t("ui.report");
});

async function show(id: string) {
  selected.value = id;
  text.value = null;
  const report = await read(api.failureReport(id)).catch(() => undefined);
  if (selected.value === id) text.value = report;
}
watch(
  () => props.initial,
  (id) => id && void show(id),
  { immediate: true },
);
</script>

<template>
  <section class="grid gap-3">
    <p v-if="!reports" class="muted">{{ t("ui.unavailable") }}</p>
    <p v-else-if="!reports.length" class="muted">{{ t("ui.noReports") }}</p>
    <template v-else>
      <ul class="divide-y md:max-h-75 md:overflow-auto">
        <li v-for="{ report_id: id, timestamp } in reports" :key="id">
          <button
            type="button"
            class="flex min-h-11 w-full cursor-pointer items-center justify-between gap-3 text-start text-sm font-semibold hover:text-primary"
            :aria-label="t('ui.viewReport', { time: stamp(Date.parse(timestamp)) })"
            @click="show(id)"
          >
            <time :datetime="timestamp">{{ stamp(Date.parse(timestamp)) }}</time>
            <HugeiconsIcon
              :icon="ArrowRight01Icon"
              :stroke-width="2"
              aria-hidden="true"
              class="size-5 flex-none"
            />
          </button>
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
        <DialogBody>
          <p v-if="text === null" class="muted" role="status">{{ t("ui.loading") }}</p>
          <Message v-else-if="text === undefined" role="alert" tone="error">
            {{ t("ui.reportUnavailable") }}
          </Message>
          <pre
            v-else
            tabindex="0"
            class="min-w-0 overflow-x-auto rounded-lg bg-surface-container p-3 text-sm"
            >{{ text }}</pre>
        </DialogBody>
        <DialogFooter v-if="text">
          <Button @click="downloadJson(selected!, text)">
            <HugeiconsIcon :icon="Download04Icon" :stroke-width="2" aria-hidden="true" />{{
              t("ui.download")
            }}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </section>
</template>
