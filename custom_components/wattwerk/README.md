# Wattwerk for Home Assistant

Wattwerk connects Home Assistant to an energy management server of
[Akkudoktor-EOS](https://github.com/Akkudoktor-EOS/EOS). It shows the plan, the
forecasts and the costs as entities, lets you change the daily settings from
Home Assistant and gives automations actions to run an optimization, read the
plan and send measurements.

Wattwerk is a working name. The integration lives in the repository
[ENK0DED/EOS](https://github.com/ENK0DED/EOS); report problems with it there.

The energy management server, its optimizer and its interface are the work of
the [Akkudoktor-EOS](https://github.com/Akkudoktor-EOS/EOS) project and its
authors, published under the Apache License 2.0 (see `LICENSE` and `NOTICE` at
the root of the repository).

## What you need

- Home Assistant 2026.10 or newer.
- A running EOS server (the Python server of Akkudoktor-EOS, or a server with
  the same interface) that Home Assistant can reach, for example
  `http://192.168.1.20:8503`. It can run as a Home Assistant app (add-on), in
  Docker or on another machine.

## Connect the local app

Install and start the [Wattwerk app](../../rust/packaging/README.md). Extract
`wattwerk-integration-*.tar.gz` into the Home Assistant configuration directory
so that `custom_components/wattwerk/manifest.json` exists. Restart Core,
then choose **Settings → Devices & services → Add integration → Wattwerk**.
Use `http://local-wattwerk:8503` for the local app. Core can reach it without
a published port. Ingress URLs only work in the signed-in browser.

For upgrades, back up the existing integration folder outside
`custom_components`, replace the folder with the new one and restart Core.
The entry and entity IDs are stored separately by Home Assistant.

## Installation through HACS

These steps require a published version of the repository containing Wattwerk.
Use the archive above for a local development build.

1. In Home Assistant, open **HACS**.
2. Open the menu (⋮, top right) and choose **Custom repositories**.
3. Enter `https://github.com/ENK0DED/EOS` as the repository and choose
   **Integration** as the type. Select **Add**.
4. Search for **Wattwerk** in HACS, open it and select **Download**.
5. Restart Home Assistant.
6. Go to **Settings → Devices & services → Add integration** and choose
   **Wattwerk**. Enter the address of the server.

To install by hand, copy the folder `custom_components/wattwerk` into the
`custom_components` folder of your Home Assistant configuration and restart.

## What you get

- A device for the server and one device for each battery, electric vehicle,
  inverter, home appliance and heat source configured on the server.
- Sensors for the plan (mode now, next mode, time of the next change, planned
  state of charge), the forecasts (solar power, consumption, electricity price,
  feed-in tariff, each with the whole series as the attribute `forecast` for
  chart cards), planned costs, revenue and savings, and the time of the last
  optimization. Costs and prices are in euros (EUR), whatever currency Home
  Assistant uses: the server computes in euros and its price providers deliver
  euros. Wattwerk does not convert them.
- A plan valid sensor that turns off when the plan expires, and problem sensors
  that turn on when a forecast provider fails.
- Numbers, selects, switches, date-times and texts for settings such as the
  minimum state of charge of a battery, the departure time and charge target of
  a vehicle, the finish time of an appliance, the grid limits and the energy
  management mode. Changes are written to the server at once. Use the button
  **Save configuration** to keep them after a restart of the server.
- Buttons to run an optimization and to update the forecasts.
- A calendar with the plan, and an event entity that fires on every new plan
  (also as the event `wattwerk_plan_updated`).
- The solar forecast for the energy dashboard: choose Wattwerk as the forecast
  of your solar panels in the energy settings.

## Options

Open **Configure** on the integration:

- **Updates**: how often the server is asked for news, and **instant updates**.
  With instant updates on, the server calls Home Assistant after every
  optimization, so the new plan arrives at once. Home Assistant must have a
  URL that the server can reach (Settings → System → Network).
- **Measurements**: choose an entity for each value the server can use, for
  example the state of charge of the battery or the power of the vehicle
  charger. Home Assistant sends these values to the server when they change and
  once a minute. Units such as %, kW and kWh are converted. A value that cannot
  be converted (a wrong unit, a presence other than 0 or 1, a state of charge
  outside 0 to 100 %) is left out with a warning in the log; the other values
  are still sent.
  A key of interval energy (the energy of one interval) is sent once per
  reading, at the time the entity reported it, and not every minute. A reading
  whose upload failed waits and is sent with the next upload, at the latest a
  minute later, still with its own time. Up to 96 readings per key wait while
  the server cannot be reached; older ones are dropped.

If the server runs as the Akkudoktor-EOS app, its own Home Assistant adapter can
read entities too. Map each value in one place only.

With mappings configured, the **Pending measurements** diagnostic sensor
shows pending uploads. Its attributes include dropped readings, failing
uploads, unusable bindings and the last successful send since setup.
The `sender_conflicts` attribute counts keys also collected by the server’s
Home Assistant adapter. The integration checks on each configuration
refresh and logs a warning when a conflict appears.
Polling continues if a plan notification is missed. A successful dispatch
only reports completion of the adapter call. Check the device state
separately.

## Actions

All actions take the server (`config_entry_id`). Those marked with a response
return data that automations and scripts can use.
`set_config_value`, `save_config`, `reset_config`, `revert_config` and
`set_measurement` change or discard data on the server: a user who calls them
must be an administrator. An automation may call them. A script runs with the
rights of the user who starts it: started by an administrator or by an
automation it may call them, started by another user (for example from a
dashboard button) the call is refused.

| Action | What it does | Response |
|---|---|---|
| `wattwerk.run_optimization` | Runs the optimization now, optionally with states of charge | plan and a summary per device |
| `wattwerk.get_plan` | Reads the current plan | plan and a summary per device |
| `wattwerk.get_solution` | Reads costs, revenue, losses and the planned series | totals and solution |
| `wattwerk.get_forecast` | Reads a forecast series | list of values |
| `wattwerk.update_forecasts` | Updates all forecasts | – |
| `wattwerk.set_measurement` | Sends one measured value | the value sent |
| `wattwerk.get_config_value` | Reads a setting by path | the value |
| `wattwerk.set_config_value` | Changes a setting by path | the new value |
| `wattwerk.save_config` | Saves the settings to the file of the server | – |
| `wattwerk.reset_config` | Discards unsaved changes | – |
| `wattwerk.list_config_backups` | Lists the backups of the settings | backups |
| `wattwerk.revert_config` | Restores a backup, the newest by default | id of the backup |
| `wattwerk.report_absence` | Reports that nobody is home, for the heat planning | the absence |
| `wattwerk.end_absence` | Reports that you are back | the ended absences |

Example: run the optimization when the car is plugged in and send its state of
charge.

```yaml
action: wattwerk.run_optimization
data:
  config_entry_id: 01J...
  soc:
    ev1: "{{ states('sensor.car_state_of_charge') | float }}"
response_variable: result
```

## Removing

Remove the integration under **Settings → Devices & services**. If instant
updates were on, Wattwerk clears the address it gave the server.

The design of the integration is described in `DESIGN.md`.
