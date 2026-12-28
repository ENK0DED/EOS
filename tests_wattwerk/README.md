# Tests of the Wattwerk integration

The tests run Home Assistant with
[pytest-homeassistant-custom-component](https://github.com/MatthewFlamm/pytest-homeassistant-custom-component)
and mock the energy management server at the HTTP level with answers recorded
from the Python server of Akkudoktor-EOS (`fixtures/`). They need their own
environment, separate from the environment of the server.

## Run

```bash
uv venv --python 3.14 /var/tmp/wattwerk-venv
uv pip install --python /var/tmp/wattwerk-venv/bin/python \
    pytest-homeassistant-custom-component pytest-cov mypy
# Home Assistant pins packages that its own metadata leaves open.
uv pip install --python /var/tmp/wattwerk-venv/bin/python habluetooth \
    -c /var/tmp/wattwerk-venv/lib/python3.14/site-packages/homeassistant/package_constraints.txt
/var/tmp/wattwerk-venv/bin/python -m pytest tests_wattwerk -q
```

Run the commands from the root of the repository. The empty mypy configuration
argument skips the EOS server plugins in the root project file. The integration
has its own dependencies.

```bash
uvx ruff@0.16.3 check custom_components tests_wattwerk
uvx ruff@0.16.3 format --check custom_components tests_wattwerk
/var/tmp/wattwerk-venv/bin/mypy --config-file= custom_components/wattwerk
```

## Record the answers again

`record_fixtures.py` starts nothing itself. Start the Python server on a free
port with an empty data folder and the configuration `server_config.json` (one
battery, vehicle, inverter and appliance; fixed prices and imported forecasts,
so the server asks no outside service; file logging on from the start, which
the log recording needs). In fish:

```fish
set dir (mktemp -d)
cp tests_wattwerk/server_config.json $dir/EOS.config.json
env EOS_DIR=$dir EOS_CONFIG_DIR=$dir EOS_GENERAL__DATA_FOLDER_PATH=$dir/data \
    UV_PROJECT_ENVIRONMENT=$HOME/.cache/eos-venv \
    uv run --frozen --no-sync python -m akkudoktoreos.server.eos \
    --host 127.0.0.1 --port 18503 --startup_eosdash false &
python3 tests_wattwerk/record_fixtures.py http://127.0.0.1:18503
kill %1
```

Add a folder as second argument to record into it instead of `fixtures/`.
The answers of a server that has never optimized (`health_never_run`,
`plan_none`, `solution_none`) come from a second server started with
`ems.mode` set to `DISABLED`:
`python3 tests_wattwerk/record_fixtures.py --never-run <url> [<folder>]`.

The script adds a heat source and a display name and breaks the price provider
for one recording; the price settings are restored even if a recording fails. It replaces local paths in the
answers with neutral ones. Check the changed files for anything private before
you commit them. The thermal plan in `conftest.py` is synthetic, because the
recorded server has no thermal zone.

## Test against Wattwerk

Set `WATTWERK_TEST_BINARY` to an absolute path to the native executable before
running pytest. The acceptance test builds an isolated configuration from
`server_config.json`, starts a temporary server on loopback and runs the
integration through Home Assistant Core. It exercises all 14 actions including
measurements, forecasts, optimization, backups, restore and absence reporting.
It checks an entity after reload, unloads the integration and stops the server.
The separate `native_server` acceptance cases use a bounded startup check
and the actual clock shared with the external process. They run only with
the explicit executable setting. Ordinary unit tests use the frozen clock
and recorded responses. Neither mode contacts household devices.

```fish
set -gx UV_PROJECT_ENVIRONMENT /var/tmp/wattwerk-venv
env WATTWERK_TEST_BINARY="$PWD/rust/target/release/wattwerk" \
    "$UV_PROJECT_ENVIRONMENT/bin/python" -m pytest -q tests_wattwerk
```
