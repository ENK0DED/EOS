<script setup lang="ts">
import { computed, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { Effect } from "effect";
import { useIntervalFn } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Alert02Icon,
  ArrowDataTransferHorizontalIcon,
  ArrowLeft01Icon,
  CalendarClockIcon,
  CloudServerIcon,
  Database02Icon,
  File01Icon,
  CleaningBucketIcon,
  FilterHorizontalIcon,
  FloppyDiskIcon,
  LoaderCircleIcon,
  PowerIcon,
  RefreshCwIcon,
  ServerStack01Icon,
  UnfoldLessIcon,
  UnfoldMoreIcon,
} from "@hugeicons/core-free-icons";
import { Select } from "@ui-sdk/vue/select";
import { toast } from "./ui/toast";
import SelectOptions from "@/components/SelectOptions.vue";
import { Field, FieldLabel } from "@ui-sdk/vue/field";
import SearchInput from "./SearchInput.vue";
import { useProviders } from "@/settings/providernames";
import { Badge } from "./ui/badge";
import DeliveryFacts from "./DeliveryFacts.vue";
import ExchangePanel from "./ExchangePanel.vue";
import ReportsPanel from "./ReportsPanel.vue";
import RuntimeNotes from "./RuntimeNotes.vue";
import RuntimeTasks from "./RuntimeTasks.vue";
import { useRoute } from "vue-router";
import { keepFocus } from "@/focus";
import { api, isNotFound } from "@/api";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import IconButton from "@/components/IconButton.vue";
import { Message } from "@/components/ui/message";
import { Button } from "./ui/button";
import ConfirmDialog from "./ConfirmDialog.vue";

const { t } = useI18n();
const {
  runtime,
  checkRuntime,
  updateForecast,
  pendingRun,
  health,
  timezone,
  execute,
  busy,
  offline,
  read,
  refresh,
  missingProviders,
} = useHome();
const { stamp } = useFormat();
const at = (time?: string | null) => (time ? stamp(Date.parse(time)) : t("ui.notYet"));
const facts = computed(() => {
  const server = runtime.value;
  const run = server ? server.last_run_at : health.value?.["energy-management"]?.last_run_datetime;
  return {
    version: health.value?.version ?? t("ui.unavailable"),
    started: health.value ? at(health.value.started_at) : t("ui.unavailable"),
    last: at(run),
    zone: timezone.value,
    ...(server && { runtimeQueued: server.queued, runtimeRevision: server.revision }),
  };
});
const storageFacts = computed(() => {
  const server = runtime.value;
  return (
    server && {
      runtimeActive: server.storage.active,
      runtimeRequested: server.storage.requested,
      runtimePending: server.storage.pending,
      runtimeSaved: at(server.last_save_at),
    }
  );
});
const levels = computed(() => [
  { value: "", label: t("ui.allLevels") },
  ...["DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"].map((value) => ({ value, label: value })),
]);
const level = shallowRef("");
const contains = shallowRef("");
const component = shallowRef("");
const queryLog = () =>
  Effect.result(
    api.logs(60, {
      level: level.value || undefined,
      component: component.value.trim() || undefined,
      contains: contains.value.trim() || undefined,
    }),
  );
const logResult = shallowRef<Effect.Success<ReturnType<typeof queryLog>>>();
let logRequest = 0;
async function loadLog() {
  const request = ++logRequest;
  logResult.value = undefined;
  const result = await read(queryLog());
  if (request === logRequest) logResult.value = result;
}

const reports = () =>
  Effect.all(
    {
      providers: Effect.result(Effect.all([api.providers(), api.providers(true)])),
      cache: Effect.result(api.cache()),
      database: Effect.result(api.database()),
      failures: Effect.result(api.failureReports()),
    },
    { concurrency: 2 },
  );
const data = shallowRef<Effect.Success<ReturnType<typeof reports>>>();
const loading = shallowRef(false);
const confirming = shallowRef(false);
/** The server did not come back in time. */
const late = shallowRef(false);
const { nameOf, areaOf, fullName } = useProviders();
/** Every source with what the server last knew about it, those that are in use first. */
const providers = computed(() => {
  const r = data.value?.providers;
  // The server reports on every source in use, which helps if it cannot list them all.
  const seen = new Map(runtime.value?.providers?.map((source) => [source.id, source]));
  const used = [...seen.keys()];
  // Until the list is here, only the failures are certain.
  const known = r ? used : used.filter((id) => seen.get(id)?.failure);
  const [all, enabled] = r?._tag === "Success" ? r.success : [known, known];
  // A failure stays visible, also of a source that is not in the list.
  const failed = [...seen.values()].flatMap(({ id, failure }) =>
    failure && !all.includes(id) ? [id] : [],
  );
  return [...all, ...failed]
    .map((id) => {
      const { failure = null, updated_at: updated = null } = seen.get(id) ?? {};
      return {
        id,
        on: enabled.includes(id),
        failure,
        label: fullName(id),
        about: [areaOf(id), updated && t("ui.updatedAt", { time: stamp(Date.parse(updated)) })]
          .filter(Boolean)
          .join(", "),
      };
    })
    .sort((a, b) => Number(b.on) - Number(a.on));
});
const everySource = shallowRef(false);
const shown = computed(() =>
  everySource.value ? providers.value : providers.value.filter(({ on, failure }) => on || failure),
);
/** What helps against the reason of a failure. */
const remedies: Record<string, string> = {
  timeout: "runtimeConnection",
  connection: "runtimeConnection",
  http: "runtimeService",
  limit: "runtimeLimit",
  invalid: "runtimeInvalid",
};
const route = useRoute();
/** Undefined on a server without reports. */
const failures = computed(() => {
  const answer = data.value?.failures;
  if (!answer) return;
  if (answer._tag === "Success") return answer.success;
  return isNotFound(answer.failure) ? undefined : null;
});
const storage = ["cache", "database"] as const;
const disabled = computed(() => !!busy.value || offline.value || loading.value || restarting.value);
async function load() {
  if (loading.value) return;
  const refocus = keepFocus();
  loading.value = true;
  try {
    void checkRuntime();
    void loadLog();
    data.value = await read(reports());
  } finally {
    loading.value = false;
    refocus();
  }
}
onMounted(load);
async function update(id?: string) {
  late.value = false;
  if (await updateForecast(id)) toast(t("ui.updated"));
  // Some providers may be updated also after a failure, whose message stays.
  await refresh();
  await load();
}
async function maintain(key: (typeof storage)[number]) {
  late.value = false;
  if (await execute(key === "cache" ? api.clearExpired() : api.saveDatabase(), key)) {
    toast(t("ui.saved"));
    await load();
  }
}
let previous = health.value;
let attempts = 0;
const {
  pause,
  resume,
  isActive: restarting,
} = useIntervalFn(
  async () => {
    await refresh(false);
    if (
      !offline.value &&
      (health.value?.started_at !== previous?.started_at || health.value?.pid !== previous?.pid)
    ) {
      pause();
      toast(t("ui.restarted"));
      await load();
    } else if (++attempts >= 15) {
      pause();
      late.value = true;
    }
  },
  4000,
  { immediate: false },
);
async function restart() {
  confirming.value = false;
  previous = health.value;
  attempts = 0;
  late.value = false;
  if (await execute(api.restart(), "restart")) resume();
}
</script>
<template>
  <RouterLink :to="{ name: 'settings' }" class="back mb-3"
    ><HugeiconsIcon :icon="ArrowLeft01Icon" :stroke-width="2" aria-hidden="true" />{{
      t("ui.settings")
    }}</RouterLink
  >
  <div class="page-title line flex-wrap">
    <h1>{{ t("ui.system") }}</h1>
    <Button
      variant="secondary"
      :disabled="disabled"
      @click="
        refresh();
        load();
      "
      ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true" />{{
        t("ui.refresh")
      }}</Button
    >
  </div>
  <p role="status" class="sr-only">{{ loading ? t("ui.loading") : "" }}</p>
  <Message
    role="status"
    v-if="restarting || late"
    :tone="restarting ? 'info' : 'warning'"
    page
    :busy="restarting"
    :icon="restarting ? LoaderCircleIcon : undefined"
  >
    {{ t(restarting ? "ui.restarting" : "ui.restartTimeout") }}
  </Message>
  <div class="sections">
    <section class="panel">
      <h2>
        <HugeiconsIcon :icon="ServerStack01Icon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.health")
        }}
      </h2>
      <RuntimeNotes v-if="runtime" :info="runtime" />
      <dl class="facts rows">
        <div v-for="(value, key) in facts" :key="key">
          <dt>{{ t("ui." + key) }}</dt>
          <dd>{{ value }}</dd>
        </div>
      </dl>
      <Button
        variant="secondary"
        class="justify-self-start"
        :disabled="disabled"
        @click="confirming = true"
        ><HugeiconsIcon :icon="PowerIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.restart")
        }}</Button
      >
    </section>
    <section v-if="runtime" class="panel">
      <h2>
        <HugeiconsIcon
          :icon="ArrowDataTransferHorizontalIcon"
          :stroke-width="2"
          aria-hidden="true"
        />{{ t("ui.runtimeDelivery") }}
      </h2>
      <DeliveryFacts :info="runtime" />
    </section>
    <section class="panel wide">
      <h2>
        <HugeiconsIcon :icon="CloudServerIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.providers")
        }}
      </h2>
      <p v-if="data?.providers._tag === 'Failure'" class="muted">{{ t("ui.unavailable") }}</p>
      <template v-if="data || shown.length">
        <p v-if="data?.providers._tag === 'Success' && !shown.length" class="muted">
          {{ t("ui.noProviders") }}
        </p>
        <ul v-if="shown.length" class="sources">
          <li v-for="{ id, on, failure, label, about } in shown" :key="id">
            <div class="row-text">
              <strong>{{ nameOf(id) }}</strong>
              <small v-if="about" class="hint block first-letter:uppercase">{{ about }}</small>
              <code v-if="nameOf(id) !== id" class="text-xs">{{ id }}</code>
              <p v-if="failure" class="problem">
                {{ t("ui." + (remedies[failure] ?? "runtimeSettings")) }} <code>{{ failure }}</code>
              </p>
            </div>
            <Badge
              :variant="!on ? 'neutral' : missingProviders.includes(id) ? 'warning' : 'success'"
              >{{
                t(!on ? "ui.disabled" : missingProviders.includes(id) ? "ui.noData" : "ui.enabled")
              }}</Badge
            >
            <IconButton
              v-if="on"
              size="icon"
              variant="secondary"
              :disabled="disabled || !!pendingRun"
              :label="t('ui.refresh') + ' ' + label"
              @click="update(id)"
              ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true"
            /></IconButton>
          </li>
        </ul>
        <Button
          v-if="providers.some(({ on, failure }) => !on && !failure)"
          variant="secondary"
          class="justify-self-start"
          :aria-expanded="everySource"
          @click="everySource = !everySource"
          ><HugeiconsIcon
            :icon="everySource ? UnfoldLessIcon : UnfoldMoreIcon"
            :stroke-width="2"
            aria-hidden="true"
          />{{
            t(everySource ? "ui.fewerProviders" : "ui.allProviders", { n: providers.length })
          }}</Button
        >
      </template>
    </section>
    <section class="panel wide">
      <h2>
        <HugeiconsIcon :icon="Database02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.storage")
        }}
      </h2>
      <div class="columns">
        <dl v-if="storageFacts" class="facts rows">
          <div v-for="(value, key) in storageFacts" :key="key">
            <dt>{{ t("ui." + key) }}</dt>
            <dd>{{ value }}</dd>
          </div>
        </dl>
        <div class="grid grid-cols-1 content-start gap-5">
          <div v-for="key in storage" :key="key" class="grid grid-cols-1 gap-1">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <h3 class="text-sm font-semibold">{{ t("ui." + key) }}</h3>
              <Button variant="secondary" :disabled="disabled" @click="maintain(key)"
                ><HugeiconsIcon
                  :icon="key === 'cache' ? CleaningBucketIcon : FloppyDiskIcon"
                  :stroke-width="2"
                  aria-hidden="true"
                />{{ t(key === "cache" ? "ui.clear" : "ui.saveDb") }}</Button
              >
            </div>
            <template v-if="data">
              <p v-if="data[key]._tag === 'Failure'" class="muted">{{ t("ui.unavailable") }}</p>
              <p v-else-if="!Object.keys(data[key].success).length" class="muted">
                {{ t("ui.noEntries") }}
              </p>
              <details v-else>
                <summary>{{ t("ui.details") }}</summary>
                <pre tabindex="0">{{ JSON.stringify(data[key].success, null, 2) }}</pre>
              </details>
            </template>
          </div>
        </div>
      </div>
      <ExchangePanel />
    </section>
    <section v-if="failures !== undefined" class="panel wide">
      <h2>
        <HugeiconsIcon :icon="Alert02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.reports")
        }}
      </h2>
      <ReportsPanel
        :reports="failures"
        :initial="typeof route.query.report === 'string' ? route.query.report : undefined"
      />
    </section>
    <section v-if="runtime?.jobs.length || runtime?.operations.length" class="panel wide">
      <h2>
        <HugeiconsIcon :icon="CalendarClockIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.runtimeJobs")
        }}
      </h2>
      <RuntimeTasks :info="runtime" />
    </section>
    <section class="panel logs" :aria-busy="!logResult">
      <h2>
        <HugeiconsIcon :icon="File01Icon" :stroke-width="2" aria-hidden="true" />{{ t("ui.log") }}
      </h2>
      <form @submit.prevent="loadLog">
        <Field
          ><FieldLabel>{{ t("ui.logLevel") }}</FieldLabel
          ><Select v-model="level"><SelectOptions :options="levels" /></Select
        ></Field>
        <Field
          ><FieldLabel>{{ t("ui.component") }}</FieldLabel><SearchInput v-model="component"
        /></Field>
        <Field
          ><FieldLabel>{{ t("ui.contains") }}</FieldLabel><SearchInput v-model="contains"
        /></Field>
        <Button
          :disabled="!logResult || busy !== null || offline || restarting"
          type="submit"
          variant="secondary"
          ><HugeiconsIcon :icon="FilterHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
            t("ui.filter")
          }}</Button
        >
      </form>
      <p v-if="!logResult" class="muted" aria-live="polite">{{ t("ui.loadingLog") }}</p>
      <p v-else-if="logResult._tag === 'Failure'" class="muted">{{ t("ui.unavailable") }}</p>
      <template v-else>
        <p v-if="!logResult.success.length" class="muted">{{ t("ui.noEntries") }}</p>
        <ol v-else tabindex="0">
          <li v-for="(log, index) in logResult.success" :key="index">
            <time>{{ log.time ? stamp(Date.parse(log.time)) : "–" }}</time>
            <strong>{{ typeof log.level === "string" ? log.level : log.level.name }}</strong>
            <span>{{ log.message }}</span>
          </li>
        </ol>
      </template>
    </section>
  </div>
  <ConfirmDialog
    v-model:open="confirming"
    :title="t('ui.restart')"
    :description="t('ui.restartHint')"
    :confirm-label="t('ui.restart')"
    :icon="RefreshCwIcon"
    :disabled="disabled"
    @confirm="restart"
  />
</template>
<style scoped>
/* Two panels share a row. One without a neighbour takes all of it. */
.sections {
  display: flex;
  flex-wrap: wrap;
  gap: 20px;
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}
.sections > .panel {
  display: grid;
  flex: 1 1 40%;
  grid-template-columns: minmax(0, 1fr);
  align-content: start;
  gap: 20px;
  min-width: 0;
}
.sections > :is(.wide, .logs) {
  flex-basis: 100%;
}
.sources,
.columns {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  column-gap: 40px;
}
.columns {
  row-gap: 20px;
}
h2,
li {
  display: flex;
  align-items: center;
  gap: 12px;
}
h2 svg {
  flex: none;
  color: var(--primary);
}
form {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr)) auto;
  align-items: center;
  gap: 12px;
}
form > :last-child {
  justify-self: start;
}
time {
  color: var(--on-surface-variant);
}
ol,
pre {
  overflow: auto;
  max-height: 300px;
}
li {
  padding-block: 10px;
  border-bottom: 1px solid var(--outline-variant);
}
ol li:first-child {
  padding-top: 0;
}
/* The times, levels and messages of all entries stand below each other. */
ol {
  display: grid;
  grid-template-columns: auto auto minmax(0, 1fr);
  column-gap: 12px;
}
ol li {
  display: grid;
  grid-column: 1/-1;
  grid-template-columns: subgrid;
  align-items: baseline;
}
ol span {
  white-space: pre-wrap;
}
.row-text {
  flex: 1;
  min-width: 0;
}
pre {
  margin-top: 8px;
  background: var(--surface-container);
  border-radius: 8px;
  padding: 12px;
}
/* Also with large letters, which need more room. */
@media (width < 1200px), (width < 75em) {
  form {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
@media (width < 840px) {
  .sections > .panel {
    flex-basis: 100%;
  }
  .sources,
  .columns,
  form {
    grid-template-columns: minmax(0, 1fr);
  }
  ol span {
    grid-column: 1/-1;
  }
}
</style>
