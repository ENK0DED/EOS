<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import SettingsField from "./SettingsField.vue";
import { deepEqual, getAt } from "./draft";
import { nodeAt, usesPlanes, type Path } from "./schema";
import { activeSettings, planeFields, type Block } from "./sections";

const props = defineProps<{
  block: Block;
  draft: unknown;
  base: unknown;
  errors: Readonly<Record<string, string>>;
  disabled?: boolean;
}>();
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t, te } = useI18n();

const at = (path: Path) => ({ value: getAt(props.draft, path), base: getAt(props.base, path) });
const text = (key: string): string | undefined => (te(key) ? t(key) : undefined);

const provider = computed(() => {
  if (props.block.kind !== "provider") return null;
  const section = props.block.section;
  const node = nodeAt([section, "provider"]);
  const available = getAt(props.draft, [section, "providers"]);
  return {
    section,
    node,
    options: Array.isArray(available) ? available.map(String) : [],
    settings: activeSettings(props.draft, section),
  };
});
const planes = computed(() => {
  const selected = getAt(props.draft, ["pvforecast", "provider"]) as string | null | undefined;
  const list = getAt(props.draft, ["pvforecast", "planes"]);
  return {
    node: nodeAt(["pvforecast", "planes"]),
    used: usesPlanes(selected),
    // Also a list that was just emptied, whose edit needs its field.
    present:
      (Array.isArray(list) && list.length > 0) ||
      !deepEqual(list ?? null, getAt(props.base, ["pvforecast", "planes"]) ?? null),
  };
});
/** An older server does not report the settings of a newer adapter and would refuse them. */
const known = computed(
  () => props.block.kind !== "fields" || getAt(props.draft, props.block.path) !== undefined,
);
const titleKey = computed(() => {
  switch (props.block.kind) {
    case "fields":
    case "entries":
      return `settings.group.${props.block.path.join("_")}`;
    case "provider":
      return `settings.group.${props.block.section}`;
    case "planes":
      return "settings.group.planes";
  }
  return "";
});
</script>

<template>
  <section v-if="known" class="block">
    <header>
      <h2>{{ text(titleKey) }}</h2>
      <p v-if="te(`${titleKey}Hint`)" class="muted">{{ t(`${titleKey}Hint`) }}</p>
    </header>

    <template v-if="block.kind === 'fields' && nodeAt(block.path)">
      <SettingsField
        :node="nodeAt(block.path)!"
        :path="block.path"
        v-bind="at(block.path)"
        :errors="errors"
        :only="block.fields"
        :disabled="disabled"
        flat
        @update="(path, value) => emit('update', path, value)"
      />
    </template>

    <template v-else-if="block.kind === 'entries' && nodeAt(block.path)">
      <SettingsField
        :node="nodeAt(block.path)!"
        :path="block.path"
        v-bind="at(block.path)"
        :errors="errors"
        :only="block.fields"
        :label="t('settings.entry.list')"
        :disabled="disabled"
        @update="(path, value) => emit('update', path, value)"
      />
    </template>

    <template v-else-if="block.kind === 'provider' && provider?.node">
      <SettingsField
        :node="provider.node"
        :path="[provider.section, 'provider']"
        v-bind="at([provider.section, 'provider'])"
        :errors="errors"
        :options="provider.options"
        :label="t('settings.provider')"
        :disabled="disabled"
        @update="(path, value) => emit('update', path, value)"
      />
      <div v-for="path in provider.settings" :key="path.join('/')" class="nested">
        <SettingsField
          :node="nodeAt(path)!"
          :path="path"
          v-bind="at(path)"
          :errors="errors"
          :label="text(`settings.group.${path.join('_')}`)"
          :depth="1"
          :disabled="disabled"
          @update="(at, value) => emit('update', at, value)"
        />
      </div>
      <p
        v-if="
          provider.options.length > 0 &&
          provider.settings.length === 0 &&
          at([provider.section, 'provider']).value
        "
        class="muted"
      >
        {{ t("settings.noProviderSettings") }}
      </p>
    </template>

    <template v-else-if="block.kind === 'planes' && planes.node">
      <p v-if="!planes.used" class="muted">{{ t("settings.planesUnused") }}</p>
      <SettingsField
        v-if="planes.used || planes.present"
        :node="planes.node"
        :path="['pvforecast', 'planes']"
        v-bind="at(['pvforecast', 'planes'])"
        :errors="errors"
        :only="planeFields"
        :label="t('settings.group.planes')"
        :disabled="disabled"
        @update="(path, value) => emit('update', path, value)"
      />
    </template>
  </section>
</template>

<style scoped>
.block {
  display: grid;
  gap: 18px;
  min-width: 0;
}
.block + .block {
  border-top: 1px solid var(--border);
  padding-top: 24px;
}
header {
  display: grid;
  gap: 4px;
}
.nested {
  border: 1px solid var(--border);
  border-radius: 16px;
  padding: 16px;
  min-width: 0;
}
</style>
