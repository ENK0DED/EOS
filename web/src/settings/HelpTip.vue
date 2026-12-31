<script setup lang="ts">
/** The pop-up beside a setting: what it does, what fits and why, and its technical name. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { InformationCircleIcon, Tick02Icon } from "@hugeicons/core-free-icons";
import {
  Popover,
  PopoverClose,
  PopoverContent,
  PopoverDescription,
  PopoverTitle,
  PopoverTrigger,
} from "@ui-sdk/vue/popover";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useCatalog } from "./catalog";
import { useSetting } from "./context";
import { useDescribe } from "./describe";
import { pathText } from "./draft";
import type { Path } from "./schema";

const props = defineProps<{
  path: Path;
  /** Stand in for the name and the explanation of the setting. */
  name?: string;
  about?: string;
}>();
const { t } = useI18n();
const { text } = useCatalog();
const describe = useDescribe();
const setting = useSetting(() => props.path);
const { entry, node, advice, disabled, fallback, set } = setting;
const label = computed(() => props.name ?? setting.label.value);
const help = computed(() => props.about ?? setting.help.value);
const recommended = computed(() => {
  const advised = entry.value.recommended;
  if (!advised) return null;
  const value = advised.value ?? null;
  return {
    value,
    shown: value === null ? undefined : describe(props.path, value),
    when: text(advised.when),
    why: text(advised.why),
  };
});
const initial = computed(() =>
  fallback.value === null || typeof fallback.value === "object"
    ? undefined
    : describe(props.path, fallback.value),
);
</script>
<template>
  <Popover>
    <PopoverTrigger
      ><template #render="{ props: trigger }"
        ><Button
          v-bind="trigger"
          variant="ghost"
          size="icon-sm"
          class="relative z-1"
          :aria-label="t('settings.page.explain', { name: label })"
          ><HugeiconsIcon
            :icon="InformationCircleIcon"
            :stroke-width="2"
            aria-hidden="true" /></Button></template
    ></PopoverTrigger>
    <PopoverContent class="tip">
      <PopoverTitle class="title">{{ label }}</PopoverTitle>
      <PopoverDescription v-if="help" class="text">{{ help }}</PopoverDescription>
      <p v-if="node.unused" class="text">{{ t("settings.page.unused") }}</p>
      <div v-if="recommended && (recommended.shown || recommended.why)" class="advised">
        <p v-if="recommended.shown" class="value">
          {{ t("settings.page.recommendedValue", { value: recommended.shown })
          }}<template v-if="recommended.when"> ({{ recommended.when }})</template>
        </p>
        <p v-else-if="recommended.when" class="value">{{ recommended.when }}</p>
        <p v-if="recommended.why" class="text">{{ recommended.why }}</p>
        <PopoverClose v-if="recommended.shown && advice !== 'same'"
          ><template #render="{ props: close }"
            ><Button
              v-bind="close"
              variant="secondary"
              size="sm"
              class="justify-self-start"
              :disabled="disabled"
              @click="set(recommended.value)"
              ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.page.useRecommended")
              }}</Button
            ></template
          ></PopoverClose
        >
      </div>
      <Message v-if="entry.pitfall" tone="warning">{{ text(entry.pitfall) }}</Message>
      <dl class="facts">
        <div v-if="initial && initial !== recommended?.shown">
          <dt>{{ t("settings.page.default") }}</dt>
          <dd>{{ initial }}</dd>
        </div>
        <div>
          <dt>{{ t("settings.page.technicalName") }}</dt>
          <dd class="technical">{{ pathText(path) }}</dd>
        </div>
      </dl>
    </PopoverContent>
  </Popover>
</template>
<style scoped>
.tip {
  z-index: 50;
  display: grid;
  gap: 12px;
  width: min(360px, 92vw);
  max-height: min(480px, var(--available-height, 480px));
  overflow-y: auto;
  padding: 16px;
  border-radius: 12px;
  box-shadow: 0 8px 28px oklch(0.225 0.052 262 / 0.15);
  background: var(--surface-container);
  color: var(--on-surface);
  /* The name of the row around it is bold. */
  font-weight: 400;
}
.title {
  font-size: 1rem;
  font-weight: 600;
}
.text {
  font-size: 0.875rem;
  overflow-wrap: anywhere;
}
.advised {
  display: grid;
  gap: 6px;
  padding: 12px;
  border-radius: 8px;
  background: var(--surface);
}
.value {
  font-size: 0.875rem;
  font-weight: 600;
}
.facts {
  display: grid;
  gap: 8px;
}
.facts .technical {
  font:
    0.75rem/1.5 ui-monospace,
    "SFMono-Regular",
    Menlo,
    monospace;
}
</style>
