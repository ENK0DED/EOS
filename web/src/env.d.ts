declare module "*.vue" {
  import type { DefineComponent } from "vue";
  const component: DefineComponent;
  export default component;
}
/** Where the pages use each component, from uses.ts. */
declare module "virtual:uses" {
  const uses: readonly import("../uses").Use[];
  export default uses;
}
