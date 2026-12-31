<script setup lang="ts">
/** The choice of a source, for example of a forecast, with the settings the chosen one reads. */
import { HugeiconsIcon } from "@hugeicons/vue";
import { Delete02Icon } from "@hugeicons/core-free-icons";
import { computed, nextTick, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { Button } from "@/components/ui/button";
import CheckBox from "@/components/CheckBox.vue";
import BillExample from "./BillExample.vue";
import { useCatalog } from "./catalog";
import ContractQuestion from "./ContractQuestion.vue";
import { useSettings } from "./context";
import { getAt } from "./draft";
import FeedInQuestion from "./FeedInQuestion.vue";
import { kindOf, nodeAt, resolve, type Path } from "./schema";
import { rowsOf } from "./rows";
import { activeSettings, blockRows, sectionOf } from "./sections";
import SettingRows from "./SettingRows.vue";
import SourceCard from "./SourceCard.vue";
import SourceChooser from "./SourceChooser.vue";
import {
  contractOf,
  countsFeesTwice,
  feedInOf,
  optionalSource,
  sourceEdits,
  sourcesOf,
  withoutDoubleFees,
  type Edit,
} from "./sources";

const props = defineProps<{ section: string }>();
const { t } = useI18n();
const { labelOf, optionOf } = useCatalog();
const { draft, base, disabled, update } = useSettings();
const path = computed<Path>(() => [props.section, "provider"]);
const several = computed(() => kindOf(resolve(nodeAt(path.value) ?? {})) === "list");
const stored = computed(() => getAt(draft.value, path.value) ?? null);
const sources = computed(() => sourcesOf(draft.value, props.section));
const chosen = computed(() => sources.value.find(({ id }) => id === stored.value));
const optional = computed(() => optionalSource(props.section));
const contract = computed(() => contractOf(draft.value));
/** An answer above says it all, so the source needs no card. */
const answered = computed(() => {
  if (props.section === "elecprice")
    return contract.value === "fixed" || contract.value === "tibber";
  if (props.section === "feedintariff") return ["fixed", "none"].includes(feedInOf(draft.value));
  return false;
});
const feesIncluded = computed(
  () => props.section === "elecfee" && (contract.value === "fixed" || contract.value === "tibber"),
);
const twice = computed(
  () => ["elecfee", "elecprice"].includes(props.section) && countsFeesTwice(draft.value),
);

const part = useTemplateRef("part");
const apply = (edits: readonly Edit[]) => edits.forEach(([at, value]) => update(at, value));
async function choose(id: string | null) {
  apply(sourceEdits(draft.value, base.value, props.section, id));
  await nextTick();
  part.value?.querySelector<HTMLElement>("[aria-controls]")?.focus();
}
const active = computed(() => (Array.isArray(stored.value) ? stored.value.map(String) : []));
function toggle(id: string, on: boolean) {
  const next = on ? [...active.value, id] : active.value.filter((other) => other !== id);
  update(path.value, next.length > 0 ? next : null);
}

const keyOf = (at: Path) => at.join("/");
const settings = computed(() => activeSettings(draft.value, props.section));
const isGroup = (at: Path) => kindOf(nodeAt(at) ?? {}) === "object";
/** The price source may read the same access. It shows it already. */
const shared = computed(() =>
  props.section === "feedintariff"
    ? settings.value.filter(
        (at) =>
          at[0] === "elecprice" &&
          activeSettings(draft.value, "elecprice").some((other) => keyOf(other) === keyOf(at)),
      )
    : [],
);
/** Settings of another page. They keep their place there. */
const elsewhere = computed(() =>
  settings.value.filter((at) => sectionOf(at) !== sectionOf(path.value)),
);
const parts = computed(() =>
  settings.value
    .filter((at) => isGroup(at) && !shared.value.includes(at) && !elsewhere.value.includes(at))
    .map((at) => ({
      path: at,
      rows: rowsOf(at, (row) => sectionOf(row) !== sectionOf(path.value)),
    }))
    .filter(({ rows }) => rows.length > 0),
);
/** Settings that count for every source. */
const common = computed(() =>
  blockRows({ kind: "provider", path: [props.section] }).filter(
    (row) => row.path.length === 2 && row.path[1] !== "provider",
  ),
);
</script>
<template>
  <div ref="part" class="whole">
    <div :id="'field-' + path.join('/')" class="source">
      <ContractQuestion v-if="section === 'elecprice'" />
      <FeedInQuestion v-else-if="section === 'feedintariff'" />
      <div v-if="twice" class="callout twice" role="alert">
        <p>{{ t("settings.source.fees.twice", { name: labelOf(["elecfee"]) }) }}</p>
        <Button
          variant="secondary"
          size="wrap"
          class="max-w-full"
          :disabled="disabled"
          @click="apply(withoutDoubleFees(draft))"
          ><HugeiconsIcon :icon="Delete02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.source.fees.remove")
          }}</Button
        >
      </div>

      <div v-if="several" class="cards" role="group" :aria-label="labelOf(path)">
        <label v-for="{ id } in sources" :key="id" class="check">
          <CheckBox
            :checked="active.includes(id)"
            :disabled="disabled"
            @update:checked="(on: boolean) => toggle(id, on)"
          />
          <span class="text"
            ><b>{{ optionOf([...path, "0"], id).label }}</b
            ><span class="hint">{{
              optionOf([...path, "0"], id).help ?? t("settings.source.unknown")
            }}</span></span
          >
        </label>
      </div>
      <template v-else>
        <p v-if="feesIncluded && !stored" class="muted">{{ t("settings.source.fees.included") }}</p>
        <SourceCard v-else-if="chosen && !answered" :source="chosen" chosen />
        <p v-else-if="!answered && !(section === 'elecprice' && !stored)" class="empty">
          <b :data-missing="!optional || undefined">{{
            t(`settings.source.${optional ? "off" : "none"}`)
          }}</b>
          <span class="hint">{{
            t(`settings.source.${optional ? "offHint" : "noneNeeded"}`)
          }}</span>
        </p>
        <SourceChooser v-if="!answered" :section="section" @choose="choose" />
      </template>
    </div>

    <p v-if="section === 'elecfee' && stored === 'ElecFeeFixed' && !feesIncluded" class="muted">
      {{ t("settings.source.fees.net") }}
    </p>
    <section v-for="{ path: at, rows } in parts" :key="keyOf(at)" class="part">
      <h4 v-if="parts.length > 1">{{ labelOf(at) }}</h4>
      <SettingRows :rows="rows" />
    </section>
    <p v-if="shared.length" class="hint">
      {{ t("settings.source.shared", { name: labelOf(shared[0]!) }) }}
    </p>
    <p v-if="elsewhere.length" class="hint">
      {{
        t("settings.source.alsoReads", {
          names: elsewhere.map(labelOf).join(", "),
          page: t(`settings.section.${sectionOf(elsewhere[0]!)}`),
        })
      }}
    </p>
    <BillExample v-if="section === 'elecfee' && contract === 'dynamic'" />
    <SourceChooser v-if="answered" :section="section" quiet @choose="choose" />
    <section v-if="common.length" class="part">
      <h4 v-if="parts.length">{{ t("settings.source.forAll") }}</h4>
      <SettingRows :rows="common" />
    </section>
  </div>
</template>
<style scoped>
.whole,
.source,
.cards {
  display: grid;
  gap: 12px;
  min-width: 0;
}
.part {
  display: grid;
  gap: 10px;
  min-width: 0;
}
h4 {
  font-size: 1rem;
  font-weight: 600;
}
.check {
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  gap: 12px;
  align-items: start;
  min-height: 44px;
  padding: 12px 14px;
  border: 1px solid var(--outline-variant);
  border-radius: 12px;
  cursor: pointer;
}
.check:has([data-checked]) {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 6%, var(--surface));
}
.text,
.empty {
  display: grid;
  gap: 2px;
  font-size: 1rem;
}
.text b,
.empty b {
  font-weight: 600;
}
.empty b[data-missing] {
  color: var(--error);
}
.twice {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
}
.twice p {
  flex: 1 1 260px;
}
</style>
