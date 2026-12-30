<script setup lang="ts">
/** The settings of one part: the ones most homes need, then fine tuning and expert settings. */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Button } from "@/components/ui/button";
import { advice, useCatalog, type Level } from "./catalog";
import { leadsToRow, useSettings } from "./context";
import { getAt } from "./draft";
import { groupsOf, hasMissing, type Row } from "./rows";
import SettingRow from "./SettingRow.vue";

const props = defineProps<{
  rows: readonly Row[];
  /** Put a heading above the settings of each part. The page has more than one. */
  headed?: boolean;
}>();
const { t } = useI18n();
const { labelOf } = useCatalog();
const { draft, target, errors } = useSettings();

/** Without headings, what every home has to enter comes first. */
const basic = computed(() => {
  const groups = groupsOf(props.rows, "basic");
  if (props.headed || groups.length === 0) return groups;
  const rows = groups.flatMap((group) => group.rows);
  return [
    {
      path: [],
      rows: rows.toSorted((a, b) => Number(!!b.entry.needed) - Number(!!a.entry.needed)),
    },
  ];
});
const folds = computed(() =>
  (["advanced", "expert"] as const)
    .map((level) => {
      const rows = props.rows.filter((row) => row.level === level);
      return {
        level,
        rows,
        groups: groupsOf(rows, level),
        missing: rows.some((row) => hasMissing(row, draft.value)),
        others: rows.filter((row) => advice(row.path, getAt(draft.value, row.path)) === "other")
          .length,
      };
    })
    .filter(({ rows }) => rows.length > 0),
);
const open = shallowRef<Partial<Record<Level, boolean>>>({});
const toggle = (level: Level, next: boolean) => (open.value = { ...open.value, [level]: next });
watch(
  [target, errors, () => props.rows],
  () => {
    for (const { level, rows } of folds.value)
      if (
        rows.some(
          (row) =>
            leadsToRow(target.value, row.path) ||
            Object.keys(errors.value).some((key) => leadsToRow(key, row.path)),
        )
      )
        toggle(level, true);
  },
  { immediate: true },
);
</script>
<template>
  <div class="settings-rows">
    <section v-for="group in basic" :key="group.path.join('/')">
      <h3 v-if="headed && group.path.length">{{ labelOf(group.path) }}</h3>
      <div class="lines">
        <SettingRow v-for="row in group.rows" :key="row.path.join('/')" :path="row.path" />
      </div>
    </section>
    <Collapsible
      v-for="{ level, groups, rows: all, others, missing } in folds"
      :key="level"
      :open="open[level] ?? false"
      @update:open="(next: boolean) => toggle(level, next)"
    >
      <div class="fold">
        <CollapsibleTrigger
          ><template #render="{ props: trigger }"
            ><Button variant="link" size="inline" v-bind="trigger"
              ><HugeiconsIcon
                :icon="ArrowDown01Icon"
                :stroke-width="2"
                aria-hidden="true"
                class="transition-transform group-data-open/button:rotate-180"
              />{{ t(`settings.page.${level}`, { n: all.length }) }}</Button
            ></template
          ></CollapsibleTrigger
        >
        <span v-if="missing" class="missing">{{ t("settings.setup.missing") }}</span>
        <span v-else class="hint">{{
          others > 0 ? t("settings.page.others", { n: others }) : t(`settings.page.${level}Hint`)
        }}</span>
      </div>
      <CollapsiblePanel class="folded">
        <section v-for="group in groups" :key="group.path.join('/')">
          <h4 v-if="group.path.length && (headed || groups.length > 1)">
            {{ labelOf(group.path) }}
          </h4>
          <div class="lines">
            <SettingRow v-for="row in group.rows" :key="row.path.join('/')" :path="row.path" />
          </div>
        </section>
      </CollapsiblePanel>
    </Collapsible>
  </div>
</template>
<style scoped>
.settings-rows {
  display: grid;
  gap: 14px;
  min-width: 0;
}
.lines {
  border-top: 1px solid var(--border);
}
.fold {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 2px 12px;
}
.missing {
  font-size: 13px;
  font-weight: 600;
  color: var(--danger);
}
.folded {
  display: grid;
  gap: 20px;
  padding-top: 10px;
}
h3 {
  margin-bottom: 10px;
  font-size: 17px;
  font-weight: 680;
}
h4 {
  margin-bottom: 8px;
  font-size: 14px;
  font-weight: 650;
}
</style>
