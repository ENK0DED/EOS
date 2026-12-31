<script setup lang="ts">
/** The button that opens the other sources, the one that fits best first. */
import { HugeiconsIcon } from "@hugeicons/vue";
import {
  Cancel01Icon,
  CloudServerIcon,
  Tick02Icon,
  UnfoldMoreIcon,
} from "@hugeicons/core-free-icons";
import { computed, shallowRef, useId } from "vue";
import { useI18n } from "vue-i18n";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useCatalog } from "./catalog";
import { useSettings } from "./context";
import { getAt } from "./draft";
import type { Path } from "./schema";
import SourceCard from "./SourceCard.vue";
import { optionalSource, sourcesOf } from "./sources";

const props = defineProps<{
  section: string;
  /** Another answer has set the source already. */
  quiet?: boolean;
}>();
const emit = defineEmits<{ choose: [id: string | null] }>();
const { t } = useI18n();
const { optionOf } = useCatalog();
const { draft, errors, disabled } = useSettings();
const cardsId = useId();
const path = computed<Path>(() => [props.section, "provider"]);
const stored = computed(() => getAt(draft.value, path.value) ?? null);
const others = computed(() =>
  sourcesOf(draft.value, props.section).filter(({ id }) => id !== stored.value),
);
/** The best one alone if there is one, else the first few. */
const first = computed(() => others.value.slice(0, others.value[0]?.recommended ? 1 : 3));
const further = computed(() => others.value.slice(first.value.length));
const better = computed(() =>
  stored.value ? others.value.find((item) => item.recommended) : undefined,
);
const optional = computed(() => optionalSource(props.section));

const choosing = shallowRef(false);
const more = shallowRef(false);
function pick(id: string | null) {
  choosing.value = false;
  emit("choose", id);
}
</script>
<template>
  <div class="chooser">
    <p v-if="better && !choosing" class="hint">
      {{ t("settings.source.better", { name: optionOf(path, better.id).label }) }}
    </p>
    <Message v-if="errors[path.join('/')]" role="alert" tone="error">
      {{ errors[path.join("/")] }}
    </Message>
    <div>
      <Button
        :variant="quiet ? 'ghost' : 'secondary'"
        :disabled="disabled"
        :aria-expanded="choosing"
        :aria-controls="cardsId"
        @click="choosing = !choosing"
        ><HugeiconsIcon
          :icon="choosing ? Cancel01Icon : CloudServerIcon"
          :stroke-width="2"
          aria-hidden="true"
        />{{
          t(`settings.source.${choosing ? "close" : quiet ? "all" : stored ? "change" : "choose"}`)
        }}</Button
      >
    </div>
    <div :id="cardsId" class="cards" :hidden="!choosing">
      <template v-if="choosing">
        <p class="hint">{{ t("settings.source.stays") }}</p>
        <SourceCard
          v-for="source in more ? [...first, ...further] : first"
          :key="source.id"
          :source="source"
          ><template #default="{ title }"
            ><Button
              class="justify-self-start"
              :variant="source.recommended ? 'default' : 'secondary'"
              :disabled="disabled"
              :aria-label="t('settings.source.useNamed', { name: title })"
              @click="pick(source.id)"
              ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
                t("settings.source.use")
              }}</Button
            ></template
          ></SourceCard
        >
        <div class="after">
          <Button v-if="further.length && !more" variant="text" @click="more = true"
            ><HugeiconsIcon :icon="UnfoldMoreIcon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.source.more", { n: further.length })
            }}</Button
          >
          <Button v-if="optional && stored" variant="text" :disabled="disabled" @click="pick(null)"
            ><HugeiconsIcon :icon="Cancel01Icon" :stroke-width="2" aria-hidden="true" />{{
              t("settings.source.useNone")
            }}</Button
          >
        </div>
      </template>
    </div>
  </div>
</template>
<style scoped>
.chooser,
.cards {
  display: grid;
  gap: 12px;
  min-width: 0;
}
.cards[hidden] {
  display: none;
}
.after {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
</style>
