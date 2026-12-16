<script setup lang="ts">
/**
 * A live copy of one element of a component that is rendered elsewhere on this page.
 *
 * The copy keeps the classes and scope attributes of the element and of all its parents, so the
 * real style rules apply to it. It follows the original when that changes.
 */
import { onBeforeUnmount, onMounted, shallowRef, useTemplateRef } from "vue";

const props = defineProps<{ from: string; select: string }>();
const box = useTemplateRef("box");
let source: HTMLElement | null = null;
const missing = shallowRef(false);
const measured = shallowRef("");

/** Size of the first text, and the shape of the element around it. */
function measure(element: Element) {
  const texts = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
  while (texts.nextNode() && !texts.currentNode.nodeValue?.trim());
  const text = texts.currentNode.parentElement;
  const { fontSize, fontWeight } = getComputedStyle(
    text && element.contains(text) ? text : element,
  );
  const { borderRadius, padding } = getComputedStyle(element);
  return [
    `${fontSize} / ${fontWeight}`,
    borderRadius !== "0px" && `radius ${borderRadius}`,
    padding !== "0px" && `padding ${padding}`,
  ]
    .filter(Boolean)
    .join(" · ");
}

function copy() {
  const original = source?.querySelector<HTMLElement>(props.select);
  if (!box.value) return;
  // A part that a click closed keeps its last copy.
  missing.value = !original && !box.value.hasChildNodes();
  if (!original) return;
  measured.value = measure(original);
  let result = original.cloneNode(true) as HTMLElement;
  // Labels and anchors must keep pointing at the original.
  for (const element of [result, ...result.querySelectorAll("*")])
    for (const name of ["id", "for", "name", "aria-labelledby"]) element.removeAttribute(name);
  // Outside its table, a caption or a cell is as narrow as its longest letter.
  if (getComputedStyle(original).display.startsWith("table-")) result.classList.add("block!");
  // The source element counts as a parent, because styles can hang on its attributes.
  const end = source?.parentElement;
  for (
    let parent = original.parentElement;
    parent && parent !== end;
    parent = parent.parentElement
  ) {
    const shell = parent.cloneNode(false) as HTMLElement;
    for (const name of ["id", "data-source"]) shell.removeAttribute(name);
    shell.classList.add("contents!");
    shell.append(result);
    result = shell;
  }
  box.value.replaceChildren(result);
}

const observer = new MutationObserver(copy);
onMounted(() => {
  source = document.querySelector<HTMLElement>(`[data-source="${props.from}"]`);
  copy();
  if (source)
    observer.observe(source, {
      attributes: true,
      characterData: true,
      childList: true,
      subtree: true,
    });
});
onBeforeUnmount(() => observer.disconnect());
</script>

<template>
  <p v-if="missing" role="alert" class="text-destructive">
    No element {{ select }} in {{ from }}. The page changed, update the gallery.
  </p>
  <div ref="box" data-excerpt class="relative min-w-0 overflow-x-auto" />
  <p class="text-caption text-muted-foreground wrap-anywhere">{{ measured }}</p>
</template>
