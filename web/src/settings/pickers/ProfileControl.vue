<script setup lang="ts">
/** The type of a battery or inverter, and what then applies to this device. */
import { computed, onMounted, shallowRef } from "vue";
import { useI18n } from "vue-i18n";
import { useCatalog } from "../catalog";
import { useSetting, useSettings } from "../context";
import ChoiceCards from "../controls/ChoiceCards.vue";
import SearchSelect, { type Choice } from "../controls/SearchSelect.vue";
import { useDescribe } from "../describe";
import { deepEqual, getAt } from "../draft";
import type { Path } from "../schema";
import { useProfiles, type ProfileKind } from "./profiles";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { labelOf, optionOf } = useCatalog();
const describe = useDescribe();
const { entry, node, value, base, label, fallback, disabled, set } = useSetting(() => props.path);
const { draft, base: saved } = useSettings();
const kind = computed<ProfileKind>(() =>
  props.path.at(-1) === "inverter_profile" ? "inverter" : "battery",
);

const files = shallowRef<readonly string[]>([]);
const profiles = useProfiles();
onMounted(async () => {
  // Without an answer, the types of the catalog are enough to choose from.
  const found = await profiles(kind.value).catch(() => []);
  files.value = found.map(({ name }) => name);
});

/** Stands for "nothing stored". No profile has this name. */
const unset = " unset";
const options = computed<Choice[]>(() => {
  const named = Object.keys(entry.value.options ?? {});
  const stored = typeof value.value === "string" ? [value.value] : [];
  const all = [...new Set([...named, ...files.value, ...stored])].map((name): Choice => {
    const known = entry.value.options?.[name] !== undefined;
    const help = files.value.includes(name) ? "own" : "unknown";
    return {
      value: name,
      ...(known
        ? optionOf(props.path, name)
        : { label: name, help: t(`settings.picker.profile.${help}`) }),
      note: entry.value.recommended?.value === name ? t("settings.page.recommended") : undefined,
    };
  });
  return node.value.nullable && fallback.value === null
    ? [{ value: unset, label: t("settings.unset") }, ...all]
    : all;
});
const selected = computed(() => String(value.value ?? fallback.value ?? unset));
const choose = (next: string | null) => next !== null && set(next === unset ? null : next);

/** The values a type fills in, with the name under which the server tells what applies. */
const fields: Readonly<Record<ProfileKind, Readonly<Record<string, string>>>> = {
  battery: {
    nominal_capacity_wh: "effective_nominal_capacity_wh",
    max_charge_power_w: "effective_max_charge_power_w",
    max_discharge_power_w: "effective_max_discharge_power_w",
    charge_efficiency: "effective_charging_efficiency",
    discharge_efficiency: "effective_discharging_efficiency",
  },
  inverter: {
    nominal_power_w: "effective_nominal_power_w",
    max_power_w: "effective_max_power_w",
    max_ac_charge_power_w: "effective_max_ac_charge_power_w",
    dc_to_ac_efficiency: "effective_dc_to_ac_efficiency",
    ac_to_dc_efficiency: "effective_ac_to_dc_efficiency",
  },
};
const facts = computed(() => {
  const device = props.path.slice(0, -1);
  return Object.entries(fields[kind.value]).map(([field, effective]) => {
    const path = [...device, "profile_adjustment", field];
    const name = labelOf(path);
    const own = getAt(draft.value, path);
    if (own !== null && own !== undefined)
      return { name, value: describe(path, own), source: t("settings.picker.profile.yours") };
    // The server computes what applies when it has the type and the entries.
    const known = deepEqual(value.value, base.value) && getAt(saved.value, path) == null;
    const applies = known ? getAt(saved.value, [...device, effective]) : null;
    return applies === null || applies === undefined
      ? { name, value: t("settings.picker.profile.afterSaving") }
      : { name, value: describe(path, applies), source: t("settings.picker.profile.fromType") };
  });
});
</script>
<template>
  <ChoiceCards
    v-if="options.length <= 6"
    :value="selected"
    :options="options"
    :label="label"
    :disabled="disabled"
    @choose="choose"
  />
  <SearchSelect
    v-else
    :value="selected"
    :options="options"
    :label="label"
    :disabled="disabled"
    @choose="choose"
  />
  <section class="grid min-w-0 gap-2">
    <h5>{{ t("settings.picker.profile.fills") }}</h5>
    <p class="hint">{{ t("settings.picker.profile.fillsHint") }}</p>
    <dl class="facts rows">
      <div v-for="fact in facts" :key="fact.name">
        <dt>{{ fact.name }}</dt>
        <dd>{{ fact.value }} <span v-if="fact.source" class="hint">{{ fact.source }}</span></dd>
      </div>
    </dl>
  </section>
</template>
<style scoped>
h5 {
  font-size: 0.875rem;
  font-weight: 600;
}
</style>
