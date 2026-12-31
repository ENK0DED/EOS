<script setup lang="ts">
/** Fill in the coordinates from a search for a place or from Home Assistant. */
import { computed, nextTick, onScopeDispose, shallowRef, useTemplateRef } from "vue";
import { useI18n } from "vue-i18n";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Home01Icon, Search01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import { Field, FieldDescription, FieldLabel } from "@ui-sdk/vue/field";
import { Input } from "@ui-sdk/vue/input";
import { api, isApiError, isNotFound } from "@/api";
import { Button } from "@/components/ui/button";
import { useHome } from "@/state";
import { findPlaces, isSearchable, type Place } from "./geocoding";
import type { Path } from "./schema";

const props = defineProps<{
  /** The server can ask Home Assistant for the location of the home. */
  homeAssistant?: boolean;
  disabled?: boolean;
}>();
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t, locale } = useI18n();
const { read } = useHome();

const text = shallowRef("");
const pending = shallowRef<"search" | "home" | null>(null);
const places = shallowRef<readonly Place[]>([]);
const message = shallowRef<string | null>(null);
const failed = shallowRef(false);
const supported = shallowRef(true);
const canSearch = computed(() => !props.disabled && isSearchable(text.value));
const status = useTemplateRef("status");
/** Keep the focus here when the button that had it goes away. */
const rest = () => nextTick(() => status.value?.focus());
const lifetime = new AbortController();
onScopeDispose(() => lifetime.abort());

function show(found: readonly Place[], note: string | null = null, problem = false) {
  places.value = found;
  message.value = note;
  failed.value = problem;
}

async function look(source: "search" | "home", work: () => Promise<void>) {
  if (props.disabled || pending.value) return;
  pending.value = source;
  show([]);
  try {
    await work();
  } finally {
    pending.value = null;
  }
}

const search = () =>
  look("search", async () => {
    if (!isSearchable(text.value)) return;
    try {
      const found = await findPlaces(text.value, locale.value, lifetime.signal);
      show(found, t("settings.place.found", found.length));
    } catch {
      show([], t("settings.place.unavailable"), true);
    }
  });

const askHome = () =>
  look("home", async () => {
    try {
      const home = await read(api.homeLocation());
      show([{ name: "Home Assistant", ...home }], t("settings.place.found", 1));
    } catch (error) {
      if (isApiError(error) && isNotFound(error)) {
        supported.value = false;
        void rest();
      }
      const access = isApiError(error) && error.status === 503;
      show([], t(access ? "settings.place.homeAccess" : "settings.place.homeFailed"), true);
    }
  });

function use({ latitude, longitude }: Place) {
  emit("update", ["general", "latitude"], latitude);
  emit("update", ["general", "longitude"], longitude);
  text.value = "";
  show([], t("settings.place.used"));
  void rest();
}
const position = (place: Place) =>
  [place.latitude, place.longitude]
    .map((degrees) => degrees.toLocaleString(locale.value, { maximumFractionDigits: 4 }) + "°")
    .join(", ");
</script>

<template>
  <section class="grid min-w-0 gap-3" :aria-label="t('settings.place.title')">
    <form @submit.prevent="canSearch && search()">
      <div class="flex flex-wrap items-start gap-2">
        <Field class="grow basis-64" :disabled="disabled">
          <FieldLabel>{{ t("settings.place.label") }}</FieldLabel>
          <Input
            class="control"
            :value="text"
            type="search"
            autocomplete="off"
            spellcheck="false"
            :placeholder="t('settings.place.example')"
            @value-change="(next: string) => (text = next)"
          />
          <FieldDescription>{{ t("settings.place.hint") }}</FieldDescription></Field
        ><Button
          type="submit"
          class="mt-2"
          variant="secondary"
          :disabled="!canSearch || pending === 'home'"
        >
          <HugeiconsIcon :icon="Search01Icon" :stroke-width="2" aria-hidden="true" />{{
            t(pending === "search" ? "settings.place.searching" : "settings.place.search")
          }}
        </Button>
      </div>
    </form>
    <Button
      v-if="homeAssistant && supported"
      class="justify-self-start"
      variant="secondary"
      :disabled="disabled || pending === 'search'"
      @click="askHome"
    >
      <HugeiconsIcon :icon="Home01Icon" :stroke-width="2" aria-hidden="true" />{{
        t(pending === "home" ? "settings.place.asking" : "settings.place.fromHome")
      }}
    </Button>
    <p
      ref="status"
      tabindex="-1"
      :role="failed ? 'alert' : 'status'"
      :class="failed ? 'problem' : message ? 'muted' : 'sr-only'"
    >
      {{ message }}
    </p>
    <ul v-if="places.length" class="divide-y" :aria-label="t('settings.place.results')">
      <li
        v-for="place in places"
        :key="place.name + position(place)"
        class="flex flex-wrap items-center gap-x-3 gap-y-1 py-2"
      >
        <span class="min-w-0 grow basis-40 text-sm font-semibold wrap-anywhere"
          >{{ place.name
          }}<span class="hint block font-normal tabular-nums">{{ position(place) }}</span></span
        >
        <Button
          variant="secondary"
          size="sm"
          :disabled="disabled"
          :aria-label="t('settings.place.useNamed', { name: place.name })"
          @click="use(place)"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" />{{
            t("settings.place.use")
          }}</Button
        >
      </li>
    </ul>
    <i18n-t keypath="settings.place.credit" tag="p" class="hint" scope="global">
      <a class="underline" href="https://www.geonames.org/" target="_blank" rel="noreferrer"
        >GeoNames</a
      >
      <a class="underline" href="https://open-meteo.com/" target="_blank" rel="noreferrer"
        >Open-Meteo</a
      >
    </i18n-t>
  </section>
</template>
