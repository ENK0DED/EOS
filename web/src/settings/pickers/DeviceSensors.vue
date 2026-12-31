<script setup lang="ts">
/** The measured values of a device: which sensor supplies its charge level, its power and so on. */
import { computed, defineAsyncComponent, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon } from "@hugeicons/core-free-icons";
import { Button } from "@/components/ui/button";
import { leadsTo, useSettings } from "../context";
import { deviceValues, isMain, linkOf, linksPath, type DeviceValue } from "../measurements";
import type { Path } from "../schema";

const SettingRow = defineAsyncComponent(() => import("../SettingRow.vue"));
const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { draft, target } = useSettings();
const values = computed(() => deviceValues(draft.value, props.path));
const main = computed(() => values.value.filter(isMain));
const others = computed(() => values.value.filter((value) => !isMain(value)));
const linkPath = ({ key }: DeviceValue): Path => [...linksPath, linkOf(draft.value, key) ?? key];
const open = shallowRef(false);
watch(
  target,
  (path) => {
    if (others.value.some((value) => leadsTo(path, linkPath(value)))) open.value = true;
  },
  { immediate: true },
);
</script>
<template>
  <section v-if="values.length" class="grid min-w-0 gap-2">
    <h5>{{ t("settings.picker.ofDevice") }}</h5>
    <div class="border-t">
      <SettingRow
        v-for="value in main"
        :key="value.key"
        :path="linkPath(value)"
        :name="t(`settings.picker.value.${value.ending}`)"
        :about="t(`settings.picker.valueHint.${value.ending}`)"
      />
    </div>
    <Collapsible v-if="others.length" :open="open" @update:open="(next: boolean) => (open = next)">
      <CollapsibleTrigger
        ><template #render="{ props: trigger }"
          ><Button variant="link" size="inline" v-bind="trigger"
            ><HugeiconsIcon
              :icon="ArrowDown01Icon"
              :stroke-width="2"
              aria-hidden="true"
              class="transition-transform group-data-open/button:rotate-180"
            />{{ t("settings.picker.ofDeviceMore") }}</Button
          ></template
        ></CollapsibleTrigger
      >
      <CollapsiblePanel>
        <SettingRow
          v-for="value in others"
          :key="value.key"
          :path="linkPath(value)"
          :name="t(`settings.picker.value.${value.ending}`)"
          :about="t(`settings.picker.valueHint.${value.ending}`)"
        />
      </CollapsiblePanel>
    </Collapsible>
  </section>
</template>
<style scoped>
h5 {
  font-size: 0.875rem;
  font-weight: 600;
}
</style>
