**Wattwerk follows EOS.** The Rust server Wattwerk behaves like the Python server of this version,
with the changes described in the other entries. It adds two fields to its own `GET /v1/runtime`:
`settings_saved` tells whether the configuration file holds the settings in effect,
`settings_pending` whether a change of the settings is still under way.
