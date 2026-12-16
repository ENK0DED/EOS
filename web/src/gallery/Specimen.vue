<script setup lang="ts">
/** One labelled sample of a component, with the files that use it. */
import { computed } from "vue";
import uses from "virtual:uses";

const props = defineProps<{
  /** Component name as templates write it. */
  component: string;
  /** What this variant shows. */
  title?: string;
  /** Name under which an excerpt finds this sample. */
  source?: string;
  /** Draw a panel around parts that have none of their own. */
  panel?: boolean;
}>();
const files = computed(() => {
  const counts = new Map<string, number>();
  for (const { tag, file } of uses) {
    if (tag === props.component) counts.set(file, (counts.get(file) ?? 0) + 1);
  }
  return Array.from(counts, ([file, count]) => (count > 1 ? `${file} ×${count}` : file)).join(", ");
});
</script>

<template>
  <div class="grid min-w-0 content-start gap-2" :data-specimen="component">
    <p class="text-caption text-muted-foreground wrap-anywhere">
      <b class="text-foreground">{{ component }}</b>
      {{ [title, files || "not used"].filter(Boolean).join(" · ") }}
    </p>
    <div :data-source="source" :class="panel ? 'panel' : 'min-w-0'"><slot /></div>
  </div>
</template>
