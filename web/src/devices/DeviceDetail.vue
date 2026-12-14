<script setup lang="ts">
import { computed, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { RouterLink } from "vue-router";
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  CalendarClockIcon,
  ArrowLeft01Icon,
  RefreshCwIcon,
  SlidersHorizontalIcon,
  Alert02Icon,
} from "@hugeicons/core-free-icons";
import type { Device } from "@/domain";
import { useFormat } from "@/format";
import { useHome } from "@/state";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import AbsencesPanel from "./AbsencesPanel.vue";
import DeviceGlyph from "./DeviceGlyph.vue";
import ReadingForm from "./ReadingForm.vue";
import {
  configPath,
  deviceFacts,
  deviceKey,
  readingKeys,
  roomBands,
  segments,
  zonesOf,
  type DeviceKind,
  type Fact,
  type WindowGroup,
  type WindowInfo,
} from "./model";
import { bandClass, modeLabel, type Warning } from "./modes";

const props = defineProps<{
  id: string;
  kind: DeviceKind;
  name: string;
  device: Device | null;
  warnings: readonly Warning[];
}>();
const emit = defineEmits<{ plan: [ids: string[]] }>();
const { t, te, locale } = useI18n();
const { num, money, stamp, time } = useFormat();
const { config, thermal, plan, now, expired } = useHome();

const label = (mode: string) => modeLabel(props.kind, mode, t, te);
const parts = computed(() => segments(props.device?.entries ?? []));
const current = computed(() => {
  const entries = props.device?.entries ?? [];
  return entries.find((entry) => entry.start <= now.value && now.value < entry.end) ?? null;
});
const measured = computed(() => (props.device?.reading?.fresh ? props.device.reading : null));
// A power measurement carries no mode: then the mode shown is the planned one, and says so.
const modeSource = computed<"measured" | "planned" | null>(() =>
  measured.value?.mode ? "measured" : current.value ? "planned" : null,
);
const shownMode = computed(() =>
  modeSource.value === "measured"
    ? measured.value!.mode
    : modeSource.value === "planned"
      ? current.value!.mode
      : null,
);
const currentSegment = computed(
  () => parts.value.find((part) => part.start <= now.value && now.value < part.end) ?? null,
);
const next = computed(() => {
  const from = currentSegment.value?.end ?? now.value;
  return (
    parts.value.find((part) => part.start >= from && part.mode !== currentSegment.value?.mode) ??
    null
  );
});
const span = computed(() => {
  const first = parts.value[0];
  const last = parts.value.at(-1);
  return first && last ? { start: first.start, end: last.end } : null;
});
const nowAt = computed(() => {
  const range = span.value;
  if (!range || now.value < range.start || now.value >= range.end) return null;
  return ((now.value - range.start) / (range.end - range.start)) * 100;
});
const bandSummary = computed(() =>
  parts.value
    .slice(0, 12)
    .map((part) => `${time(part.start)}–${time(part.end)} ${label(part.mode)}`)
    .join(", "),
);

const facts = computed(() => deviceFacts(config.value, props.kind, props.id));
const readings = computed(() => readingKeys(config.value, props.kind, props.id));
const zones = computed(() =>
  props.kind === "heat" ? zonesOf(config.value, props.id).map((zone) => zone.id) : [],
);
const settingsSection = computed(() => (props.kind === "heat" ? "heating" : "devices"));

const roomPlans = computed(() =>
  (thermal.value ?? [])
    .filter((item) => item.source === props.id || zones.value.includes(item.zone_id))
    .map((item) => {
      const bands = roomBands(item.intervals);
      return {
        zone: item.zone_id,
        validUntil: Date.parse(item.valid_until),
        bands,
        current: bands.find((band) => band.start <= now.value && now.value < band.end) ?? null,
      };
    }),
);
const expanded = shallowRef<Record<string, boolean>>({});
const bandLimit = 8;

const hasHeat = computed(() => (props.device?.entries ?? []).some((entry) => entry.heat !== null));
const hasSoc = computed(() => (props.device?.entries ?? []).some((entry) => entry.soc !== null));
const hasEnergy = computed(
  () =>
    props.kind === "appliance" &&
    (props.device?.entries ?? []).some((entry) => entry.energy !== null),
);
const hasPower = computed(() =>
  (props.device?.entries ?? []).some((entry) => entry.power !== null),
);

function power(kw: number | null): string {
  return kw === null ? "–" : `${num(kw, Math.abs(kw) < 10 ? 2 : 1)} kW`;
}

function weekdayName(day: number | string): string {
  if (typeof day === "string") return day;
  // 2024-01-01 was a Monday; EOS counts 0 as Monday.
  return new Intl.DateTimeFormat(locale.value, { weekday: "long", timeZone: "UTC" }).format(
    Date.UTC(2024, 0, 1 + day),
  );
}

function windowLine(window: WindowInfo): string {
  const when: string[] = [];
  if (window.weekday !== null) when.push(weekdayName(window.weekday));
  if (window.date !== null) {
    const ms = Date.parse(`${window.date}T00:00:00Z`);
    const date = Number.isFinite(ms)
      ? new Intl.DateTimeFormat(locale.value, { dateStyle: "medium", timeZone: "UTC" }).format(ms)
      : window.date;
    when.push(t("devices.window.on", { date }));
  }
  if (window.month !== null && window.month >= 1 && window.month <= 12) {
    const month = new Intl.DateTimeFormat(locale.value, { month: "long", timeZone: "UTC" }).format(
      Date.UTC(2024, window.month - 1, 1),
    );
    when.push(t("devices.window.inMonth", { month }));
  }
  const times = { start: window.start, end: window.end, days: window.days };
  const range =
    window.end === null
      ? t("devices.window.from", times)
      : window.days === 0
        ? t("devices.window.range", times)
        : window.days === 1
          ? t("devices.window.nextDay", times)
          : t("devices.window.laterDay", times);
  return [...when, range].join(", ");
}

function windowLines(groups: readonly WindowGroup[]): string[] {
  return groups.map((group) => {
    const windows = group.windows.map(windowLine).join("; ");
    return group.cycle === null
      ? windows
      : t("devices.window.cycle", { n: group.cycle + 1, windows });
  });
}

function factValue(fact: Fact): string {
  const value = fact.value;
  if (value === null) return "–";
  if (fact.unit === "windows") return windowLines(value as readonly WindowGroup[]).join("\n");
  if (Array.isArray(value)) return value.join(", ");
  if (typeof value === "string") {
    if (fact.unit === "datetime") {
      const ms = Date.parse(value);
      return Number.isFinite(ms) ? stamp(ms) : value;
    }
    return te(`devices.value.${value}`) ? t(`devices.value.${value}`) : value;
  }
  const amount = value as number;
  switch (fact.unit) {
    case "wh":
      return `${num(amount / 1000, amount % 1000 === 0 ? 0 : 1)} kWh`;
    case "w":
      return amount >= 1000 ? `${num(amount / 1000, 1)} kW` : `${num(amount, 0)} W`;
    case "percent":
      return `${num(amount, 0)} %`;
    case "h":
      return t("devices.value.hours", { value: num(amount, Number.isInteger(amount) ? 0 : 1) });
    case "money_kwh":
      return `${money(amount, 3)}/kWh`;
    default:
      return num(amount, 0);
  }
}

function settingsLink(path: string) {
  return { name: "settings", params: { section: settingsSection.value }, query: { path } };
}
</script>
<template>
  <div class="detail">
    <RouterLink :to="{ name: 'devices' }" class="back"
      ><HugeiconsIcon :icon="ArrowLeft01Icon" :stroke-width="2" aria-hidden="true" />{{
        t("devices.back")
      }}</RouterLink
    >

    <article class="feature" aria-labelledby="device-title">
      <div class="line head">
        <div class="name">
          <DeviceGlyph :kind="kind" />
          <div>
            <h2 id="device-title">{{ name }}</h2>
            <small>{{ t(`devices.kind.${kind}`) }} · <span class="id">{{ id }}</span></small>
          </div>
        </div>
        <Badge v-if="modeSource === 'measured'" variant="secondary">{{
          t("devices.now.measured")
        }}</Badge>
        <Badge v-else-if="measured" variant="secondary">{{ t("devices.now.powerMeasured") }}</Badge>
        <Badge v-else-if="current" variant="secondary">{{ t("devices.plannedNow") }}</Badge>
        <Badge v-else variant="secondary">{{ t("devices.notPlanned") }}</Badge>
      </div>

      <div class="window">
        <HugeiconsIcon :icon="CalendarClockIcon" :stroke-width="2" aria-hidden="true" />{{
          modeSource === "measured"
            ? t("devices.now.modeMeasured")
            : modeSource === "planned"
              ? t("devices.now.modePlanned")
              : t("devices.now.title")
        }}
        <strong>{{ shownMode ? label(shownMode) : "–" }}</strong>
      </div>
      <dl v-if="measured" class="now">
        <div v-if="measured.power !== null">
          <dt>{{ t("devices.now.powerMeasured") }}</dt>
          <dd>{{ power(measured.power) }}</dd>
        </div>
        <div v-if="measured.at !== null">
          <dt>{{ t("devices.now.measuredAt") }}</dt>
          <dd>{{ stamp(measured.at) }}</dd>
        </div>
        <div v-if="current?.power != null">
          <dt>{{ t("devices.now.powerPlanned") }}</dt>
          <dd>{{ power(current!.power) }}</dd>
        </div>
        <div v-if="current?.soc != null">
          <dt>{{ t("devices.now.socPlanned") }}</dt>
          <dd>{{ num(current!.soc, 0) }} %</dd>
        </div>
      </dl>
      <dl v-else-if="current" class="now">
        <div v-if="current.soc !== null">
          <dt>{{ t("devices.now.soc") }}</dt>
          <dd>{{ num(current.soc, 0) }} %</dd>
        </div>
        <div v-if="current.power !== null">
          <dt>{{ t("devices.now.power") }}</dt>
          <dd>{{ power(current.power) }}</dd>
        </div>
        <div v-if="current.heat !== null">
          <dt>{{ t("devices.now.heat") }}</dt>
          <dd>{{ power(current.heat) }}</dd>
        </div>
        <div v-if="current.factor !== null && current.factor !== 1">
          <dt>{{ t("devices.now.factor") }}</dt>
          <dd>{{ num(current.factor * 100, 0) }} %</dd>
        </div>
      </dl>

      <template v-if="span">
        <div
          class="bands"
          role="img"
          :aria-label="t('devices.schedule.caption', { name }) + ': ' + bandSummary"
        >
          <i
            v-for="part in parts"
            :key="part.start"
            :class="bandClass(part.mode)"
            :style="{ flexGrow: part.end - part.start }"
            :title="`${time(part.start)}–${time(part.end)} ${label(part.mode)}`"
          />
          <b v-if="nowAt !== null" class="now-mark" :style="{ left: `${nowAt}%` }" />
        </div>
        <div class="line ticks" aria-hidden="true">
          <span>{{ stamp(span.start) }}</span><span>{{ stamp(span.end) }}</span>
        </div>
      </template>
      <p class="note">
        <template v-if="!plan">{{ t("devices.noPlan") }}</template>
        <template v-else-if="expired">{{ t("devices.expired") }}</template>
        <template v-else-if="next">{{
          t("devices.nextChange", { mode: label(next.mode), time: stamp(next.start) })
        }}</template>
        <template v-else-if="device">{{ t("devices.noChange") }}</template>
        <template v-else>{{ t("devices.notPlanned") }}</template>
      </p>
      <Button v-if="kind !== 'inverter'" size="lg" @click="emit('plan', [id])">
        <HugeiconsIcon
          :icon="RefreshCwIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-start"
        />{{ t("devices.run.openFor") }}
      </Button>
    </article>

    <section v-if="warnings.length" class="panel warnings" aria-labelledby="warnings-title">
      <h2 id="warnings-title">
        <HugeiconsIcon :icon="Alert02Icon" :stroke-width="2" aria-hidden="true" />{{
          t("devices.warnings")
        }}
      </h2>
      <ul>
        <li v-for="warning in warnings" :key="`${warning.code}\n${warning.message}`">
          <strong>{{
            te(`devices.warning.${warning.code}`)
              ? t(`devices.warning.${warning.code}`)
              : warning.code
          }}</strong>
          <span>{{ warning.message }}</span>
        </li>
      </ul>
    </section>

    <section class="panel" aria-labelledby="schedule-title">
      <h2 id="schedule-title">{{ t("devices.schedule.title") }}</h2>
      <p class="hint">{{ t("devices.schedule.hint") }}</p>
      <p v-if="parts.length === 0" class="hint">{{ t("devices.schedule.empty") }}</p>
      <div v-else class="scroll">
        <table>
          <caption class="sr-only">
            {{ t("devices.schedule.caption", { name }) }}
          </caption>
          <thead>
            <tr>
              <th scope="col">{{ t("devices.schedule.start") }}</th>
              <th scope="col">{{ t("devices.schedule.end") }}</th>
              <th scope="col">{{ t("devices.schedule.mode") }}</th>
              <th v-if="hasPower" scope="col" class="num">{{ t("devices.schedule.power") }}</th>
              <th v-if="hasHeat" scope="col" class="num">{{ t("devices.now.heat") }}</th>
              <th v-if="hasEnergy" scope="col" class="num">{{ t("devices.schedule.energy") }}</th>
              <th v-if="hasSoc" scope="col" class="num">{{ t("devices.schedule.soc") }}</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="part in parts"
              :key="part.start"
              :aria-current="currentSegment?.start === part.start ? 'true' : undefined"
            >
              <td>{{ stamp(part.start) }}</td>
              <td>{{ time(part.end) }}</td>
              <td>
                <i :class="['dot', bandClass(part.mode)]" aria-hidden="true" />{{
                  label(part.mode)
                }}
              </td>
              <td v-if="hasPower" class="num">{{ power(part.power) }}</td>
              <td v-if="hasHeat" class="num">{{ power(part.heat) }}</td>
              <td v-if="hasEnergy" class="num">
                {{ part.energy === null ? "–" : `${num(part.energy, 2)} kWh` }}
              </td>
              <td v-if="hasSoc" class="num">
                {{ part.soc === null ? "–" : `${num(part.soc, 0)} %` }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </section>

    <section v-if="kind === 'vehicle'" class="panel" aria-labelledby="plugged-title">
      <h2 id="plugged-title">{{ t("devices.plugged.title") }}</h2>
      <p class="hint">{{ t("devices.plugged.hint") }}</p>
      <Button variant="outline" @click="emit('plan', [id])">
        <HugeiconsIcon
          :icon="CalendarClockIcon"
          :stroke-width="2"
          aria-hidden="true"
          data-icon="inline-start"
        />{{ t("devices.plugged.action") }}
      </Button>
    </section>

    <section v-if="kind === 'heat'" class="panel" aria-labelledby="rooms-title">
      <h2 id="rooms-title">{{ t("devices.thermal.title") }}</h2>
      <p class="hint">{{ t("devices.thermal.hint") }}</p>
      <p v-if="roomPlans.length === 0" class="hint">{{ t("devices.thermal.none") }}</p>
      <div v-for="room in roomPlans" :key="room.zone" class="room">
        <div class="line">
          <h3>{{ t("devices.thermal.zone", { zone: room.zone }) }}</h3>
          <small v-if="Number.isFinite(room.validUntil)">{{
            t("devices.thermal.validUntil", { time: stamp(room.validUntil) })
          }}</small>
        </div>
        <p v-if="room.current" class="room-now">
          {{
            t("devices.thermal.current", {
              target: num(room.current.target, 1),
              min: num(room.current.min, 1),
              max: num(room.current.max, 1),
            })
          }}
        </p>
        <div class="scroll">
          <table>
            <caption class="sr-only">
              {{ t("devices.thermal.caption", { zone: room.zone }) }}
            </caption>
            <thead>
              <tr>
                <th scope="col">{{ t("devices.thermal.from") }}</th>
                <th scope="col">{{ t("devices.thermal.until") }}</th>
                <th scope="col" class="num">{{ t("devices.thermal.target") }}</th>
                <th scope="col" class="num">{{ t("devices.thermal.range") }}</th>
                <th scope="col">{{ t("devices.thermal.heating") }}</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="band in expanded[room.zone] ? room.bands : room.bands.slice(0, bandLimit)"
                :key="band.start"
              >
                <td>{{ stamp(band.start) }}</td>
                <td>{{ time(band.end) }}</td>
                <td class="num">{{ num(band.target, 1) }} °C</td>
                <td class="num">{{ num(band.min, 1) }}–{{ num(band.max, 1) }} °C</td>
                <td>
                  {{ band.heating ? t("devices.thermal.allowed") : t("devices.thermal.blocked") }}
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <Button
          v-if="room.bands.length > bandLimit"
          variant="ghost"
          size="sm"
          :aria-expanded="expanded[room.zone] ? 'true' : 'false'"
          @click="expanded = { ...expanded, [room.zone]: !expanded[room.zone] }"
          >{{
            expanded[room.zone]
              ? t("devices.thermal.showLess")
              : t("devices.thermal.showAll", { count: room.bands.length })
          }}</Button
        >
        <RouterLink
          class="edit"
          :to="{
            name: 'settings',
            params: { section: 'heating' },
            query: { path: `thermal/zones/${room.zone}` },
          }"
        >
          <HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
            t("devices.settings.edit")
          }}
        </RouterLink>
      </div>
    </section>

    <AbsencesPanel v-if="kind === 'heat' && zones.length" :zones="zones" />

    <section class="panel" aria-labelledby="facts-title">
      <div class="line">
        <h2 id="facts-title">{{ t("devices.settings.title") }}</h2>
        <RouterLink class="edit" :to="settingsLink(configPath(kind, deviceKey(config, kind, id)))">
          <HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true" />{{
            t("devices.settings.edit")
          }}
        </RouterLink>
      </div>
      <p class="hint">{{ t("devices.settings.hint") }}</p>
      <p v-if="facts.length === 0" class="hint">{{ t("devices.settings.none") }}</p>
      <dl v-else class="facts">
        <div v-for="fact in facts" :key="fact.key">
          <dt>{{ t(`devices.fact.${fact.key}`) }}</dt>
          <dd>
            {{ factValue(fact) }}
            <RouterLink
              :to="settingsLink(fact.path)"
              :aria-label="
                t('devices.settings.editField', { field: t(`devices.fact.${fact.key}`) })
              "
              class="field-link"
              ><HugeiconsIcon :icon="SlidersHorizontalIcon" :stroke-width="2" aria-hidden="true"
            /></RouterLink>
          </dd>
        </div>
      </dl>
    </section>

    <ReadingForm :readings="readings" />
  </div>
</template>
<style scoped>
.detail {
  display: grid;
  gap: 18px;
  min-width: 0;
}
.back {
  display: none;
  align-items: center;
  gap: 4px;
  font-size: 14px;
  font-weight: 600;
  color: var(--primary);
}
.back svg {
  width: 17px;
}
.feature {
  border-radius: 24px;
  padding: 30px;
  background: var(--feature);
  color: var(--on-feature);
  --secondary: #d9ee95;
  --secondary-foreground: #204425;
  --primary: #d9ee95;
  --primary-foreground: #14362f;
  --quiet: #d0e4db;
  min-width: 0;
}
.head {
  align-items: flex-start;
}
.name {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}
.name .device-icon {
  --icon: #d9ee95;
  background: #ffffff1c;
}
.feature h2 {
  font-size: 23px;
  overflow-wrap: anywhere;
}
.name small {
  color: var(--quiet);
  font-size: 13px;
}
.id {
  font-family: ui-monospace, monospace;
  font-size: 12px;
}
.window {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-top: 28px;
  font-size: 14px;
  color: var(--quiet);
}
.window svg {
  width: 17px;
}
.window strong {
  display: block;
  width: 100%;
  font-size: clamp(30px, 3.8vw, 48px);
  font-weight: 500;
  line-height: 1.15;
  letter-spacing: -0.045em;
  color: var(--on-feature);
  overflow-wrap: anywhere;
}
.now {
  display: flex;
  flex-wrap: wrap;
  gap: 10px 28px;
  margin: 14px 0 0;
}
.now dt {
  font-size: 12px;
  color: var(--quiet);
}
.now dd {
  margin: 0;
  font-size: 18px;
  font-weight: 600;
}
.bands {
  position: relative;
  display: flex;
  gap: 3px;
  margin-top: 24px;
}
.bands i {
  flex: 1 1 0;
  min-width: 3px;
  height: 42px;
  border-radius: 5px;
}
.now-mark {
  position: absolute;
  top: -5px;
  bottom: -5px;
  width: 2px;
  margin-left: -1px;
  background: var(--on-feature);
  border-radius: 1px;
}
.band-charge {
  background: #d9ee95;
}
.band-discharge {
  background: #ffbd62;
}
.band-auto {
  background: #8fd3bd;
}
.band-run {
  background: #c9b5ff;
}
.band-off {
  background: #ffffff31;
}
.ticks {
  font-size: 12px;
  color: var(--quiet);
  margin-top: 6px;
}
.note {
  margin: 20px 0 14px;
  font-size: 14px;
  color: var(--quiet);
}
.feature [data-slot="button"] {
  padding: 0 20px;
  height: 42px;
  border-radius: 24px;
}
.panel h2 {
  display: flex;
  align-items: center;
  gap: 8px;
}
.hint {
  color: var(--quiet);
  font-size: 13px;
  margin: 4px 0 12px;
  line-height: 1.5;
}
.warnings {
  border-color: color-mix(in srgb, var(--sun) 55%, var(--border));
  background: color-mix(in srgb, var(--sun) 9%, var(--card));
}
.warnings h2 svg {
  width: 20px;
  color: var(--sun);
}
.warnings ul {
  margin: 8px 0 0;
  padding: 0;
  list-style: none;
  display: grid;
  gap: 10px;
  font-size: 14px;
  line-height: 1.5;
}
.warnings li span {
  display: block;
  color: var(--quiet);
  font-size: 13px;
}
.scroll {
  overflow-x: auto;
  margin: 0 -4px;
  padding: 0 4px;
}
table {
  width: 100%;
  border-collapse: collapse;
  font-size: 13px;
}
th {
  text-align: left;
  font-weight: 600;
  color: var(--quiet);
  padding: 6px 10px 6px 0;
  white-space: nowrap;
}
td {
  padding: 7px 10px 7px 0;
  border-top: 1px solid var(--border);
  white-space: nowrap;
}
.num {
  text-align: right;
  font-variant-numeric: tabular-nums;
}
tr[aria-current] td {
  background: var(--muted);
  font-weight: 600;
}
.dot {
  display: inline-block;
  width: 9px;
  height: 9px;
  border-radius: 3px;
  margin-right: 7px;
  vertical-align: 0;
}
.dot.band-charge {
  background: var(--charge);
}
.dot.band-discharge {
  background: var(--sun);
}
.dot.band-auto {
  background: var(--good);
}
.dot.band-run {
  background: var(--tariff);
}
.dot.band-off {
  background: var(--border);
}
.room + .room {
  margin-top: 18px;
  padding-top: 14px;
  border-top: 1px solid var(--border);
}
.room h3 {
  font-size: 15px;
  font-weight: 650;
}
.room small {
  font-size: 12px;
  color: var(--quiet);
}
.room-now {
  font-size: 15px;
  font-weight: 600;
  margin: 6px 0 10px;
}
.edit,
.field-link {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  font-weight: 600;
  color: var(--primary);
}
.edit svg,
.field-link svg {
  width: 15px;
  height: 15px;
}
.room .edit {
  margin-top: 8px;
}
.field-link {
  margin-left: 6px;
  vertical-align: -2px;
  color: var(--quiet);
}
.field-link:hover {
  color: var(--primary);
}
.facts {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 220px), 1fr));
  gap: 0 24px;
  margin: 0;
}
.facts div {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 0;
  border-top: 1px solid var(--border);
  font-size: 14px;
}
.facts dt {
  color: var(--quiet);
}
.facts dd {
  margin: 0;
  font-weight: 600;
  text-align: right;
  white-space: pre-line;
}
@media (max-width: 790px) {
  .back {
    display: inline-flex;
  }
  .feature {
    padding: 20px;
  }
  .window {
    margin-top: 16px;
  }
}
</style>
