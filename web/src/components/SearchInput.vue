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
    <Input v-model="text" v-bind="$attrs" class="bare" type="search" placeholder=" " />
  </div>
</template>
