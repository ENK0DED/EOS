<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { useStorage } from "@vueuse/core";
import { Radio, RadioGroup, RadioIndicator } from "@ui-sdk/vue/radio";
import { Field, FieldDescription, FieldLabel } from "@ui-sdk/vue/field";
import { Select } from "@ui-sdk/vue/select";
import CheckBox from "@/components/CheckBox.vue";
import {
  ColorPicker,
  ColorPickerArea,
  ColorPickerAreaThumb,
  ColorPickerSlider,
  ColorPickerSliderThumb,
  ColorPickerInput,
  ColorPickerSwatches,
  ColorPickerSwatchItem,
} from "@ui-sdk/vue/color-picker";
import { Tick02Icon } from "@hugeicons/core-free-icons";
import { HugeiconsIcon } from "@hugeicons/vue";
import SelectOptions from "@/components/SelectOptions.vue";
import SolarHome from "@/components/SolarHome.vue";
import HomeDrawing from "@/components/house/HomeDrawing.vue";
import { useIllustration, useRendering } from "@/components/house/view";
import {
  appearance,
  findChoice,
  installed,
  parkedCar,
  selectedCars,
  shapes,
  directions,
  layouts,
  bodies,
  equipment,
  modes,
  paintColors,
  validPaint,
  type Appearance,
  type Car,
  type Equipment,
  type RenderMode,
} from "@/domain/appearance";
import { useHome } from "@/state";
import { Message } from "@/components/ui/message";
import { useCatalog } from "./catalog";
import HelpTip from "./HelpTip.vue";
import type { Path } from "./schema";

const props = defineProps<{
  draft: unknown;
  errors?: Readonly<Record<string, string>>;
  disabled?: boolean;
  sample?: boolean;
}>();
const emit = defineEmits<{ update: [path: Path, value: unknown] }>();
const { t, locale } = useI18n();
/** The same value as in App.vue, which puts it into effect. */
const language = props.sample ? ref(locale.value) : useStorage("wattwerk-language", locale.value);
const languages = [
  { value: "de", label: "Deutsch" },
  { value: "en", label: "English" },
];
const { optionOf } = useCatalog();
const { model } = useHome();
const at = (key: string): Path => ["eosdash", "home", ...key.split("/")];
const mode = props.sample ? ref<RenderMode>("svg") : useRendering();
const preview = useIllustration(() => props.draft);
const saved = computed(() => appearance(props.draft));
const available = computed(() => installed(props.draft, saved.value));
const cars = computed(() => selectedCars(available.value.vehicles, saved.value.cars));
const nameOf = (id: string) => model.value.devices.find((d) => d.id === id)?.name ?? id;
const errors = computed(() =>
  Object.entries(props.errors ?? {})
    .filter(([key]) => key.startsWith("eosdash/home"))
    .map(([, value]) => value),
);
const options = (items: readonly string[], key: string) =>
  items.map((value) => ({ value, label: t("settings.appearance." + key + "." + value) }));
/** The same with what each choice means. */
const explained = (items: readonly string[], key: string, setting: string) =>
  options(items, key).map((item) => ({ ...item, help: optionOf(at(setting), item.value).help }));
function update(change: Partial<Appearance>) {
  if (!props.disabled) emit("update", ["eosdash", "home"], { ...saved.value, ...change });
}
function toggle(key: Equipment, show: boolean) {
  const hidden = saved.value.hidden_equipment.filter((k) => k !== key);
  update({ hidden_equipment: show ? hidden : [...hidden, key] });
}
function selectCar(index: number, id: string | null) {
  if (!id) return;
  const next = [...cars.value];
  if (id === ":none") next.splice(index, 1);
  else next[index] = saved.value.cars.find((c) => c.vehicle_id === id) ?? parkedCar(id, index);
  update({ cars: next });
}
function carOptions(index: number) {
  const result = available.value.vehicles
    .filter((id) => !cars.value.some((c, i) => i !== index && c.vehicle_id === id))
    .map((value) => ({ value, label: nameOf(value) }));
  if (index > 0) result.push({ value: ":none", label: t("settings.appearance.empty") });
  return result;
}
function editCar(index: number, change: Partial<Car>) {
  if (change.paint !== undefined && !validPaint(change.paint)) return;
  update({ cars: cars.value.map((car, i) => (i === index ? { ...car, ...change } : car)) });
}
</script>
<template>
  <div class="appearance">
    <Field class="language">
      <FieldLabel>{{ t("ui.language") }}</FieldLabel>
      <Select v-model="language"><SelectOptions :options="languages" /></Select>
      <FieldDescription>{{ t("settings.appearance.languageHint") }}</FieldDescription>
    </Field>
    <div class="preview">
      <SolarHome v-bind="preview" :mode="mode" />
      <div class="grid min-w-0 content-center gap-3">
        <h3>{{ t("settings.appearance.rendering") }}</h3>
        <RadioGroup
          class="modes"
          :aria-label="t('settings.appearance.rendering')"
          v-model:value="mode"
        >
          <Radio v-for="item in modes" :key="item" :value="item">{{
            t("settings.appearance.modes." + item)
          }}</Radio>
        </RadioGroup>
        <p class="hint">{{ t("settings.appearance.local") }}</p>
      </div>
    </div>
    <div class="grid gap-1">
      <h3>{{ t("settings.appearance.shared") }}</h3>
      <p class="hint">{{ t("settings.appearance.note") }}</p>
    </div>
    <p class="named">{{ t("settings.field.shape") }}<HelpTip :path="at('shape')" /></p>
    <RadioGroup
      class="styles"
      :aria-label="t('settings.field.shape')"
      :value="saved.shape"
      :disabled="disabled"
      @value-change="
        (value) => {
          const shape = findChoice(shapes, value);
          if (shape) update({ shape });
        }
      "
    >
      <Radio
        v-for="shape in shapes"
        :key="shape"
        class="style-tile"
        :value="shape"
        :aria-label="t('settings.appearance.shapes.' + shape)"
      >
        <HomeDrawing
          :view="{ solar: false, vehicle: false, design: { ...saved, shape } }"
          thumbnail
        />
        <span>{{ t("settings.appearance.shapes." + shape) }}</span>
        <RadioIndicator class="tick"
          ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true"
        /></RadioIndicator>
      </Radio>
    </RadioGroup>
    <div class="pair">
      <div class="field-row">
        <span class="named">{{ t("settings.field.facing") }}<HelpTip :path="at('facing')" /></span>
        <Select
          :value="saved.facing"
          :disabled="disabled"
          @value-change="
            (v) => {
              const facing = findChoice(directions, v);
              if (facing) update({ facing });
            }
          "
          ><SelectOptions
            :options="options(directions, 'compass')"
            :label="t('settings.field.facing')"
        /></Select>
      </div>
      <div class="named">
        <label class="choice"
          ><CheckBox
            :checked="saved.garage"
            :disabled="disabled"
            @update:checked="(garage) => update({ garage })"
          />{{ t("settings.field.garage") }}</label
        ><HelpTip :path="at('garage')" />
      </div>
    </div>
    <section class="grid gap-3">
      <h3 class="named">
        {{ t("settings.appearance.equipment") }}<HelpTip :path="at('hidden_equipment')" />
      </h3>
      <p class="hint">{{ t("settings.appearance.hint") }}</p>
      <div class="switches">
        <label v-for="key in equipment" :key="key" class="choice">
          <CheckBox
            :disabled="disabled || !available[key]"
            :checked="available.shown(key)"
            @update:checked="(v) => toggle(key, v)"
          />
          {{ t("settings.appearance.gear." + key) }}
        </label>
      </div>
      <div v-if="available.shown('solar')" class="pair">
        <div class="field-row">
          <span class="named"
            >{{ t("settings.field.solar_layout") }}<HelpTip :path="at('solar_layout')"
          /></span>
          <Select
            :value="saved.solar_layout"
            :disabled="disabled"
            @value-change="
              (v) => {
                const solar_layout = findChoice(layouts, v);
                if (solar_layout) update({ solar_layout });
              }
            "
            ><SelectOptions
              :options="explained(layouts, 'layouts', 'solar_layout')"
              :label="t('settings.field.solar_layout')"
          /></Select>
        </div>
        <div v-if="saved.solar_layout !== 'roof'" class="field-row">
          <span class="named"
            >{{ t("settings.field.balcony_panels") }}<HelpTip :path="at('balcony_panels')"
          /></span>
          <RadioGroup
            class="modes"
            :aria-label="t('settings.field.balcony_panels')"
            :value="String(saved.balcony_panels)"
            :disabled="disabled"
            @value-change="(v) => v && update({ balcony_panels: Number(v) })"
          >
            <Radio v-for="n in 4" :key="n" :value="String(n)">{{ n }}</Radio>
          </RadioGroup>
        </div>
      </div>
    </section>
    <section v-if="available.shown('vehicle')" class="grid gap-4">
      <div class="grid gap-1">
        <h3 class="named">{{ t("settings.appearance.driveway") }}<HelpTip :path="at('cars')" /></h3>
        <p class="hint">{{ t("settings.appearance.carHint") }}</p>
      </div>
      <div v-for="n in Math.min(available.vehicles.length, 2)" :key="n" class="grid gap-3">
        <div class="pair">
          <div class="field-row">
            <span>{{ t("settings.appearance.stall", { n }) }}</span>
            <Select
              :value="cars[n - 1]?.vehicle_id ?? ':none'"
              :disabled="disabled"
              @value-change="(v) => selectCar(n - 1, v)"
              ><SelectOptions
                :options="carOptions(n - 1)"
                :label="t('settings.appearance.stall', { n })"
            /></Select>
          </div>
          <div v-if="cars[n - 1]" class="field-row">
            <span class="named"
              >{{ t("settings.field.body") }}<HelpTip :path="at(`cars/${n - 1}/body`)"
            /></span>
            <Select
              :value="cars[n - 1].body"
              :disabled="disabled"
              @value-change="
                (v) => {
                  const body = findChoice(bodies, v);
                  if (body) editCar(n - 1, { body });
                }
              "
              ><SelectOptions
                :options="explained(bodies, 'bodies', 'cars/0/body')"
                :label="t('settings.field.body') + ': ' + nameOf(cars[n - 1].vehicle_id)"
            /></Select>
          </div>
        </div>
        <p v-if="cars[n - 1]" class="named">
          {{ t("settings.field.paint") }}<HelpTip :path="at(`cars/${n - 1}/paint`)" />
        </p>
        <ColorPicker
          v-if="cars[n - 1]"
          :value="cars[n - 1].paint"
          :disabled="disabled"
          :aria-label="t('settings.field.paint') + ': ' + nameOf(cars[n - 1].vehicle_id)"
          format="hex"
          @value-change="(paint) => editCar(n - 1, { paint })"
        >
          <div class="paints">
            <ColorPickerSwatches
              class="swatches"
              :aria-label="
                t('settings.appearance.swatches', { name: nameOf(cars[n - 1].vehicle_id) })
              "
            >
              <ColorPickerSwatchItem
                v-for="swatch in paintColors"
                :key="swatch"
                class="swatch"
                :value="swatch"
              />
            </ColorPickerSwatches>
            <ColorPickerInput
              class="control hex"
              :aria-label="
                t('settings.appearance.custom', { name: nameOf(cars[n - 1].vehicle_id) })
              "
            />
          </div>
          <details>
            <summary>
              {{ t("settings.appearance.custom", { name: nameOf(cars[n - 1].vehicle_id) }) }}
            </summary>
            <ColorPickerArea class="colors"><ColorPickerAreaThumb class="thumb" /></ColorPickerArea>
            <ColorPickerSlider channel="hue" class="hue"
              ><ColorPickerSliderThumb class="thumb"
            /></ColorPickerSlider>
          </details>
        </ColorPicker>
      </div>
    </section>
    <Message v-for="error in errors" :key="error" role="alert" tone="error">{{ error }}</Message>
  </div>
</template>
<style scoped>
.appearance {
  display: grid;
  min-width: 0;
  gap: 20px;
  container-type: inline-size;
}
.language {
  max-width: 420px;
}
.preview,
.pair {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  align-items: center;
  gap: 20px;
}
.preview {
  grid-template-columns: minmax(0, 1fr) minmax(0, 1.1fr);
  padding: 16px;
  border-radius: 12px;
  background: var(--surface-container);
}
.preview :deep(.villa) {
  width: 100%;
  max-width: 324px;
  margin: auto;
}
h3 {
  font-weight: 600;
  font-size: 1.25rem;
}
.modes {
  display: flex;
  gap: 4px;
  padding: 4px;
  border: 1px solid var(--outline);
  border-radius: 12px;
  background: var(--surface);
}
.modes :deep([role="radio"]) {
  flex: 1;
  min-width: 0;
  border-radius: 8px;
  font-size: 0.875rem;
  font-weight: 600;
  line-height: 1.2;
  padding: 8px 4px;
  overflow-wrap: anywhere;
}
@media (pointer: coarse) {
  .modes :deep([role="radio"]) {
    min-height: 44px;
  }
}
.modes :deep([role="radio"]:hover:not([data-checked])) {
  background: color-mix(in oklab, var(--primary) 10%, transparent);
}
.modes :deep([data-checked]) {
  background: var(--primary);
  color: var(--on-primary);
}
.styles {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 12px;
}
.styles :deep(.style-tile) {
  min-width: 0;
  display: grid;
  grid-template-rows: 1fr auto;
  justify-items: center;
  align-items: center;
  position: relative;
  padding: 6px 6px 12px;
  border: 1px solid var(--outline);
  border-radius: 12px;
  line-height: 1.28;
  font-size: 0.875rem;
  font-weight: 500;
}
.styles :deep(.style-tile > svg) {
  width: 100%;
  max-width: 142px;
  aspect-ratio: 1;
}
.styles :deep(.style-tile:hover) {
  background: var(--surface-container);
}
.styles :deep(.style-tile[data-checked]) {
  border-color: var(--primary);
  box-shadow: inset 0 0 0 2px var(--primary);
  background: var(--surface-container);
}
.styles :deep(.tick) {
  display: grid;
  place-items: center;
  position: absolute;
  top: 8px;
  right: 8px;
  width: 21px;
  height: 21px;
  background: var(--primary);
  color: var(--on-primary);
  border-radius: 50%;
}
.styles :deep(.tick svg) {
  max-width: 15px;
}
.named {
  display: flex;
  align-items: center;
  gap: 4px;
}
p.named {
  font-size: 0.875rem;
  font-weight: 600;
}
.field-row {
  min-width: 0;
  display: grid;
  gap: 6px;
  font-size: 0.875rem;
  font-weight: 600;
}
section {
  padding-top: 20px;
  border-top: 1px solid var(--outline-variant);
}
.switches,
.paints,
.swatches {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 14px;
}
.swatches {
  gap: 8px;
}
.swatch,
.thumb {
  border-radius: 50%;
  border: 1px solid var(--outline);
  background: var(--color-picker-color);
  height: 32px;
  width: 32px;
}
@media (pointer: coarse) {
  .swatches {
    gap: 6px;
  }
  .swatch {
    width: 44px;
    height: 44px;
  }
  .hue {
    height: 44px;
  }
}
.swatch[data-selected]:not(:focus-visible) {
  outline: 2px solid var(--primary);
  outline-offset: 2px;
}
.hex {
  width: 128px;
}
details {
  margin-top: 8px;
}
.colors,
.hue {
  position: relative;
  margin: 14px 0;
  width: 100%;
  max-width: 420px;
  touch-action: none;
  border-radius: 8px;
}
.colors {
  height: 140px;
  background: var(--color-area-background);
}
.hue {
  height: 18px;
  background: var(--color-slider-background);
}
.thumb {
  position: absolute;
  width: 18px;
  height: 18px;
  box-shadow: 0 0 0 2px var(--surface);
  transform: translate(-50%, -50%);
}
.colors .thumb {
  left: var(--color-area-x);
  top: var(--color-area-y);
}
.hue .thumb {
  left: var(--color-slider-thumb-position);
  top: 50%;
}
@container (width < 600px) {
  .preview,
  .pair {
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
  }
  .preview :deep(.villa) {
    max-width: 245px;
  }
  .styles {
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 8px;
  }
  .styles :deep(.style-tile) {
    font-size: 0.875rem;
    overflow-wrap: anywhere;
  }
  .styles :deep(.tick) {
    top: 5px;
    right: 5px;
    width: 16px;
    height: 16px;
  }
}
</style>
