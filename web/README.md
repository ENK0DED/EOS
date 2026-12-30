# Wattwerk for Akkudoktor-EOS

Wattwerk displays the home's energy flow, forecast, optimizer results and device schedules.
**Settings → Set-up** leads to the first plan. **Plan now** submits runtime overrides to
EOS. A run can take several minutes. Only one write operation runs at a time in this tab.
Ordinary edits can wait up to ten minutes behind a running plan. If a connection drops,
reload and check the value before retrying. Database enablement and the storage location take effect after Save and restart. History stays in the old folder. Other edits take effect with **Save**, which also writes the
config file. EOS can also save automatically. Use a disposable EOS instance for development and import providers for test data.

Every setting has one page, a name and an explanation in plain words
(`src/settings/catalog`, see its README). The pages show what most homes need. Fine tuning and
expert settings are folded below on the page they belong to, and **All settings** finds each of
them by name. The recommendation next to a setting is only a hint: it takes effect only if you
choose it and save.

There is one **Save** button for all pages. It checks all edits together. Fix any required
fields, text lengths, numeric steps or list sizes flagged beside the fields before continuing: a
local validation error prevents all writes. Edits stay in the draft across refreshes and pages
until they are saved or discarded.
Pending device removals survive a refresh. If a device changed on the server
while its removal was pending, choose whether to keep it or confirm removal.
The server then checks each write individually. If it refuses a
later edit, earlier accepted changes stay active but are not in the file yet. Correct the refused field
and retry to send only the unconfirmed edits.

Before each write the page checks that the server still has the value you saw. If somebody
changed it meanwhile, nothing is written and you choose between the new value and yours.
This also holds between the writes of one Save and for a field whose JSON is incomplete. The
check counts only with a decoded value, or with the server's own problem document for a missing
key. After an empty answer or a page of a proxy nothing is written and your edit stays. A write
is refused only if the server says so in a problem document with status 4xx. After any other
failure the page reads the settings again, and a change that took effect waits for another **Save**.
If they cannot be read, or after a restore or reset without an answer, nothing can be changed or
saved until all settings have been read again. A save, a restore and a reset lock the
form, **Discard** and the set-up steps until their last read has ended.

Whether the settings are saved is what the server says: `GET /v1/runtime` tells with
`settings_saved` whether the file holds the settings in effect, and with `settings_pending`
whether the server still works on a change, also one whose browser is gone. The page takes the
settings and this state only together: it reads the runtime, the settings and the runtime again,
and tries again if `started_at` or `revision` changed in between (`readSettings` in
`src/snapshot.ts`, at most three times). It does so before and after every write, never from the
answer of the write itself. While a change is pending or no attempt succeeds, the form is locked
and the state is "Not known whether saved".

**Save** writes everything in effect to the file. If somebody else changed the settings since the
page showed them, or a restore waits, nothing is saved: the page shows the settings of now, and
you decide. The file cannot keep some values, for example an empty one over a default. The page
says so after the save. It also says so when the automatic save is long overdue.

An older server does not tell the state. The page then knows only its own changes, and says that
it is not known whether the settings are saved until it has saved them itself.

A server without `ETag` leaves a short gap between the check and the write.
A stored secret stays hidden. A replacement stays in its field until it is saved, the reason
for a refused one is not shown, and the `ETag` tells whether somebody else replaced it, also
after you decided to keep your replacement.
Names of new devices use letters, digits, `-` and `_`. Blank list and map entries are refused.

**Set-up** starts with suggestions from `GET /v1/homeassistant/home`: the meters, prices and
battery of the energy dashboard and the inputs of the inverter. Each one names its source and how
sure it is. You can change it or leave it out, and a guess is never ticked. A setting that has a
value is never suggested. The number of roof sides is a question, because Home Assistant can show
one solar system that lies on several sides. The steps only edit. The last one lists all open
answers, and **Save** writes them. Without Home Assistant or with an older server, the set-up
starts with recommendations only.

Each step lists what the server still needs before it can plan. While there are open edits, and
without an answer of `GET /v1/config/readiness`, the page applies its own, smaller set of rules.
In **Location** you can search for a place. The browser sends the text to
[Open-Meteo](https://open-meteo.com/en/docs/geocoding-api) only when you start the search, and
Wattwerk does not store it. **Ask Home Assistant** reads the position of the home that Home
Assistant knows. Both only fill in the fields.

**Plan now** previews the configured control intervals, optional tail, forecast
points per series and appliance cycle work. A warning allows planning to proceed.
Correct reported settings errors before starting. The preview has a two-second
deadline so older or busy servers can still accept a run. The server validates
the submitted run independently. Actual data coverage can shorten the tail.
Device details show the reported mode and its last transition alongside the
planned mode. Only recent transitions with recognized modes can trigger a
difference notice. Power samples carry no mode. The schedule of a
battery lists the planned limit of solar charging where there is one.

Battery and vehicle charge overrides start switched off. Enabling one suggests
a percentage only from a measurement within the configured maximum age.
An untouched suggestion is checked again on submission. If it expires, enter
the charge yourself or switch off the override. If settings change while you
edit, the dialog keeps compatible overrides and warns about removed ones.
A change to the home time zone resets local time ranges.

Open **Models** to inspect local training, available history and accuracy against the
baseline. Each settings link opens the relevant provider or heating section. The native
server decides which models can be retrained or reset. Both actions require confirmation.
Reset discards learned parameters and keeps observations. Training may continue in the
background. The page refreshes every 30 seconds while visible, or every five seconds
during training. Use the dashboard and Wattwerk server from the same build.
Python EOS does not expose `/v1/models`.

For **Adaptive PV**, eligible training days can differ from the days used to measure
accuracy. The archive counts retained records. Its allocation covers the full PV database,
including unused pages in memory or on disk, and excludes journal files. Servers with
retained accuracy report whole-plant errors separately from recent results. Each forecast
horizon counts completed pairs and distinct days in a rolling 730-day UTC window.
The percentage shows how much the model's mean absolute error changed relative to the
uncorrected forecast. When the baseline error is zero, any increase is shown in watts.

The weather panel in **Models** shows the active provider, the last successful update,
remaining coverage and any reason for switching providers or failing. In **Settings → Weather**,
**Use recommended settings** stages OpenMeteo first, BrightSky second and ClearOutside
last. If all three fail, the preset allows a complete forecast from the current session
up to three hours old. Each online provider receives the location when queried.
Review the edits before you choose **Save**.

You can also choose the providers individually. With no fallbacks, only the primary
runs. A maximum age of 1–24 hours allows reuse. The default of 0 disables it. With
no primary provider or with WeatherImport, Wattwerk skips both failover and reuse.

**Forecast** compares the last days with the measurements. Only hours with both count.
**Price outlook** shows the import price with fees, and from the hour without a market price
the estimate with its likely and possible range, also beyond the end of the plan. **Price ranges
by hour** lists these ranges as text. Under a day stand only the lowest and the highest end of its
hourly ranges, which need not be the range of any hour. Both parts need a server with
`GET /v1/prediction/overview` and stay hidden otherwise.

## Operations and data transfer

**System** shows readiness, active storage, pending writes, job durations
and recent operations. Filtering the log reloads only the log. Refresh
updates all diagnostics, including the filtered log. During a run, the banner reports measurement
collection, forecast updates, planning or adapter dispatch. The receipt
for a plan or forecast refresh stays in
the tab during reload. After a lost response, the planning dialog shows the
request status and blocks another start. You can close it while Wattwerk checks
the result. If a server restart or eviction removed the receipt,
check the plan and the last refresh before acknowledging the uncertainty.
The last complete chart refresh stays visible if a series times out.

**Failed runs** lists the reports the server writes when a run fails for an unexpected reason.
The error message of such a run links to its report. A report contains settings of the home, so
read it before you share the download, which is the file as the server sends it. A run that only lacks forecast data has no report when
you started it yourself. The version of the server is under **About**.

**Transfer numeric readings** exports raw values for one key in 24-hour
requests. The start is inclusive and the end exclusive. Use explicit offsets.
The destination chooses measurement or forecast history for export and the
specific import provider for upload. Use a configured writable key and its
native unit. Each file contains an ordered JSON array such as
`[["2026-03-01T00:00:00Z",120],["2026-03-01T00:05:00Z",132]]`.
Each timestamp must be unique and aligned to whole seconds. Files are
limited to 16 MiB and 200,000 finite numeric values. Split longer exports
into months or days. The browser validates the file before enabling Import.
Each request covers up to 2,000 values and less than 24 hours between
the first and last. On failure check the first unconfirmed range before
resuming. Earlier accepted pages stay applied. Save to persist changes.

**Models → Heating check** is an optional observation for enabled zones
with direct heating. Confirm that the meter measures only that zone's space
heat. The comparison uses the latest seven days of local measurements.
The fitted and configured building models get the same measured outdoor
temperature and heat input. The simpler baseline holds room temperature
constant. A smaller error over 30 minutes cannot establish day-ahead
accuracy or energy savings. When a fit fails the accuracy check, the
report still shows the measured errors and withholds the parameters.
No results are applied to heating or saved.

## Develop and verify

Run these commands from `web/` with Bun 1.5.0 and Node.js 26.15.1, the versions used in CI.

```sh
bun install --ignore-scripts --frozen-lockfile
env EOS_API_ORIGIN=http://127.0.0.1:18652 bun run dev
```

Start `wattwerk --host 127.0.0.1 --port 18652` with a disposable data folder first.
Set the origin to that server. Vite forwards `/v1` in development only.
Run the checks from the same directory.

```sh
bun run typecheck
bun run lint
bun run format
bun run test
bun run build
bun --bun playwright install chromium
bun run test:e2e
```

The type check runs `bun check` and TypeScript 7.1.2 (`tsc --noEmit`) over the app's
TypeScript, tooling and browser tests. [Golar's compiler mode](https://golar.dev/modes/tsc/)
uses its own bundled compiler and [Vue plugin](https://golar.dev/languages/vue/) for
the app's TypeScript and Vue templates. Run Golar under Node. Forcing Bun with
`--bun` prevents the plugin from loading Vue's template generator.

Keep the [TypeScript aliases](https://devblogs.microsoft.com/typescript/announcing-typescript-7-0/#running-side-by-side-with-typescript-60)
until a typescript-eslint release [formally supports TypeScript 7.1](https://github.com/typescript-eslint/typescript-eslint/issues/13457).
Version 8.77.0 still stops when `typescript` resolves to 7.x.
`@typescript/native` supplies the stable [7.1 compiler](https://devblogs.microsoft.com/typescript/announcing-typescript-7-1/).
The `typescript` alias supplies the 6.x API that the ESLint parser still needs for the
Vue design rules. Oxlint continues to check TypeScript and imports.

Keep DM Sans at 5.3.1. Version 6.0.0 fixes its `wght` files at optical size 9 instead
of 14, which changes the width of all text. Fontsource tracks the same change
[in other families](https://github.com/fontsource/fontsource/issues/2022).

Playwright loads the built files under a simulated Home Assistant ingress prefix
and intercepts the requests.
Set `WATTWERK_TEST_BINARY` to an absolute path to the executable to also run
the native ingress test. It starts a disposable process on loopback with the
test household, refreshes forecasts, reloads the route and runs the planner. To reuse an installed Chromium, set
`PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to the executable and skip the browser install.
Vitest and Playwright use Python REST recordings from `integ/all` at `aec26e25`.
The API fixtures retain the original bodies. The domain fixture directory contains
decompressed response bodies and is excluded from formatting to preserve their bytes.

## Serve the build

Serve the contents of `dist/` at the EOS app root next to `v1/`. The public URL must end
in a slash. Hash routes such as `#/devices/bat1` survive a reload. Fonts, hashed assets
and REST calls are relative to that root. No history fallback, CDN or inline script is needed.
Set `WATTWERK_WEB_ROOT` to the absolute path of `dist` before starting the server.
The [packaging guide](../rust/packaging/README.md) includes the dashboard in the Home Assistant app.

Deploy the entire build together with the matching server. Vite writes Brotli (quality 11)
and gzip (level 9) copies of the HTML, JavaScript, CSS and SVG alongside the originals.
The server picks a copy at the original URL using `Accept-Encoding`. Keep the originals
for clients that request uncompressed files. Fonts already use WOFF2. A reverse proxy
should preserve `Vary: Accept-Encoding` and avoid compressing an encoded response twice.

The WebGPU renderer loads on demand. Three.js core and shaders, the WebGPU engine with
add-ons, and the Wattwerk scene have separate content hashes. A scene edit can reuse
both cached library files. SVG mode loads none of the three. The browser suite checks
this loading boundary, each chunk's size and both compressed copies against the originals.

## Data and maintenance

- In **Settings → Appearance**, the native dashboard saves the house style, front door direction,
  garage, solar placement, equipment visibility and up to two vehicles under `eosdash.home`.
  If an older configuration repeats a vehicle ID, the first appearance is kept.
  Only configured devices appear. Cable and fan activity use fresh device power, the battery
  indicator and inverter use measured readings, and parking and room lighting are decorative.
  Balcony panels and vehicle styling have no effect on the energy model.
  The unbranded hatchback, sedan, estate and SUV take their proportions from the VW ID.3,
  Hyundai IONIQ 6, BMW i5 Touring and Tesla Model Y. Both 3D and SVG use the same dimensions,
  body profiles, wheel designs and charging ports. These are body styles, independent of
  statistical market segments. Existing paint, vehicle IDs and body choices carry over.
  Each parking space aligns with its garage door. Without a garage the battery and inverter stand
  on a separate rack. The heat pump always has its own pad. Balcony-only solar hides
  the wall-mounted inverter. The illustrated panel choice does not change the stored
  inverter or the battery.
  The battery light uses fresh measured power. Green means charging, amber means
  discharging and blue means idle. Violet means different batteries are charging and
  discharging at the same time. The power label gives their net transfer. If any pack
  lacks fresh power or the dashboard is offline, the light stays off. Single-channel
  meters are supported. When both channels report, a stale channel makes the net
  battery reading unavailable. Measured charge percentage is independent.
  The green inverter light follows fresh solar power or an increasing energy counter.
  The latest counter sample must be fresh. The previous one must be within the
  configured meter gap. The **Equipment** view spells out the battery state in English or German.
  A fresh positive vehicle reading shows charging and a negative one shows discharge.
  Idle, stale and offline readings leave the cable on its stand. A charging schedule
  is not evidence that a vehicle is plugged in. The gallery includes a connected,
  idle car to show the separate state without implying live connection telemetry.
- Each browser saves its rendering preference separately. Animated 3D uses Three.js with WebGPU,
  waits for submitted work and can reach 60 fps in active weather when the device keeps up.
  Quiet nights update only a few times per second. Between room lighting changes the
  sun and shadows move without rebuilding the house. Chimney smoke and runoff fade
  with the weather.
  Slow devices reduce resolution and frame rate. The scene releases the device offscreen or
  when the tab is hidden. Still 3D (also used for reduced motion) caches up to 12 images and
  releases the device after rendering. SVG skips the renderer and doubles as the WebGPU fallback.
- Select the house on the overview to explore it. Drag or use arrow keys to orbit, scroll
  or pinch to zoom, and hold Shift while dragging or use two fingers to pan. Home resets
  the view. Escape closes it and returns focus to the house. SVG supports zoom and pan.
  The dashboard pauses its animation while the larger view is open. The expanded still
  view redraws on demand. **Equipment** labels the configured devices and shows available
  measurements. Each parked car shows its own signed power. Heat pump and radiator
  readings are separate. A missing meter leaves its group total blank.
  Plans and forecasts remain in the surrounding dashboard.
- `SolarHome.vue` keeps the viewport transparent. An atmospheric sky and the garden illuminate
  physical glass with furnished rooms behind it. The sun follows the configured coordinates
  and time. Forecast daylight and local clock time are fallbacks. The front door faces south by
  default. Changing its orientation rotates wind and sunlight while the camera stays fixed.
  WebGPU uses screen-space indirect lighting and ambient occlusion where the adapter
  supports the required render target. It reuses that pass until the view or sky changes.
  Other WebGPU adapters use ambient occlusion alone. Architecture, planting and paving
  share small locally generated normal maps. Device changes can update utility fittings
  or the cars independently of the structure, garden and environment capture.
  Illuminated windows, chimney plumes, curtains, birds and insects are decorative.
  Room light does not indicate occupancy.
- The garden follows the home's local calendar. Northern spring, summer, autumn and winter
  begin in March, June, September and December. Negative latitudes shift the seasons by
  six months. Missing coordinates use the northern calendar. Forecasts determine snow
  independently, including on the roof and balcony panels.
- `src/domain/weather.ts` recognizes Open-Meteo WMO codes, Bright Sky conditions and icons,
  Clear Outside descriptions and matching WeatherImport values. Cloud cover, visibility, wind
  and precipitation amount refine each scene. Precipitation probability alone leaves it dry.
  Rain falls into irregular reflective pools. Fog extends through the open air, and
  silent lightning lights nearby surfaces. The weather fades at the edges. Gusts affect
  branches, ground cover, airborne leaves and precipitation together.
  During changes in surface moisture or snow, WebGPU briefly retains the previous
  color buffer to blend matching surfaces. Moving the camera ends that transition.
  Up to 12 hours of available weather, temperature and irradiance inform visual estimates
  of lingering snow and wetness. Gaps reset the estimates. In `#/gallery`, use **House style**,
  **House season**, **House weather**, **Battery status** and **Night lighting** to preview combinations offline.
- Vue 3, Tailwind, shadcn-vue and Vercel UI SDK render the interface. English and German
  labels are in the message modules. Server diagnostics and provider identifiers stay intact.
- shadcn-vue uses Hugeicons. Import individual icons from `@hugeicons/core-free-icons`
  and render them with `HugeiconsIcon` from `@hugeicons/vue` at stroke width 2.
  Keep the icon decorative when the control already has a text label or accessible name.
  When regenerating Button, Badge or Chart, keep variants and chart context in sibling
  modules. Components import those modules directly to avoid circular imports through the
  public index.
- `src/api/` decodes the wire format with Effect Schema. The Effect service returns tagged
  errors. `src/state.ts` checks health and the plan every 30 seconds in a visible tab and
  reloads details on change, return to the tab or after five minutes.
- `src/domain/` builds the home-zone timeline. It converts W and interval Wh to kW and
  per-Wh prices to per-kWh prices. Positive grid power means import and positive battery
  power means charging. Meter intervals and fresh resource readings take priority over
  planned values. The overview labels incomplete groups as partial readings
  and suppresses their direction arrows. Forecast charts draw these values
  with dashed lines. The live display and the planning suggestion use the same
  charge sample. A long charge age limit extends only the charge queries,
  leaving the chart window unchanged. Live battery charge uses the latest observation
  through now, within the configured maximum age. If unavailable, the dashboard
  labels the planned value or shows a dash. A measurement uses a charge fraction and a run override uses percent.
- The API has no currency setting. Like EOSdash, `src/format.ts` uses the home's time zone
  to infer the currency. The lookup in `src/currencies.json` maps Babel CLDR zone territories
  and aliases to their first current tender currency. The plan setting
  `eosdash.plan.price_minor_unit` selects minor units for prices where available.
  Unknown territories show a currency warning.
- `src/settings/schema.json` is generated from `rust/crates/eos-http/data/openapi.json` and Python
  provider definitions. After changing them, run `bun src/settings/schemagen.ts` then
  `bun --bun oxfmt --write src/settings/schema.json`. The schema test checks for drift.

Based on Akkudoktor-EOS and the work of its contributors. See the repository's LICENSE and NOTICE.

### Dashboard controls

Use the shared Button for actions. Only submit buttons should specify
`type="submit"`. Compose SDK triggers through their render slots so
focus, keyboard behavior and disabled state stay on one element. Use
ConfirmDialog for confirmations, SelectOptions for single-choice lists
and CheckBox for boolean choices in forms. Shared field styles live in
`src/controls.css`, shared text, list, table and message styles in
`src/content.css`. Keep native links, disclosure details, progress,
file pickers and chart range inputs for their browser behavior.

Use the translation catalogs for both languages, including count forms.
Keep the EOS name for upstream attribution and imports.
