<template>
  <!-- The part between the title and the actions, which scrolls. The space around it is for the
       focus rings of its fields. Hidden labels stay inside it. -->
  <div data-slot="dialog-body" class="relative -mx-3 -my-1 grid gap-4 px-3 py-1">
    <slot />
  </div>
</template>
