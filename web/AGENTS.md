Before using UI SDK, follow the ui-sdk skill shipped in node_modules/@ui-sdk/core/skills/ui-sdk and read node_modules/@ui-sdk/vue/docs/llms.txt. For a new primitive, also search core.md by heading and read rendering.md in the same docs folder.

## UI rules

`bun run lint` enforces these rules with `@shadcn/lint`. Oxlint checks `.ts` files and all imports. ESLint checks `.vue` files, because Oxlint cannot read Vue templates yet. Both use `uirules.ts`. No linter reads `<style>` blocks and `.css` files, so follow the rules there yourself.

- Place `Button`, `Badge`, `Dialog*` and `ChartContainer` with layout classes only. Use a variant or size for their look. Add one in `src/components/ui` when none fits. Do not restyle them from a parent, for example with `[data-slot="button"]` or a class in `<style scoped>`.
- Use theme colors from `src/style.css`. Only the artwork for `Brand.vue` (`wattwerk.svg`) and `SolarHome.vue` (including `components/house/`) has its own colors. The `<style>` blocks of `DeviceDetail.vue`, `DeviceNow.vue` and `Flow.vue` still have some, do not add more. Shadows are exempt.
- Use the theme scale instead of arbitrary values: `text-caption` is 13px.
- Use inline styles only for positions and sizes that come from data. Pass other dynamic values as a custom property such as `--tone`.
- Use the shared looks of `src/content.css` instead of local copies. A page may change their layout, for example on phones, but not their look:
  - `.muted` (14px) introduces a page or panel. `.hint` (13px) explains a control, value or chart. `.problem` and `.status` show errors and results.
  - `.notice` is a message for the whole page, `.callout` one inside a panel or dialog.
  - `.facts` lists names and values, stacked, as `.rows` or as large `.figures`. `.data-table` is for tables, with `.num` on columns of numbers.
- Color device modes only with `bandClass()` from `devices/modes.ts`. When you change a mode color, keep the hues equal in both themes and on the green device card, and check them for color blindness.
- Before using a class from another file, check that its selector reaches the element. `devices/form.css` (`.form`, `.fields`, `.legend`) only applies inside `.devices` and `[data-form]`.
- Import `reka-ui` only in `src/components/ui`, and import those components from their index.
- `@ui-sdk/vue` components have no look of their own. Style them with the shared classes such as `.control`. `no-restyle` does not check them.
- Add an exception to `uirules.ts` with the reason. Do not disable a rule inline.

## Component gallery

`#/gallery` shows every component in every variant, and every element that is no component yet. The only link is in the About dialog. The page runs on the made-up home in `src/gallery/sample.ts` and never calls the server.

- Add a sample to the matching `src/gallery/*Samples.vue` when you add a component, variant or state.
- List a new one-off element or style in `src/gallery/oneoffs.ts`. Remove it there when you turn it into a component. The browser test fails when a listed element no longer exists.
