<script setup lang="ts">
import { computed, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  FloppyDiskIcon,
  HistoryIcon,
  RefreshCwIcon,
  RotateCcwIcon,
} from "@hugeicons/core-free-icons";
import { api, type ConfigBackups } from "@/api";
import { Button } from "@/components/ui/button";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import ConfirmDialog from "@/components/ConfirmDialog.vue";
import { Message } from "@/components/ui/message";

const props = defineProps<{ pending: number; disabled?: boolean }>();
const emit = defineEmits<{ save: []; reset: []; revert: [id: string] }>();
const { t } = useI18n();
const { read, config, saved } = useHome();
const { stamp } = useFormat();

const backups = shallowRef<ConfigBackups | null>(null);
const failed = shallowRef<string | null>(null);
const loading = shallowRef(false);
const resetting = shallowRef(false);
const reverting = shallowRef<string | null>(null);

const list = computed(() =>
  Object.entries(backups.value ?? {})
    .map(([id, backup]) => ({
      id,
      invalid: backup.invalid,
      version: backup.version ?? null,
      time: backup.date_time ? Date.parse(backup.date_time) : Number.NaN,
    }))
    .sort((left, right) => (right.time || 0) - (left.time || 0)),
);
const revertText = computed(() =>
  [
    t("settings.backups.confirmText", { id: reverting.value ?? "" }),
    ...(props.pending > 0 ? [t("settings.backups.confirmDrops", { n: props.pending })] : []),
  ].join(" "),
);
const file = computed(() => config.value?.general?.config_file_path ?? null);

async function load() {
  loading.value = true;
  failed.value = null;
  try {
    backups.value = await read(api.backups());
  } catch (error) {
    failed.value = (error as { message?: string }).message ?? t("ui.failed");
  } finally {
    loading.value = false;
  }
}
onMounted(load);
defineExpose({ load });
</script>

<template>
  <div class="backups">
    <section class="block">
      <Button variant="secondary" class="justify-self-start" :disabled="loading" @click="load"
        ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.refresh")
        }}</Button
      >
      <Message v-if="failed" role="alert" tone="error">{{ failed }}</Message>
      <div v-else-if="loading && !backups" role="status">
        <span class="sr-only">{{ t("ui.loading") }}</span>
        <div class="list-skeleton" aria-hidden="true"><i /><i /><i /></div>
      </div>
      <p v-else-if="list.length === 0" class="muted">{{ t("settings.backups.none") }}</p>
      <ul v-else class="list">
        <li v-for="backup in list" :key="backup.id">
          <HugeiconsIcon :icon="HistoryIcon" :stroke-width="2" aria-hidden="true" />
          <div class="grow">
            <strong>{{ Number.isFinite(backup.time) ? stamp(backup.time) : backup.id }}</strong>
            <small class="hint block">{{
              t("settings.backups.meta", { id: backup.id, version: backup.version ?? "–" })
            }}</small>
          </div>
          <span v-if="backup.invalid" class="problem">{{ t("ui.badBackup") }}</span>
          <Button
            v-else
            variant="secondary"
            size="sm"
            :disabled="disabled"
            @click="reverting = backup.id"
            ><HugeiconsIcon :icon="HistoryIcon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.backups.revert")
            }}</Button
          >
        </li>
      </ul>
    </section>

    <section class="block">
      <h3>{{ t("settings.file.title") }}</h3>
      <p class="muted">{{ t("settings.file.hint") }}</p>
      <p v-if="file" class="muted">
        {{ t("settings.file.path") }} <span class="wrap-anywhere text-on-surface">{{ file }}</span>
      </p>
      <div class="actions">
        <Button
          v-if="saved === null && props.pending === 0"
          :disabled="disabled"
          @click="emit('save')"
          ><HugeiconsIcon :icon="FloppyDiskIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.save")
          }}</Button
        >
        <Button variant="secondary" :disabled="disabled" @click="resetting = true"
          ><HugeiconsIcon :icon="RotateCcwIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.reset.action")
          }}</Button
        >
      </div>
      <p v-if="props.pending > 0" class="muted">
        {{ t("settings.applyFirst", { n: props.pending }) }}
      </p>
    </section>

    <ConfirmDialog
      v-model:open="resetting"
      :title="t('settings.reset.title')"
      :description="t('settings.reset.text')"
      :confirm-label="t('settings.reset.action')"
      :icon="RotateCcwIcon"
      danger
      @confirm="emit('reset')"
    />
    <ConfirmDialog
      :open="reverting !== null"
      :title="t('settings.backups.confirmTitle')"
      :description="revertText"
      :confirm-label="t('settings.backups.revert')"
      :icon="HistoryIcon"
      danger
      @update:open="(open) => !open && (reverting = null)"
      @confirm="reverting && emit('revert', reverting)"
    />
  </div>
</template>

<style scoped>
.backups {
  display: grid;
  gap: 28px;
}
.block {
  display: grid;
  gap: 12px;
}
.block + .block {
  border-top: 1px solid var(--outline-variant);
  padding-top: 24px;
}
h3 {
  font-size: 1rem;
  font-weight: 600;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
}
.list li {
  display: flex;
  align-items: center;
  gap: 12px;
  border-bottom: 1px solid var(--outline-variant);
  padding-block: 12px;
}
.list :not([data-slot="button"]) > svg {
  width: 20px;
  color: var(--on-surface-variant);
  flex: none;
}
.grow {
  flex: 1;
  min-width: 0;
}
</style>
