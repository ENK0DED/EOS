**Wattwerk follows EOS.** The Rust server Wattwerk has the changes of this version that the other
entries describe. Its REST API, settings and plans match those of the Python server for the same
inputs. It keeps its own limits and dashboard, and SQLite as its only database. While a plan is made or
a forecast is fetched, most changes and some reads wait until that is done.
