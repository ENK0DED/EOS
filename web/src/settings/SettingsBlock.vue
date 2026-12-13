<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import SettingsField from "./SettingsField.vue";
import { getAt } from "./draft";
import { nodeAt, providerSettings, usesPlanes, type Path } from "./schema";
import { planeFields, providerSections, type Block } from "./sections";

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
  const selected = getAt(props.draft, [section, "provider"]);
  const chosen = Array.isArray(selected) ? null : (selected as string | null | undefined);
  return {
    section,
    node,
    options: Array.isArray(available) ? available.map(String) : [],
    settings: providerSettings(chosen, providerSections).filter(
      (path) => nodeAt(path) !== undefined,
    ),
    static: section === "adapter" ? ["homeassistant"] : [],
  };
});
const planes = computed(() => {
  const selected = getAt(props.draft, ["pvforecast", "provider"]) as string | null | undefined;
  const list = getAt(props.draft, ["pvforecast", "planes"]);
  return {
    node: nodeAt(["pvforecast", "planes"]),
    used: usesPlanes(selected),
    present: Array.isArray(list) && list.length > 0,
  };
});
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
  <section class="block">
    <header>
      <h2>{{ text(titleKey) }}</h2>
      <p v-if="te(`${titleKey}Hint`)" class="lead">{{ t(`${titleKey}Hint`) }}</p>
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
      <div
        v-for="path in [
          ...provider.settings,
          ...provider.static.map((key) => [provider!.section, key]),
        ]"
        :key="path.join('/')"
        class="nested"
      >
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
          provider.static.length === 0 &&
          at([provider.section, 'provider']).value
        "
        class="note"
      >
        {{ t("settings.noProviderSettings") }}
      </p>
    </template>

    <template v-else-if="block.kind === 'planes' && planes.node">
      <p v-if="!planes.used" class="note">{{ t("settings.planesUnused") }}</p>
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
.lead,
.note {
  color: var(--quiet);
  font-size: 14px;
}
.nested {
  border: 1px solid var(--border);
  border-radius: 16px;
  padding: 16px;
  min-width: 0;
}
</style>
