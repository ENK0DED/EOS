Before using UI SDK, follow the ui-sdk skill shipped in node_modules/@ui-sdk/core/skills/ui-sdk and read node_modules/@ui-sdk/vue/docs/llms.txt. For a new primitive, also search core.md by heading and read rendering.md in the same docs folder.

## UI rules

`bun run lint` enforces these rules with `@shadcn/lint`. Oxlint checks `.ts` files and all imports. ESLint checks `.vue` files, because Oxlint cannot read Vue templates yet. Both use `uirules.ts`. No linter reads `<style>` blocks and `.css` files, so follow the rules there yourself.

- Place `Button`, `Badge`, `Dialog*` and `ChartContainer` with layout classes only. Use a variant or size for their look. Add one in `src/components/ui` when none fits. Do not restyle them from a parent, for example with `[data-slot="button"]` or a class in `<style scoped>`.
- Use the color roles of `src/style.css`, which are those of Material. `#/gallery` shows them all. Text on an accent or container takes the role with `on-` before its name. Pages, cards and fields are `surface`, menus and pop-ups `surface-container`, dialogs `surface-container-high`. A role is for its meaning: `error`, `warning`, `success`, and `primary-container` for information. The charts and device modes have colors of their own. Write every color as `oklch(lightness chroma hue)`, keep the hue of its family, and mix colors `in oklab`. Hex codes are only for the artwork, the 3D house and the colors that the server stores. Only the artwork for `Brand.vue` (`wattwerk.svg`) and `SolarHome.vue` (including `components/house/`) has its own colors. A green card sets the class `feature`, which holds its colors.
- Use one of six text sizes, 12, 14, 16, 20, 24 and 32px, also in `<style>` blocks. Write them in `rem` (14px is `0.875rem`), so that text follows the text size of the browser. Give boxes with text a `min-height`, not a `height`. 12px is for badges, axes, other short labels and the help or error directly below a field, as in Material. Weights are 400, 500 and 600, and 800 for the title of a page and the logo.
- Use one of these corner sizes: 6px for small marks, 8px for rows and boxes inside a card, 12px for cards, fields and menus, 28px for dialogs. Buttons, badges, tabs and menu entries are pills, buttons with only an icon are circles.
- A card is `.panel`: a line of `outline-variant` around it, 16px of padding and no shadow. Only what lies above the page has a shadow.
- Change the layout only at a width of 600, 840 or 1200px (`sm:`, `md:`, `lg:`, `@media (width < 600px)`). `Flow.vue` has one more for narrow phones.
- Gaps, margins and paddings are multiples of 4px, with or without the border beside them. Only to center text beside an icon 2px are fine.
- Buttons and links that stand alone are at least 44px high for fingers (`pointer: coarse`). For the mouse a button is 40px, or 32px with `size="sm"` inside a row. A field is 56px high.
- Every button has an icon before its text. A unit test checks it.
- A `FieldLabel` directly before its control in a `Field` lies inside the control. A field narrower than 11.5rem keeps it above. While a field without a unit is empty, the label is as large as its text, so give a text field a `placeholder`, at least `" "`. In the settings the name of the row is the label.
- The header is as high as the bar of Home Assistant beside it, 56px with its line, on wide windows.
- A page has at most one filled button, for its main action. The save bar of the settings lies above the page and has its own. Use `secondary` for the others, and `text` for an action that stands in a row or beside another button, such as Cancel in a dialog. There are no outlined buttons.
- Say what the user must notice with `Message` from `src/components/ui/message`: `tone` is `info`, `success`, `warning` or `error` and brings the color and the icon. `page` puts it above the content of a page in full color. Without it, it is softer and stands in a panel or dialog. Its buttons go in the slot `actions`. An error of a single field stays a `FieldError` or `.problem`.
- Open the dialog for a new plan with `PlanButton`, which waits for a running plan.
- Use `IconButton` for a button without words. It shows its name on hover and focus. Use `SearchInput` for a search.
- Report a finished action with `toast()` from `src/components/ui/toast` when the place it was started from may be out of view, such as after a dialog or an action for the whole page. A form or a model that stays in view reports its result there with a `Message` of the tone `success`. Errors and lasting states stay in the page.
- Put the part of a long dialog that scrolls in `DialogBody`, so that the title and the buttons stay in view. `data-form` on `DialogContent` fills the screen of a phone.
- Give a field the ids of its help and its error with `aria-describedby`, but only while they are shown. In the settings `useSetting()` gives them as `described`.
- While a page loads, show `.page-skeleton` or `.list-skeleton` with a hidden `role="status"`. They appear only after 0.2 s.
- `System.vue` belongs to the settings and is linked from their menu. The main navigation has five entries, which fit the bar at the bottom edge of a phone.
- Every disclosure is a `<details>` or a `Collapsible` with the arrow from `controls.css` or the settings rows. Both look like a `text` button. Do not style a `summary` on its own.
- Name devices, rooms and sources as the settings do: `model.devices`, `useRoomNames()` and `useProviders()`. An id appears only as a technical name. Show a sentence of the server with `PlanNotice`, `ReasonText` or `TechnicalDetail`, because it is English.
- Join parts of a line with words, commas or separate lines, not with a middle dot.
- Use inline styles only for positions and sizes that come from data. Pass other dynamic values as a custom property such as `--tone`.
- Use the shared looks of `src/content.css` instead of local copies. A page may change their layout, for example on phones, but not their look:
  - `.muted` introduces a page or panel. `.hint` explains a control, value or chart. Both are 14px, but 12px directly below a field. `.problem` and `.status` mark an error or a result of one field or row.
  - `.choice-card` is an answer with its explanation. `.back` leads to the page above.
  - `.facts` lists names and values, stacked, as `.rows` or as large `.figures`. `.data-table` is for tables, with `.num` on columns of numbers.
- Color device modes only with `bandClass()` from `devices/modes.ts`. When you change a mode color, keep the hues equal in both themes and on the green device card, and check them for color blindness.
- Before using a class from another file, check that its selector reaches the element. `devices/form.css` (`.form`, `.fields`, `.legend`) only applies inside `.devices` and `[data-form]`.
- Do not use `:has()` on `html` or `body` with another selector after it, such as `body:has(.bar) .toast`. It makes large pages slow. Set a custom property there and read it below.
- Import `reka-ui` only in `src/components/ui`, and import those components from their index.
- `@ui-sdk/vue` components have no look of their own. Style them with the shared classes such as `.control`. `no-restyle` does not check them.
- Add an exception to `uirules.ts` with the reason. Do not disable a rule inline.

## Component gallery

`#/gallery` shows every component in every variant, and every element that is no component yet. The only link is in the About dialog. The page runs on the made-up home in `src/gallery/sample.ts` and never calls the server.

- Add a sample to the matching `src/gallery/*Samples.vue` when you add a component, variant or state.
- List a new one-off element or style in `src/gallery/oneoffs.ts`. Remove it there when you turn it into a component. The browser test fails when a listed element no longer exists.
