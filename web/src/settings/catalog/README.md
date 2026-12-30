# Format of the settings catalog

One JSON file per area. An object, key = configuration path with `/`,
`*` for the id of a map entry and for a list index (`devices/batteries/*/min_soc_percentage`). Every leaf setting that
can be written, and every group (object, list, map) that gets a heading. Read-only (`readOnly`) fields: only
`{"internal": true}`.

```json
{
  "devices/batteries/*/min_soc_percentage": {
    "label": { "en": "Keep at least", "de": "Mindestladung" },
    "help": { "en": "...", "de": "..." },
    "level": "basic",
    "input": "percent",
    "options": { "VALUE": { "label": { "en": "", "de": "" }, "help": { "en": "", "de": "" } } },
    "default": 0,
    "recommended": {
      "value": 10,
      "when": null,
      "why": { "en": "...", "de": "..." },
      "source": "file:line or URL",
      "sure": "high"
    },
    "pitfall": { "en": "...", "de": "..." }
  }
}
```

- `label`: natural language, 1 to 5 words, no internal, camel or Pascal case name, no unit (the control shows it).
  Brand names keep their own spelling (Tibber, Open-Meteo, Bright Sky, SMARD, Solcast, Forecast.Solar, Victron VRM).
- `help`: 1 or 2 short sentences for somebody who knows their house but not EOS: what it changes for them, and when to
  touch it. No other setting by its internal name. Explain an unavoidable technical term. German with "du", as in
  `web/src/settings/messages.ts`. Say the same in both languages; write each as a native speaker would, do not translate
  word by word. No em dashes.
- `level`: `basic` (most homes have to look at it), `advanced` (useful for some homes), `expert` (only with a reason).
- `input`: the control that fits: `switch`, `select`, `multiselect`, `text`, `secret`, `number`, `percent`, `power`
  (W, shown as kW), `energy` (Wh, shown as kWh), `price`, `duration` (say the stored unit: `duration:s`, `duration:min`,
  `duration:h`, `duration:days`), `temperature`, `time`, `date`, `datetime`, `weekdays`, `timewindows`, `peakpower`, `compass`, `tilt`,
  `entity` (Home Assistant), `measurement` (key), `meters` and `meterkeys` (meters and their keys), `sensors` (sensor of
  each measured value), `channels`, `own` (sensors Wattwerk creates), `sent` (what goes to MQTT, everything or a choice), `linked` (settings Home Assistant decides), `device`, `zone`, `profile`, `file`, `url`, `map`, `list`, `curve`, `ranking`, `json`.
  Special ones: `select:zones` (every time zone), `select:text` (the named values, or any other text), `percent:share` (stored as 0 to 1), `levels` (a list of shares, one chip each), `sections` (power in
  sections of equal length), `horizon` (shade by direction), `weights` (numbers by name, named in the `options` of
  `*`), `union` (one of several kinds, each with its own settings), `import` and `import:file` (own values as text or
  file), `lines` (one value for each line of a chart), `color`, `fanlevel` (one of the fan speeds beside it), `run`
  (number of a run, stored from 0). `timewindows`, `curve`, `horizon`, `sections`, `levels` and `weights` edit
  everything below them.
- `unit`: the unit of a `number`, such as `min`, `°` or `m²`. Leave it out for counts and ratios.
- `options`: every value of an enum, and the known values of a string that takes only certain values (find them in the
  code). Name and explain each.
- `default`: what the code uses when nothing is set.
- `recommended`: the value that fits most homes best, only with a reason from the code, docs, tests or a cited source.
  `value: null` with `when` for a rule ("twice the planning interval"). If the default is best, say so: `value` = default.
  Where it depends on the home and nothing supports a number, leave `recommended` out and say in `help` where the user
  finds the value (data sheet, bill). `sure`: `high` (code or docs say it), `medium`, `low`. Never invent a number.
- `pitfall`: only for a known mistake. Leave out otherwise.
- `pitfallFor`: `empty` if the pitfall is only about a missing value, `default` if it is also about the default value. The
  page then hides the warning as soon as the setting has another value. The help beside the name keeps it.
  Leave it out for a map or a list where single entries can still be missing.
- `needed`: `true` for a setting without which the feature around it cannot work and that nothing fills in. The page
  marks it and the overview counts it as missing.
- `fixed`: `true` for a setting of which the server takes only the default. The page shows it but does not change it.
