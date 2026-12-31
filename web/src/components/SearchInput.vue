<script setup lang="ts">
/** A field to search a list, with a magnifier. */
import { Search01Icon } from "@hugeicons/core-free-icons";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Input } from "@ui-sdk/vue/input";

defineOptions({ inheritAttrs: false });
const text = defineModel<string>({ required: true });
</script>
<template>
  <div class="control">
    <HugeiconsIcon :icon="Search01Icon" :stroke-width="2" aria-hidden="true" />
    <!-- An empty label needs a placeholder to know that the field is empty. A hint replaces it. -->
    <Input v-model="text" placeholder=" " v-bind="$attrs" class="bare" type="search" />
  </div>
</template>
