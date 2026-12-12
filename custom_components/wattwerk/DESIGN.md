# Design of the Wattwerk integration for Home Assistant

Wattwerk is the working name of the product. In code it lives in one
place per kind of file: `NAME` in `const.py`, `name` in `manifest.json` and
`hacs.json`, `title` in `strings.json` and the translations. The domain
`wattwerk` is part of every entity id and every action name; changing it later
means a migration for users, so it should be settled before the first release.

The integration connects Home Assistant to a running energy management server
over its REST interface (`openapi.json` at the repository root). The server is
the Python server of Akkudoktor-EOS or its re-implementation in Rust with the
same interface. The integration is tested against answers recorded from the
Python server.

The owner's requirement is to be "as interactive as possible": what a user
would otherwise do in EOSdash or by editing `EOS.config.json` should be
possible from Home Assistant entities and actions.

## 1. What the server offers

The interface has 66 paths with 75 operations. Grouped by what they mean for
Home Assistant:

| Group | Operations | Meaning |
|---|---|---|
| Health | `GET /v1/health` | Liveness, version, process start, start and time of the last energy management run. No authentication anywhere in the interface. |
| Configuration | `GET/PUT /v1/config`, `GET/PUT /v1/config/{path}`, `PUT /v1/config/file`, `POST /v1/config/reset`, `GET /v1/config/backup`, `PUT /v1/config/revert` | The whole configuration as one document (about 25 kB), single values by `/`-separated path. Writes answer with the whole configuration. Secrets are masked as `***`. `reset` reloads the file, `file` saves, `revert` restores a backup. Validation errors are RFC 9457 problem documents (status 400). |
| Energy management | `POST /v1/energy-management/run`, `GET /v1/energy-management/plan`, `GET /v1/energy-management/optimization/solution`, `.../solution/OHMRAKEL42`, `.../thermal-plan` | Run now (optionally with state of charge, forecasts, vehicle plug-in times, changed devices), the plan (instructions per device with execution times), the solution (costs, revenues, losses, per-slot series of every device and the forecasts used), details of the device-by-device optimizer (warnings, objective), room temperature plans of heat sources. |
| Legacy solutions | `.../solution/GENETIC`, `GENETIC0`, `GENETIC/pdf`, `POST /optimize`, `POST /v1/optimize`, `GET /strompreis`, `POST /gesamtlast`, `GET /gesamtlast_simple`, `GET /pvforecast`, `GET /visualization_results.pdf` | Compatibility with older clients and the genetic optimizer. |
| Predictions | `GET /v1/prediction/keys`, `/providers`, `/series`, `/dataframe`, `/list`, `POST /v1/prediction/update[/{provider}]`, `PUT /v1/prediction/import/{provider}`, `DELETE /v1/prediction/range`, `GET .../pvlib/modules`, `.../pvlib/inverters` | Forecast series by key (PV power, load, price, feed-in tariff, weather), forced updates, imports. |
| Adaptive PV | `GET /v1/prediction/pv-adaptive/status`, `/comparisons`, `/latest`, `PUT .../samples` | Learning PV forecast, diagnostics. |
| Measurements | `GET /v1/measurement/keys`, `PUT /v1/measurement/samples`, `GET .../samples`, `PUT .../value`, `GET/PUT .../series`, `PUT .../dataframe`, `PUT .../data`, `DELETE .../range`, `GET .../energy`, `GET .../household`, `POST .../battery-capacity/{id}` | Measured values the optimizer reads (state of charge, power, meter readings, temperatures). |
| Resources | `GET/PUT /v1/resource/status` | Status of a device resource (S2 style). |
| Thermal | `GET/POST /v1/thermal/absences`, `POST .../back`, `PUT/DELETE .../{id}` | Reported absences for the heat planning (needs the presence provider). |
| Profiles | `GET /v1/profile`, `GET/PUT/DELETE /v1/profile/{kind}/{name}`, `GET .../schema` | Battery, inverter and heat pump profiles. |
| Admin | cache, database, restart, shutdown, `GET /v1/logging/log` | Maintenance, and the server's own log (only when file logging is on). |

Facts from reading the handlers that shape the design:

- `GET /v1/health` is cheap and carries `energy-management.last_run_datetime`.
  A change of it means a new run; only then are the large documents (plan,
  solution of about 70 kB) fetched again. A server that has never optimized
  reports the current time there on every request (the server passes None to
  its date conversion, which means "now"; a fault of the server). So the
  value counts only while a plan exists; without a plan each poll asks for the
  plan (a cheap 404) and fetches everything once it appears. The "last
  optimization" sensors use `generated_at` of the plan (or solution) and are
  unknown while there is none.
- `ems.notify_url` makes the server POST a small JSON event
  (`{"event": "optimization_completed", ...}`) after every completed
  optimization. A Home Assistant webhook receives it, so updates arrive
  without waiting for the next poll.
- A plan instruction holds for its resource from its `execution_time` until the
  next instruction of the same resource. Batteries and vehicles get
  `FRBCInstruction`s with an operation mode (`IDLE`, `SELF_CONSUMPTION`,
  `FORCED_CHARGE`, ...) and a factor; home appliances get `DDBCInstruction`s
  (`RUN`, `OFF`, ...).
- `PUT /v1/measurement/value` answers with the whole stored series of the key,
  which grows over time. `PUT /v1/measurement/samples` refuses device keys
  without a channel definition (422). `PUT /v1/measurement/dataframe` takes
  several keys of one moment in one request, answers with `null` and ignores
  keys it does not know. The integration pushes measurements as one data frame
  row in UTC and checks the key against `GET /v1/measurement/keys` in the
  `set_measurement` action.
- The optimizer uses a state of charge only while it is fresh
  (`optimization.measurement_max_age_seconds`, 300 s by default). A value that
  does not change must therefore be sent again before it ages out.
- Provider failures are not reported by any endpoint except the log, and the log
  endpoint only works with file logging. Its `level`, `contains` and time
  filters do not match the lines the server writes (they look for top-level
  keys, the lines are loguru records under `record`), so the integration reads
  the newest 50 lines (`tail=true&limit=50`) and filters them itself: level
  `ERROR`, message `Provider <id> fails on update`, since ten minutes before the
  last run. "Provider failing" is therefore derived from the data: the forecast
  of that kind has no value for the current slot, or the log (when available)
  reports a failing update of the provider. Without file logging the server
  answers 404 and the log is not asked again until the entry is reloaded.
- `PUT /v1/config/revert` answers an unknown backup id with an internal error
  (500). The integration checks the id against `GET /v1/config/backup` first.

## 2. The server's own Home Assistant adapter and this integration

`src/akkudoktoreos/adapter/homeassistant.py` works only when the server runs as
a Home Assistant app (add-on): it uses the Supervisor token and
`http://supervisor/core/api`. Before each run it reads entity states into
configuration values and measurements (pull), after each run it writes states
named `sensor.eos_<device>` and `sensor.eos_<solution key>` (no unique id, so
they cannot be renamed, put on areas or edited in the UI; the documentation
advises wrapping them in template sensors).

This integration works wherever the server runs (app, Docker, another
machine) and creates real entities with unique ids and devices. The two fit
together like this:

- **Results**: the integration's entities replace the `sensor.eos_*` states.
  Users of the integration can leave `device_instruction_entity_ids` and
  `solution_entity_ids` of the adapter empty.
- **Measurements**: both can feed the same measurement keys. The adapter pulls
  right before a run, but only as an app. The integration pushes on every state
  change and again every 60 s, from anywhere. A key should be mapped in one of
  them only; when both are mapped they write the same value twice, which is
  harmless. The options flow shows the mapping of the integration only.
- **Configuration**: the adapter's `config_entity_ids` overwrites a configuration
  value from an entity before every run. The integration's `number`, `select`,
  `switch`, `datetime` and `text` entities write configuration values when the
  user changes them. A path mapped in the adapter would be overwritten again on
  the next run, so a path should not be controlled by both.

## 3. Connection, setup and options

- **Config flow**: one field, the server URL (`http://host:8503`), and whether
  to verify the TLS certificate. The flow calls `GET /v1/health` and accepts the
  server only if it answers `status: alive`. Errors: cannot connect, not an
  energy management server, unknown. The same URL cannot be added twice.
- **Reconfigure**: change the URL of an existing entry, with the same test.
- **Reauthentication** does not apply: the interface has no authentication.
  (Open question 1.)
- **Options**, in a menu:
  - *Updates*: polling interval (10 to 3600 s, default 30 s) and "instant
    updates": when on, the integration registers a webhook and writes its URL to
    `ems/notify_url`. A `notify_url` that points elsewhere is never replaced:
    instant updates then stay off and a repair issue explains how to free it.
    When instant updates are off, on unload (also before a change of the server
    address) and when the entry is removed, the integration reads the setting
    again and clears it only if it is still exactly the URL this entry
    generates. A URL that only contains the webhook path is not ours. Reading
    and writing `notify_url` run under the configuration lock of the entry,
    with the read just before the write; a writer outside Home Assistant can
    still change it in between, since the server has no conditional update.
  - *Measurements*: one entity selector per measurement key the server reports
    (`GET /v1/measurement/keys`). Mapped entities are pushed as measurements.
    Units are converted to the typed channel of the key first
    (`measurement.channels`: power in W or kW, energy in Wh or kWh, temperature
    in °C, presence 0 or 1). A channel of interval energy is sent once per
    reading, so the same energy is not counted twice: a reading starts with a
    change of the state (also one to the same value with `force_update`, as
    `last_changed` tells), not with a change of the attributes alone. It is
    queued with its `last_changed` and sent at that time; the heartbeat and a
    manual run send only queued readings. A failed upload keeps the reading
    queued (at most 96 per key), so the next upload sends it.
    One check (`valid_value`) serves mapped states and `set_measurement`: the
    declared channel first (presence 0 or 1 without unit), the key suffix only
    for keys without a channel. A value that cannot be converted, also one
    that overflows when scaled, is left out with a warning naming its key.
    Keys without a channel are converted by the key's suffix and the entity's
    unit:
    `-soc-factor` from % to a factor, `-w` from kW, energy meter keys
    (`measurement.*_emr_keys`) from Wh or MWh to kWh, `-degc` from °F.
    Unavailable and unknown states, numbers that are not finite, units that
    do not fit the key and charge factors outside 0 to 1 (for example a
    unitless 55) are not sent. A state without unit is taken to be in the unit
    of the key. Entities of the same entry (planned and
    forecast values) cannot be chosen and are never sent, so a plan never comes
    back as a measurement.
- **Runtime data**: `entry.runtime_data` is a typed dataclass holding the client,
  both coordinators and the measurement pusher.
- **Diagnostics** are built from an allowlist: status and version of the
  server, times and counts of plan, solution and forecasts, device counts per
  kind, a few settings that identify nobody (modes, horizon, providers) and
  counts of mapped and sent measurements. Device ids and names, addresses, file
  paths, free-form settings, entity mappings and measured values are left out.

## 4. Data flow

- `WattwerkClient` (`api.py`): small typed async client on Home Assistant's
  aiohttp session. Every operation the integration uses has one method; errors
  become `WattwerkConnectionError` (network, time-out, 5xx) or
  `WattwerkApiError` (problem document with status, title, detail).
- `WattwerkPlanCoordinator`: every polling interval `GET /v1/health`. When the
  last run changed, on the first refresh, after a webhook call, after a run
  started from Home Assistant and at the latest every 15 minutes it also fetches
  plan, solution, optimizer details, thermal plans (only with heat sources) and
  the forecasts (`GET /v1/prediction/dataframe` with the four forecast keys,
  from local midnight until the end of tomorrow or the prediction horizon,
  whichever is later), and the raw series of the PV and load forecasts over the
  same span (`GET /v1/prediction/series` without `processing`) to learn which
  hours the provider delivered.
  A missing plan (no run yet) is not an error. A plan counts only inside its window
  (`valid_from` ≤ now < `valid_until`): outside it "plan valid" is off and the
  mode, next mode, next change and next start sensors are unknown. A thermal
  plan is a lease that counts only from `issued_at` until `valid_until`;
  outside it the target temperature and "heating allowed" are unknown. The
  coordinator writes the states of its entities again at the next start or end
  of such a window (and of a thermal interval), without a poll, so a plan that
  ends between two polls is no longer shown; the timer is replaced with new
  data and cancelled on unload. The `get_plan` and `run_optimization` summary
  follows the same window. When the plan id changes it fires
  the event `wattwerk_plan_updated` and triggers the event entity.
- `WattwerkConfigCoordinator`: `GET /v1/config` every 5 minutes and
  `GET /v1/config/backup`. Every write answers with the whole configuration,
  which replaces the data at once, so all entities show the new value without
  another request. Reads and writes of one entry run one after the other
  under one lock, so a late answer never replaces a newer write; the display
  name reads and writes the whole alias map as one step under that lock.
- Errors: a failing health request makes the plan coordinator fail
  (`UpdateFailed`); entities become unavailable and come back on the next good
  poll. The setup raises `ConfigEntryNotReady` while the server cannot be
  reached, so Home Assistant retries.

## 5. Devices and entities

One device for the system (the server) and one per configured device of the
server, linked to the system device. Device ids come from the configuration
(`devices.batteries`, `electric_vehicles`, `inverters`, `home_appliances`,
`heat_sources`). The device name is the display name from
`eosdash.plan.device_alias` or the device id. Devices added on the server get
their entities on the next configuration refresh; devices removed on the
server can be deleted in the UI.

Unique ids: `<entry id>_<device id>_<key>`; the entry id stands in for a server
id because the server has none.

### System device

| Platform | Entities |
|---|---|
| sensor (16) | last optimization (timestamp), age of last optimization (min), plan created (timestamp), plan valid until (timestamp), costs, revenue, net costs, savings compared with buying all consumption from the grid, losses (kWh), PV forecast (W), load forecast (W), electricity price (per kWh), feed-in tariff (per kWh), plan warnings (count); diagnostic: server version, configuration backups (count) |
| binary_sensor (6) | plan valid; diagnostic: server connected (connectivity), provider failing for PV, load, price, feed-in tariff (problem) |
| select (1) | energy management mode (off, forecasts only, optimization) |
| number (3) | grid import limit (W), grid export limit (W), optimization horizon (h) |
| button (4) | run optimization, update forecasts, save configuration, discard unsaved changes (reload the file) |
| calendar (1) | energy plan |
| event (1) | plan updates |

Amounts (costs, revenue, savings, prices) are labelled EUR (EUR/kWh for prices),
not with the currency of Home Assistant: the server computes in euros and its
price providers deliver euros. There is no conversion.

Forecast sensors show the value of the current slot. The attribute `forecast`
holds the series as a list of `{"start", "end", "value"}` (the form chart
cards such as ApexCharts read with a data generator). PV and load add the
energy of today, of the rest of today and of tomorrow (kWh). Days are the days
of Home Assistant's time zone; the forecasts are fetched from the start of the
local day, and a total the forecast does not cover completely is unknown (a
missing forecast is no zero). Only delivered values count: the data frame of a
server that started during the day fills the hours before its first forecast
with invented values (it refuses `fill_method=none`), while the raw series
holds only what the provider delivered. Its first value to its last (plus one
slot) is the delivered span; values outside it do not count, so "today" stays
unknown until the first local day the provider covered from midnight. Without
the raw series all totals are unknown. Durations are measured in UTC, so the
days of the clock changes have 23 and 25 hours. The energy dashboard gets only
delivered hours as well. Price and feed-in tariff add minimum, maximum and
average. These attributes are excluded from the
recorder. The PV forecast is also given to the energy dashboard through
`energy.py` (`async_get_solar_forecast`, Wh per hour).

### Battery

| Platform | Entities |
|---|---|
| sensor | mode now (enum), mode next (enum), next change (timestamp), planned state of charge (%, the value at the start of the current slot; the series and the value at the start of the last slot as attributes, since the server gives no value at the end of the plan) |
| number | minimum state of charge (%), maximum state of charge (%), maximum charge power (W), maximum discharge power (W), capacity (Wh, configuration) |
| switch | grid charging for a due full charge (configuration) |
| text | display name |

### Electric vehicle

| Platform | Entities |
|---|---|
| sensor | mode now, mode next, next change, planned state of charge |
| number | target state of charge (%) (`min_soc_percentage`, the charge target), maximum state of charge (%), maximum charge power (W) |
| datetime | departure (`min_soc_deadline_datetime`), earliest charge start (`charge_start_datetime`) |
| button | clear departure, clear charge start |
| text | display name |

### Inverter

| Platform | Entities |
|---|---|
| number | maximum power (W), maximum AC charge power (W) |
| sensor | effective maximum power (W, diagnostic) |
| text | display name |

### Home appliance

| Platform | Entities |
|---|---|
| sensor | mode now (enum), next start (timestamp), next change (timestamp) |
| number | energy per run (Wh), run duration (h), runs (count) |
| select | schedule (once, daily), deadline handling (best effort, strict) |
| datetime | earliest start, finish by |
| text | display name |

### Heat source

| Platform | Entities |
|---|---|
| switch | planning enabled |
| number | maximum electric power (W), minimum electric power (W) |
| sensor | target room temperature now (°C, from the thermal plan of its first zone) |
| binary_sensor | heating allowed now |
| text | display name |

Writes go through `PUT /v1/config/{path}`. A rejected value raises a
`HomeAssistantError` with a translated message that carries the server's
detail (for example "Enabled heat sources require at least one zone ID" when a
heat source without zone is switched on). The display name writes the whole
`eosdash/plan/device_alias` map and renames the device in the registry; an
empty name removes the alias.

### Counts

With the recorded test server (one battery, vehicle, inverter, appliance and
heat source each) the integration creates 6 devices and 76 entities: 29
sensors, 7 binary sensors, 18 numbers, 6 buttons, 5 texts, 4 date-times, 3
selects, 2 switches, 1 calendar and 1 event.

### Calendar

The plan maps well to a calendar: each instruction holds from its execution
time until the next instruction of the same device, which is exactly an event
with a start and an end. The calendar shows one event per device and mode
("Battery: Forced charge"), with the factor in the description. It is read-only:
changing the plan means changing the configuration and running again. A
calendar of absences (editable, backed by `/v1/thermal/absences`) would fit too,
but the absence store needs the presence provider, which most installations do
not have; absences are offered as actions instead. (Open question 4.)

## 6. Actions

A run started from Home Assistant (action or button) first sends the mapped
measurements. If that fails it does not start and says why, unless the action
gets `use_stale_measurements: true`; then the server plans with the values it
got last. In the background, current values are sent again with the
heartbeat every minute; an interval energy reading that failed stays queued and
is sent with the next upload, with its own time.

All actions take `config_entry_id` (which server). Actions marked with response
return data (`SupportsResponse.OPTIONAL` or `ONLY`).

| Action | Response | Server call |
|---|---|---|
| `run_optimization` (optional state of charge per device, changed devices, `use_stale_measurements`) | plan | `PUT /v1/measurement/dataframe`, `POST /v1/energy-management/run` |
| `get_plan` | plan, with mode now and next per device | `GET /v1/energy-management/plan` |
| `get_solution` | costs, revenue, losses, series | `GET /v1/energy-management/optimization/solution` |
| `get_forecast` (kind or key, start, end, interval) | series | `GET /v1/prediction/series` |
| `update_forecasts` (force) | – | `POST /v1/prediction/update` |
| `set_measurement` (key, value, time) | key, value, time | `GET /v1/measurement/keys`, `PUT /v1/measurement/dataframe` |
| `get_config_value` (path) | value | `GET /v1/config/{path}` |
| `set_config_value` (path of an existing setting, value) | value | `PUT /v1/config/{path}` |
| `save_config`, `reset_config` | – | `PUT /v1/config/file`, `POST /v1/config/reset` |
| `list_config_backups` | backups | `GET /v1/config/backup` |
| `revert_config` (backup id, newest by default) | restored backup id | `GET /v1/config/backup`, `PUT /v1/config/revert` |
| `report_absence` (start, end, label, zones) | absence | `POST /v1/thermal/absences` |
| `end_absence` | ended absences | `POST /v1/thermal/absences/back` |

`set_config_value` writes only paths that exist in the configuration it has
read. The endpoints `file`, `reset`, `revert` and `backup` under `/v1/config/`
and paths with `.` or `..` segments (which the URL would resolve to another
endpoint) are refused before any request: saving, discarding and restoring
have their own actions.

## 7. Parts of the interface left unused, and why

- Legacy and genetic endpoints (`/optimize`, `/v1/optimize`, `/strompreis`,
  `/gesamtlast*`, `/pvforecast`, `GENETIC*`, PDFs): compatibility for older
  clients; the plan and the solution of the current optimizer cover them.
- Admin (cache, database, restart, shutdown): maintenance of the server, not
  daily use; restart and shutdown from a dashboard are risky. Only the log
  (`GET /v1/logging/log`) is read, for failing providers.
- Profiles, pvlib module and inverter lists, adaptive PV diagnostics, resource
  status, measurement series reads, energy and household reads, battery
  capacity estimation, prediction import and range deletes, measurement
  `samples`, `value`, `series` and `data` writes (the data frame covers
  them), `PUT /v1/config` (whole document): setup and expert work that belongs in EOSdash; the generic
  `set_config_value` action reaches any setting.
- Prediction keys, providers and lists (`GET /v1/prediction/keys`,
  `/providers`, `/list`) and updates of one provider: the four forecast kinds
  have fixed keys; `get_forecast` takes any other key as text.
- Thermal absences `PUT`/`DELETE` by id: needs ids a user does not see; report
  and end cover daily use.

## 8. Open questions for the owner

1. The server has no authentication. Should the integration accept an optional
   token or header for a reverse proxy in front of it? Then reauthentication
   would apply.
2. Savings are computed as "cost of buying all forecast consumption from the
   grid at the forecast price" minus the plan's net costs. The server has no
   baseline of its own. Should it report one (for example a run without
   battery), so the number means "savings from optimizing"?
3. Which configuration values count as "daily life"? The entities above are a
   first choice; everything else is reachable with `set_config_value`.
4. Absences as a calendar once the presence provider is common?
5. A "vehicle plugged in" switch would need the server to store plug-in state;
   today it is only a parameter of a run request.
