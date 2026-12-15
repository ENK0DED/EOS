<script setup lang="ts">
import { computed, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { HistoryIcon, RotateCcwIcon, FloppyDiskIcon } from "@hugeicons/core-free-icons";
import { api, type ConfigBackups } from "@/api";
import { Button } from "@/components/ui/button";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import ConfirmDialog from "@/components/ConfirmDialog.vue";

const props = defineProps<{ pending: number; disabled?: boolean }>();
const emit = defineEmits<{ save: []; reset: []; revert: [id: string] }>();
const { t } = useI18n();
const { read, config, unsaved } = useHome();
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
      <h2>{{ t("settings.file.title") }}</h2>
      <p class="lead">{{ t("settings.file.hint") }}</p>
      <p v-if="file" class="path">
        <span>{{ t("settings.file.path") }}</span> <span class="file">{{ file }}</span>
      </p>
      <p class="state" role="status">
        {{ unsaved ? t("settings.status.unsaved") : t("settings.status.saved") }}
      </p>
      <div class="actions">
        <Button size="lg" :disabled="disabled || props.pending > 0" @click="emit('save')"
          ><HugeiconsIcon :icon="FloppyDiskIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.save")
          }}</Button
        >
        <Button variant="outline" size="lg" :disabled="disabled" @click="resetting = true"
          ><HugeiconsIcon :icon="RotateCcwIcon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.reset.action")
          }}</Button
        >
      </div>
      <p v-if="props.pending > 0" class="note">
        {{ t("settings.applyFirst", { n: props.pending }) }}
      </p>
    </section>

    <section class="block">
      <div class="line">
        <h2>{{ t("settings.backups.title") }}</h2>
        <Button variant="ghost" size="sm" :disabled="loading" @click="load">{{
          t("ui.refresh")
        }}</Button>
      </div>
      <p class="lead">{{ t("settings.backups.hint") }}</p>
      <p v-if="failed" class="error" role="alert">{{ failed }}</p>
      <p v-else-if="loading && !backups" class="note">{{ t("ui.loading") }}</p>
      <p v-else-if="list.length === 0" class="note">{{ t("settings.backups.none") }}</p>
      <ul v-else class="list">
        <li v-for="backup in list" :key="backup.id">
          <HugeiconsIcon :icon="HistoryIcon" :stroke-width="2" aria-hidden="true" />
          <div class="grow">
            <strong>{{ Number.isFinite(backup.time) ? stamp(backup.time) : backup.id }}</strong>
            <small>{{
              t("settings.backups.meta", { id: backup.id, version: backup.version ?? "–" })
            }}</small>
          </div>
          <span v-if="backup.invalid" class="error">{{ t("ui.badBackup") }}</span>
          <Button
            v-else
            variant="outline"
            size="sm"
            :disabled="disabled"
            @click="reverting = backup.id"
            >{{ t("settings.backups.revert") }}</Button
          >
        </li>
      </ul>
    </section>

    <ConfirmDialog
      v-model:open="resetting"
      :title="t('settings.reset.title')"
      :description="t('settings.reset.text')"
      :confirm-label="t('settings.reset.action')"
      danger
      @confirm="emit('reset')"
    />
    <ConfirmDialog
      :open="reverting !== null"
      :title="t('settings.backups.confirmTitle')"
      :description="t('settings.backups.confirmText', { id: reverting ?? '' })"
      :confirm-label="t('settings.backups.revert')"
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
  border-top: 1px solid var(--border);
  padding-top: 24px;
}
.lead,
.note,
.path span {
  color: var(--quiet);
  font-size: 14px;
}
.path .file {
  font-size: 14px;
  overflow-wrap: anywhere;
}
.state {
  font-weight: 600;
  font-size: 14px;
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
  gap: 8px;
}
.list li {
  display: flex;
  align-items: center;
  gap: 12px;
  border: 1px solid var(--border);
  border-radius: 14px;
  padding: 12px 14px;
}
.list svg {
  width: 18px;
  color: var(--quiet);
  flex: none;
}
.grow {
  flex: 1;
  min-width: 0;
}
.grow small {
  display: block;
  color: var(--quiet);
  font-size: 13px;
  overflow-wrap: anywhere;
}
.error {
  color: var(--danger);
  font-size: 14px;
}
</style>
