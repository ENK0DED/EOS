<script setup lang="ts">
import { Checkbox, CheckboxIndicator } from "@ui-sdk/vue/checkbox";
import { HugeiconsIcon } from "@hugeicons/vue";
import { Tick02Icon } from "@hugeicons/core-free-icons";
const checked = defineModel<boolean>("checked", { required: true });
</script>
<template>
  <Checkbox :checked="checked" @checked-change="(value) => (checked = value === true)"
    ><CheckboxIndicator
      ><HugeiconsIcon :icon="Tick02Icon" :stroke-width="2" aria-hidden="true" /></CheckboxIndicator
  ></Checkbox>
</template>
