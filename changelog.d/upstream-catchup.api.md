**Wattwerk follows EOS.** The Rust server Wattwerk behaves like the Python server of this version,
with the changes described in the other entries. It adds three fields to its own `GET /v1/runtime`:
`settings_saved` tells whether the configuration file holds the settings in effect,
`settings_pending` whether a change of the settings is still under way, and `settings_autosave`
whether the automatic save will write them. Answers with the whole configuration carry the header
`X-Wattwerk-Settings`. A client that sends it back with a change or a save gets 412 if somebody
else changed the settings meanwhile.
