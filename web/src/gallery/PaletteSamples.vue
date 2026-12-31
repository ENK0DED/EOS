<script setup lang="ts">
/** Every color role of the theme, and the colors of the charts and the device modes. */
/** Each accent has the color itself, a container for larger areas, and a text color for both. */
const accents = ["primary", "secondary", "tertiary", "success", "warning", "error"];
/** Messages use them, the same in both themes. */
const vivid = ["info", "success", "warning", "error"];
const surfaces = [
  ["surface", "Page, cards and fields"],
  ["surface-container-lowest", "Paper of pictures"],
  ["surface-container-low", "Quiet areas"],
  ["surface-container", "Menus and pop-ups"],
  ["surface-container-high", "Dialogs"],
  ["surface-container-highest", "Neutral badges"],
];
const lines = [
  ["outline", "Edge of a field"],
  ["outline-variant", "Edge of a card, dividing lines"],
  ["on-surface", "Text"],
  ["on-surface-variant", "Explanations and icons"],
];
const data = ["sun", "sun-line", "usage", "charge", "tariff", "heat", "feature"];
const modes = ["mode-charge", "mode-discharge", "mode-auto", "mode-run", "mode-off"];
</script>
<template>
  <div class="grid min-w-0 content-start gap-2">
    <p class="text-sm text-on-surface-variant">
      <b class="text-on-surface">Accents</b>, the color, its container, and the text on each
    </p>
    <div class="panel">
      <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
        <div v-for="name in accents" :key="name" class="overflow-hidden rounded-xl text-sm">
          <p class="tone" :style="{ '--tone': `var(--${name})`, '--text': `var(--on-${name})` }">
            {{ name }}
          </p>
          <p
            class="tone"
            :style="{
              '--tone': `var(--${name}-container)`,
              '--text': `var(--on-${name}-container)`,
            }"
          >
            {{ name }}-container
          </p>
        </div>
      </div>
    </div>
  </div>
  <div class="grid min-w-0 content-start gap-2">
    <p class="text-sm text-on-surface-variant">
      <b class="text-on-surface">Messages</b>, the same in both themes
    </p>
    <div class="panel">
      <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <p
          v-for="name in vivid"
          :key="name"
          class="tone rounded-xl text-sm"
          :style="{ '--tone': `var(--${name}-vivid)`, '--text': `var(--on-${name}-vivid)` }"
        >
          {{ name }}-vivid
        </p>
      </div>
    </div>
  </div>
  <div class="grid min-w-0 content-start gap-2">
    <p class="text-sm text-on-surface-variant">
      <b class="text-on-surface">Surfaces</b>, from the page up to what lies on top
    </p>
    <div class="panel">
      <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
        <p
          v-for="[name, use] in surfaces"
          :key="name"
          class="tone rounded-xl border text-sm"
          :style="{ '--tone': `var(--${name})`, '--text': 'var(--on-surface)' }"
        >
          <b>{{ name }}</b><br />{{ use }}
        </p>
        <p
          class="tone rounded-xl text-sm"
          :style="{ '--tone': 'var(--inverse-surface)', '--text': 'var(--inverse-on-surface)' }"
        >
          <b>inverse-surface</b><br />Results at the bottom edge, names of icons
        </p>
        <p
          class="tone rounded-xl text-sm"
          :style="{ '--tone': 'var(--inverse-primary)', '--text': 'var(--on-primary-container)' }"
        >
          <b>inverse-primary</b><br />An action on inverse-surface
        </p>
      </div>
    </div>
  </div>
  <div class="grid gap-6 md:grid-cols-2">
    <div class="grid min-w-0 content-start gap-2">
      <p class="text-sm text-on-surface-variant"><b class="text-on-surface">Text and lines</b></p>
      <div class="panel">
        <ul class="grid gap-3 text-sm">
          <li v-for="[name, use] in lines" :key="name" class="flex items-center gap-3">
            <i class="dot" :style="{ '--tone': `var(--${name})` }" /><span
              ><b>{{ name }}</b>, {{ use }}</span
            >
          </li>
        </ul>
      </div>
    </div>
    <div class="grid min-w-0 content-start gap-2">
      <p class="text-sm text-on-surface-variant">
        <b class="text-on-surface">Charts and device modes</b>
      </p>
      <div class="panel">
        <ul class="grid grid-cols-2 gap-3 text-sm">
          <li v-for="name in [...data, ...modes]" :key="name" class="flex items-center gap-3">
            <i class="dot" :style="{ '--tone': `var(--${name})` }" />{{ name }}
          </li>
        </ul>
      </div>
    </div>
  </div>
</template>
<style scoped>
.tone {
  padding: 12px 16px;
  background: var(--tone);
  color: var(--text);
}
.dot {
  flex: none;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: var(--tone);
}
</style>
