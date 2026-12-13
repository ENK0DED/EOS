# Wattwerk dashboard prototypes

From this directory, run `bun install --frozen-lockfile` and `bun run dev`.
Use the floating arrows or Left and Right outside a control to change designs.
The URL selects the starting view.

- `?variant=A` shows solar production and where the power goes.
- `?variant=B` compares hourly demand and prices with appliance schedules.
- `?variant=C` starts with a device and its planned run.

Try skipping the EV charge, then inspect demand at 14:00 in the planner.
The example uses a fixed local Wednesday at noon. Each power sample represents
one hour. Changing a future appliance run updates demand and energy totals.
Reloading resets the schedule. The forecast is illustrative and does not
run the optimizer or send commands to Home Assistant.

## Builds

- `bun run prototype` creates a standalone comparison in `dist-prototype/index.html`.
- `bun run build` creates a static bundle in `dist/` with the switcher hidden.
  Serve that directory at the root of the app's ingress prefix with a trailing slash.
  Assets including DM Sans are local. The router uses the current page path.
- `bun run typecheck` runs Bun's checker on TypeScript and vue-tsc on Vue files.

The frontend uses Vue 3, Vite, Tailwind, shadcn-vue and Vercel UI SDK.
Effect handles schema decoding, schedule changes and app startup.
Vue handles rendering and reactivity. Based on Akkudoktor-EOS and the work of
its contributors. See the repository's LICENSE and NOTICE.
