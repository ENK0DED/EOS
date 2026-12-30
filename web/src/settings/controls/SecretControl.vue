<script setup lang="ts">
/** A password or access key. The stored one is never shown, only replaced or removed. */
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { ViewIcon, ViewOffSlashIcon } from "@hugeicons/core-free-icons";
import {
  PasswordInput,
  PasswordInputControl,
  PasswordInputToggle,
} from "@ui-sdk/vue/password-input";
import { Button } from "@/components/ui/button";
import { useSetting } from "../context";
import { isMasked } from "../secrets";
import type { Path } from "../schema";

const props = defineProps<{ path: Path }>();
const { t } = useI18n();
const { node, value, base, changed, label, error, disabled, set } = useSetting(() => props.path);
const name = computed(() => props.path.at(-1) ?? "");
const masked = computed(() => isMasked(name.value, base.value));
/** The replacement that waits for Save, also after a visit to another page. */
const typed = computed(() =>
  typeof value.value === "string" &&
  value.value !== base.value &&
  !isMasked(name.value, value.value)
    ? value.value
    : "",
);
</script>
<template>
  <div class="secret">
    <PasswordInput
      :value="typed"
      :disabled="disabled"
      @value-change="(text: string) => set(text === '' ? base : text)"
    >
      <div class="control">
        <PasswordInputControl
          class="input"
          autocomplete="off"
          :aria-label="label"
          :aria-invalid="error ? true : undefined"
          :placeholder="masked ? t('settings.secret.stored') : t('settings.secret.empty')"
        />
        <PasswordInputToggle :aria-label="t('settings.secret.show')"
          ><template #render="{ props: toggle, state }"
            ><Button v-bind="toggle" size="icon-sm" variant="ghost"
              ><HugeiconsIcon
                :icon="state.visible ? ViewOffSlashIcon : ViewIcon"
                :stroke-width="2"
                aria-hidden="true" /></Button></template
        ></PasswordInputToggle>
      </div>
    </PasswordInput>
    <Button
      v-if="masked && value !== null && value !== ''"
      variant="ghost"
      size="sm"
      :disabled="disabled"
      @click="set(node.nullable ? null : '')"
      >{{ t("settings.secret.remove") }}</Button
    >
  </div>
  <p v-if="masked" class="hint">{{ t(`settings.secret.${changed ? "pending" : "kept"}`) }}</p>
</template>
<style scoped>
.secret {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.secret > :first-child {
  flex: 1;
  min-width: 0;
}
.input {
  flex: 1;
  min-width: 0;
  height: 38px;
  border: 0;
  background: none;
  color: inherit;
  font: inherit;
  outline: none;
}
</style>
