<template>
  <!-- The part between the title and the actions, which scrolls. The space around it is for the
       focus rings of its fields. -->
  <div data-slot="dialog-body" class="-m-1 grid min-h-0 gap-4 overflow-y-auto p-1">
    <slot />
  </div>
</template>
