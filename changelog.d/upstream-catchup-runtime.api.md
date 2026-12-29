**State of the settings in Wattwerk.** `GET /v1/runtime` has three new fields: `settings_saved` tells
whether the configuration file holds the settings in effect, `settings_pending` whether a change of
the settings is still under way, and `settings_autosave` whether the automatic save will write them.
