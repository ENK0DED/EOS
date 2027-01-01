<script setup lang="ts">
/**
 * One setting as a line: its name, the answer in plain words and whether that is what we
 * recommend. It opens to its control. A switch needs no opening.
 */
import { computed, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ArrowDown01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "@ui-sdk/vue/collapsible";
import { Switch, SwitchThumb } from "@ui-sdk/vue/switch";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Message } from "@/components/ui/message";
import { useCatalog } from "./catalog";
import { leadsToRow, provideDescription, useSetting, useSettings } from "./context";
import { controlFor } from "./controls";
import { useDescribe } from "./describe";
import { deepEqual, getAt } from "./draft";
import HelpTip from "./HelpTip.vue";
import { companionOf } from "./measurements";
import type { Path } from "./schema";
import { isMasked } from "./secrets";
import { useRemark } from "./summaries";

const props = defineProps<{
  path: Path;
  /** Where the setting belongs, for a list of results from several pages. */
  place?: string;
  /** Show the control at once, for a question that wants an answer now. */
  opened?: boolean;
  /** Stand in for the name and the explanation of the setting, for example of a device's value. */
  name?: string;
  about?: string;
}>();
const { t } = useI18n();
const { text } = useCatalog();
const describe = useDescribe();
const remark = useRemark(() => props.path);
const { target, draft, base, errors } = useSettings();
const setting = useSetting(() => props.path);
const {
  id,
  entry,
  node,
  kind,
  value,
  error,
  errorBelow,
  missing,
  missingBelow,
  replaced,
  fallback,
  fromProfile,
  advice,
  disabled,
  set,
} = setting;
const label = computed(() => props.name ?? setting.label.value);
const help = computed(() => props.about ?? setting.help.value);
provideDescription(
  () => id.value,
  () => ({ help: help.value, error: error.value }),
);
/** Another setting that the control shows as well. */
const companion = computed(() => companionOf(props.path));
const changed = computed(
  () =>
    setting.changed.value ||
    (companion.value !== undefined &&
      !deepEqual(getAt(draft.value, companion.value), getAt(base.value, companion.value))),
);
const leadsHere = (text: string) => leadsToRow(text, props.path);

const isSwitch = computed(() => kind.value === "boolean" && !node.value.nullable);
const control = computed(() => controlFor(node.value, entry.value));
const unset = computed(() => value.value === null || value.value === undefined);
/** What applies now: without a stored value, the default. */
const answer = computed(() =>
  missing.value
    ? t("settings.page.missing")
    : missingBelow.value
      ? t("settings.setup.missing")
      : replaced.value
        ? t("settings.page.fromSections")
        : describe(props.path, value.value ?? fallback.value),
);
const note = computed(() => {
  if (missing.value || missingBelow.value || replaced.value) return undefined;
  if (advice.value === "same") return { tone: "good", text: t("settings.page.recommended") };
  if (advice.value === "other") return { tone: "other", text: t("settings.page.differs") };
  if (fromProfile.value !== null)
    return { tone: "plain", text: t("settings.picker.profile.fromType") };
  if (unset.value && fallback.value !== null && typeof fallback.value !== "object")
    return { tone: "plain", text: t("settings.page.isDefault") };
  return undefined;
});
const recommended = computed(() => entry.value.recommended?.value ?? null);
/** The warning is only about a missing value or the default, and there is another one. */
const settled = computed(() => {
  const about = entry.value.pitfallFor;
  const empty =
    unset.value || value.value === "" || deepEqual(value.value, []) || deepEqual(value.value, {});
  return (
    about !== undefined &&
    !empty &&
    // The server hides a token, which can still be the default.
    !isMasked(props.path.at(-1)!, value.value) &&
    (about === "empty" || !deepEqual(value.value, entry.value.default))
  );
});

const open = shallowRef(props.opened);
watch(
  target,
  (path) => {
    if (leadsHere(path)) open.value = true;
  },
  { immediate: true },
);
// A refused value has to be seen, wherever it is.
watch(
  () => Boolean(error.value) || errorBelow.value || Object.keys(errors.value).some(leadsHere),
  (wrong) => {
    if (wrong) open.value = true;
  },
  { immediate: true },
);
</script>
<template>
  <div
    v-if="isSwitch"
    :id="'field-' + id"
    class="setting switch-row"
    :data-changed="changed || undefined"
  >
    <div class="name">
      <span class="label"
        ><label :id="'label-' + id" :for="'switch-' + id">{{ label }}</label
        ><HelpTip :path="path" :name="name" :about="about"
      /></span>
      <Badge v-if="node.unused" variant="secondary">{{ t("settings.unused") }}</Badge>
      <Badge v-if="changed" variant="secondary">{{ t("settings.changed") }}</Badge>
      <span v-if="place" :id="'place-' + id" class="hint place">{{ place }}</span>
    </div>
    <div class="answer">
      <span v-if="note" class="note" :data-tone="note.tone">{{ note.text }}</span>
      <Switch
        :id="'switch-' + id"
        :checked="value === true"
        :disabled="disabled"
        :aria-labelledby="place ? `label-${id} place-${id}` : `label-${id}`"
        :aria-describedby="error ? `error-${id}` : undefined"
        @checked-change="(next: boolean) => set(next)"
        ><SwitchThumb
      /></Switch>
    </div>
    <p v-if="error" :id="'error-' + id" class="problem" role="alert">{{ error }}</p>
  </div>
  <Collapsible
    v-else
    :id="'field-' + id"
    class="setting"
    :open="open"
    :data-changed="changed || undefined"
    @update:open="(next: boolean) => (open = next)"
  >
    <div class="head">
      <div class="name">
        <span class="label"
          ><span :id="'label-' + id">{{ label }}</span
          ><HelpTip :path="path" :name="name" :about="about"
        /></span>
        <Badge v-if="node.unused" variant="secondary">{{ t("settings.unused") }}</Badge>
        <Badge v-if="changed" variant="secondary">{{ t("settings.changed") }}</Badge>
        <span v-if="place" class="hint place">{{ place }}</span>
      </div>
      <CollapsibleTrigger
        class="toggle"
        :aria-label="`${[label, place].filter(Boolean).join(', ')}: ${answer}`"
      >
        <span class="value" :data-missing="missing || missingBelow || undefined"
          ><span class="words">{{ answer }}</span
          ><span v-if="note" class="note" :data-tone="note.tone">{{ note.text }}</span></span
        >
        <HugeiconsIcon
          :icon="ArrowDown01Icon"
          :stroke-width="2"
          aria-hidden="true"
          class="chevron"
        />
      </CollapsibleTrigger>
    </div>
    <CollapsiblePanel class="open">
      <p v-if="help" :id="'help-' + id" class="hint">{{ help }}</p>
      <Message v-if="replaced">{{ t("settings.page.sectionsDecide") }}</Message>
      <component :is="control" :path="path" />
      <Message v-if="remark" tone="warning">{{ remark }}</Message>
      <p v-if="error" :id="'error-' + id" class="problem" role="alert">{{ error }}</p>
      <div v-if="advice === 'other'" class="advised">
        <p>
          <b>{{ t("settings.page.recommendedValue", { value: describe(path, recommended) }) }}</b>
          {{ text(entry.recommended?.why) }}
        </p>
        <Button variant="secondary" size="sm" :disabled="disabled" @click="set(recommended)"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.page.useRecommended")
          }}</Button
        >
      </div>
      <Message v-if="entry.pitfall && !replaced && !settled" tone="warning">{{
        text(entry.pitfall)
      }}</Message>
    </CollapsiblePanel>
  </Collapsible>
</template>
<style scoped>
.setting {
  min-width: 0;
  border-bottom: 1px solid var(--outline-variant);
}
.head,
.switch-row {
  position: relative;
  display: grid;
  grid-template-columns: minmax(min(38%, 220px), 1fr) minmax(0, auto);
  align-items: center;
  gap: 4px 16px;
  min-height: 56px;
  padding-block: 8px;
}
/* The whole line belongs to the switch. The help button and the switch itself lie above. */
.switch-row .label > label::after {
  content: "";
  position: absolute;
  inset: 0;
}
.name {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 2px 6px;
  font-size: 1rem;
  font-weight: 600;
  overflow-wrap: anywhere;
}
.label {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}
.place {
  flex-basis: 100%;
  font-weight: 400;
}
.toggle {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 12px;
  text-align: end;
  font-size: 1rem;
}
/* The whole line opens the setting. The help button lies above it. */
.toggle::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: 8px;
}
.toggle:focus-visible {
  outline: none;
}
.toggle:focus-visible::after {
  outline: 3px solid var(--ring);
}
.head:hover .words {
  color: var(--primary);
}
.value,
.answer {
  min-width: 0;
}
.answer {
  display: flex;
  align-items: center;
  gap: 12px;
}
.words {
  display: block;
  overflow-wrap: anywhere;
}
.value[data-missing] .words {
  color: var(--error);
  font-weight: 600;
}
.note {
  display: block;
  color: var(--on-surface-variant);
  font-size: 0.875rem;
}
.note[data-tone="good"] {
  color: var(--success);
}
.chevron {
  flex: none;
  width: 18px;
  height: 18px;
  color: var(--on-surface-variant);
  transition: rotate 0.15s;
}
.toggle[data-open] .chevron,
.toggle[aria-expanded="true"] .chevron {
  rotate: 180deg;
}
.open {
  display: grid;
  gap: 12px;
  padding-bottom: 20px;
}
.open > .hint {
  max-width: 68ch;
}
.advised {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 16px;
  padding: 12px 14px;
  border-radius: 8px;
  background: var(--surface-container);
  font-size: 0.875rem;
}
.advised p {
  flex: 1 1 260px;
}
.problem {
  grid-column: 1 / -1;
}
@media (width < 600px) {
  .head {
    grid-template-columns: minmax(0, 1fr);
  }
  .toggle {
    justify-content: space-between;
    text-align: start;
  }
  .switch-row {
    /* The name keeps its room. A long note goes below the switch. */
    grid-template-columns: minmax(50%, 1fr) minmax(0, auto);
  }
  .answer {
    flex-wrap: wrap-reverse;
    justify-content: flex-end;
    gap: 4px 12px;
    text-align: end;
  }
}
/* Large text on a phone leaves no room for both beside each other. */
.switch-row {
  container-type: inline-size;
}
@container (width < 15rem) {
  .switch-row > .name,
  .switch-row > .answer {
    grid-column: 1 / -1;
  }
}
@media (prefers-reduced-motion: reduce) {
  .chevron {
    transition: none;
  }
}
</style>
