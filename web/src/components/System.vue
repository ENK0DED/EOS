<script setup lang="ts">
import { computed, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { Effect } from "effect";
import { useIntervalFn } from "@vueuse/core";
import { HugeiconsIcon } from "@hugeicons/vue";
import { PowerIcon, RefreshCwIcon, ServerStack01Icon } from "@hugeicons/core-free-icons";
import ExchangePanel from "./ExchangePanel.vue";
import RuntimePanel from "./RuntimePanel.vue";
import { api } from "@/api";
import { useHome } from "@/state";
import { useFormat } from "@/format";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from "./ui/dialog";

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
const stampOf = (at?: string | null) => (at ? stamp(Date.parse(at)) : "–");
const facts = computed(() => ({
  version: health.value?.version ?? "–",
  started: stampOf(health.value?.started_at),
  last: runtime.value
    ? stampOf(runtime.value.last_run_at)
    : stampOf(health.value?.["energy-management"]?.last_run_datetime),
  zone: timezone.value,
}));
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
    },
    { concurrency: 2 },
  );
const data = shallowRef<Effect.Success<ReturnType<typeof reports>>>();
const loading = shallowRef(false);
const confirming = shallowRef(false);
const notice = shallowRef("");
const providers = computed(() => {
  const r = data.value?.providers;
  if (r?._tag !== "Success") return [];
  const [all, enabled] = r.success;
  return all
    .map((id) => ({ id, on: enabled.includes(id) }))
    .sort((a, b) => Number(b.on) - Number(a.on));
});
const storage = ["cache", "database"] as const;
const disabled = computed(() => !!busy.value || offline.value || loading.value || restarting.value);
async function load() {
  if (loading.value) return;
  loading.value = true;
  try {
    void checkRuntime();
    void loadLog();
    data.value = await read(reports());
  } finally {
    loading.value = false;
  }
}
onMounted(load);
async function update(id?: string) {
  notice.value = "";
  if (await updateForecast(id)) {
    notice.value = "updated";
    await refresh();
    await load();
  }
}
async function maintain(key: (typeof storage)[number]) {
  notice.value = "";
  if (await execute(key === "cache" ? api.clearExpired() : api.saveDatabase(), key)) {
    notice.value = "saved";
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
      notice.value = "saved";
      await load();
    } else if (++attempts >= 15) {
      pause();
      notice.value = "restartTimeout";
    }
  },
  4000,
  { immediate: false },
);
async function restart() {
  confirming.value = false;
  previous = health.value;
  attempts = 0;
  notice.value = "";
  if (await execute(api.restart(), "restart")) resume();
}
</script>
<template>
  <div class="page-title line flex-wrap">
    <h1>{{ t("ui.system") }}</h1>
    <Button
      variant="outline"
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
  <div role="status" class="notice" v-if="notice || restarting || loading">
    {{ t("ui." + (restarting ? "restarting" : loading ? "loading" : notice)) }}
  </div>
  <div class="sections">
    <section class="panel">
      <h2>
        <HugeiconsIcon :icon="ServerStack01Icon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.health")
        }}
      </h2>
      <dl>
        <div v-for="(value, key) in facts" :key="key">
          <dt>{{ t("ui." + key) }}</dt>
          <dd>{{ value }}</dd>
        </div>
      </dl>
      <Button variant="outline" :disabled="disabled" @click="confirming = true"
        ><HugeiconsIcon :icon="PowerIcon" :stroke-width="2" aria-hidden="true" />{{
          t("ui.restart")
        }}</Button
      >
    </section>
    <section class="panel providers">
      <h2>{{ t("ui.providers") }}</h2>
      <p v-if="data?.providers._tag === 'Failure'">{{ t("ui.unavailable") }}</p>
      <ul v-else>
        <li v-for="{ id, on } in providers" :key="id">
          <strong>{{ id }}</strong>
          <span :class="{ active: on }">{{
            t(!on ? "ui.disabled" : missingProviders.includes(id) ? "ui.noData" : "ui.enabled")
          }}</span>
          <Button
            v-if="on"
            size="icon"
            variant="outline"
            :disabled="disabled || !!pendingRun"
            :aria-label="t('ui.refresh') + ' ' + id"
            @click="update(id)"
            ><HugeiconsIcon :icon="RefreshCwIcon" :stroke-width="2" aria-hidden="true"
          /></Button>
        </li>
      </ul>
    </section>
    <RuntimePanel v-if="runtime" :info="runtime" />
    <section v-for="key in storage" :key="key" class="panel">
      <h2>{{ t("ui." + key) }}</h2>
      <template v-if="data">
        <p v-if="data[key]._tag === 'Failure'">{{ t("ui.unavailable") }}</p>
        <p v-else-if="!Object.keys(data[key].success).length">{{ t("ui.noEntries") }}</p>
        <details v-else>
          <summary>{{ t("ui.details") }}</summary>
          <pre tabindex="0">{{ JSON.stringify(data[key].success, null, 2) }}</pre>
        </details>
      </template>
      <Button variant="outline" :disabled="disabled" @click="maintain(key)">{{
        t(key === "cache" ? "ui.clear" : "ui.saveDb")
      }}</Button>
    </section>
    <ExchangePanel />
    <section class="panel logs" :aria-busy="!logResult">
      <h2>{{ t("ui.log") }}</h2>
      <form class="flex flex-wrap gap-2" @submit.prevent="loadLog">
        <select v-model="level" :aria-label="t('ui.logLevel')">
          <option value="">{{ t("ui.logLevel") }}</option>
          <option v-for="name in ['DEBUG', 'INFO', 'WARNING', 'ERROR', 'CRITICAL']" :key="name">
            {{ name }}
          </option>
        </select>

        <input
          type="search"
          v-model="component"
          :aria-label="t('ui.component')"
          :placeholder="t('ui.component')"
        />
        <input
          type="search"
          v-model="contains"
          :aria-label="t('ui.contains')"
          :placeholder="t('ui.contains')"
        />
        <Button
          :disabled="!logResult || busy !== null || offline || restarting"
          type="submit"
          variant="outline"
          >{{ t("ui.filter") }}</Button
        >
      </form>
      <p v-if="!logResult" aria-live="polite">{{ t("ui.loadingLog") }}</p>
      <p v-else-if="logResult._tag === 'Failure'">{{ t("ui.unavailable") }}</p>
      <template v-else>
        <p v-if="!logResult.success.length">{{ t("ui.noEntries") }}</p>
        <ol v-else tabindex="0">
          <li v-for="(log, index) in logResult.success" :key="index">
            <time>{{ stampOf(log.time) }}</time>
            <strong>{{ typeof log.level === "string" ? log.level : log.level.name }}</strong>
            <span>{{ log.message }}</span>
          </li>
        </ol>
      </template>
    </section>
  </div>
  <Dialog v-model:open="confirming">
    <DialogContent>
      <DialogHeader
        ><DialogTitle>{{ t("ui.restart") }}</DialogTitle
        ><DialogDescription>{{ t("ui.restartHint") }}</DialogDescription></DialogHeader
      >
      <DialogFooter
        ><Button variant="outline" @click="confirming = false">{{ t("ui.cancel") }}</Button
        ><Button :disabled="disabled" @click="restart">{{ t("ui.restart") }}</Button></DialogFooter
      >
    </DialogContent>
  </Dialog>
</template>
<style scoped>
form :is(input, select) {
  min-width: 0;
  max-width: 100%;
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 6px;
  background: var(--card);
}
.sections {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 18px;
  align-items: start;
  font-size: 14px;
  overflow-wrap: anywhere;
}
.panel {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 18px;
}
.panel > button {
  justify-self: start;
  white-space: normal;
  height: auto;
}
h2,
li {
  display: flex;
  align-items: center;
  gap: 12px;
}
h2 svg,
.active {
  color: var(--good);
}
dl > div {
  display: grid;
  gap: 2px;
  margin-bottom: 12px;
}
dt,
p,
time,
ul span {
  color: var(--quiet);
}
dd {
  font-weight: 600;
}
ul,
ol,
pre {
  overflow: auto;
  max-height: 300px;
}
li {
  padding-block: 10px;
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
li:first-child {
  padding-top: 0;
}
ul span {
  margin-left: auto;
}
ol span {
  flex: 1 1 270px;
  white-space: pre-wrap;
}
.logs {
  grid-column: 1/-1;
}
summary {
  cursor: pointer;
  color: var(--primary);
}
pre {
  margin-top: 8px;
  font-size: 13px;
  background: var(--muted);
  border-radius: 8px;
  padding: 12px;
}
@media (max-width: 720px) {
  .sections {
    grid-template-columns: minmax(0, 1fr);
  }
}
</style>
