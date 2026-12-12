"""Record the answers of a running EOS server as test fixtures of the Wattwerk integration.

Start the server with its own empty data folder and ``server_config.json``, a
configuration that makes no requests to outside services (fixed prices, imported PV
and load forecasts), see ``README.md`` in this folder. Then run::

    python tests_wattwerk/record_fixtures.py http://127.0.0.1:18503 [<folder>]
    python tests_wattwerk/record_fixtures.py --never-run http://127.0.0.1:18504 [<folder>]

The answers go to ``fixtures/`` or the given folder.

The script changes the configuration of that server (it adds a heat source, writes
values, breaks the price provider for one recording and restores it). Never point it
at a server in use.
"""

from __future__ import annotations

import json
from pathlib import Path
import re
import sys
import time
from typing import Any
import urllib.error
import urllib.parse
import urllib.request

FIXTURES = Path(__file__).parent / "fixtures"
#: Local paths in answers (the data folder) and their replacement. Source paths in
#: tracebacks are replaced as well.
LOCAL_PATHS: dict[str, str] = {}
FORECAST_KEYS = [
    "pvforecast_ac_power",
    "loadforecast_power_w",
    "elecprice_marketprice_kwh",
    "feed_in_tariff_kwh",
]


def call(
    base: str, method: str, path: str, body: Any = None, *, send: bool = False
) -> tuple[int, Any]:
    """Send one request and return status and decoded answer."""
    data = json.dumps(body).encode() if send or body is not None else None
    request = urllib.request.Request(  # noqa: S310 - local test server
        base + path,
        data=data,
        method=method,
        headers={"Content-Type": "application/json"} if data is not None else {},
    )
    try:
        with urllib.request.urlopen(request, timeout=600) as response:  # noqa: S310
            text = response.read().decode()
            status = response.status
    except urllib.error.HTTPError as err:
        text = err.read().decode()
        status = err.code
    return status, json.loads(text) if text else None


def save(name: str, status: int, answer: Any) -> Any:
    """Store one answer as ``<name>.json`` with its status.

    Local paths of the recording machine are replaced by neutral ones.
    """
    text = json.dumps({"status": status, "body": answer}, indent=1, sort_keys=True) + "\n"
    for local, neutral in LOCAL_PATHS.items():
        text = text.replace(local, neutral)
    text = re.sub(r"/[^\s\"']*?/src/akkudoktoreos", "/opt/eos/src/akkudoktoreos", text)
    (FIXTURES / f"{name}.json").write_text(text)
    print(f"{name}: {status}")
    return answer


def main(base: str) -> None:
    """Record all fixtures."""
    FIXTURES.mkdir(parents=True, exist_ok=True)
    data_folder = call(base, "GET", "/v1/config/general/config_folder_path")[1]
    LOCAL_PATHS[data_folder] = "/data"
    # A heat source (disabled: enabling needs thermal zones) and a display name.
    call(
        base,
        "PUT",
        "/v1/config",
        {
            "devices": {
                "heat_sources": {
                    "heater1": {
                        "device_id": "heater1",
                        "kind": "electric_room",
                        "enabled": False,
                        "max_electric_power_w": 2000,
                    }
                }
            },
            "eosdash": {"plan": {"device_alias": {"battery1": "House battery"}}},
        },
    )
    now = time.strftime("%Y-%m-%dT%H:%M:%S+00:00", time.gmtime())
    call(
        base,
        "PUT",
        "/v1/measurement/dataframe",
        {
            "data": {now: {"battery1-soc-factor": 0.55, "ev1-soc-factor": 0.3}},
            "dtypes": {},
            "tz": "UTC",
            "datetime_columns": [],
        },
    )
    save("run", *call(base, "POST", "/v1/energy-management/run", {}))
    save("health", *call(base, "GET", "/v1/health"))
    save("config", *call(base, "GET", "/v1/config"))
    save("config_backups", *call(base, "GET", "/v1/config/backup"))
    save("plan", *call(base, "GET", "/v1/energy-management/plan"))
    save("solution", *call(base, "GET", "/v1/energy-management/optimization/solution"))
    save(
        "optimizer_details",
        *call(base, "GET", "/v1/energy-management/optimization/solution/OHMRAKEL42"),
    )
    save("thermal_plan", *call(base, "GET", "/v1/energy-management/thermal-plan"))
    query = urllib.parse.urlencode([("keys", key) for key in FORECAST_KEYS])
    save("prediction_dataframe", *call(base, "GET", f"/v1/prediction/dataframe?{query}"))
    save(
        "prediction_series_pv",
        *call(base, "GET", "/v1/prediction/series?key=pvforecast_ac_power&interval=1%20hour"),
    )
    save(
        "prediction_series_load_2h",
        *call(
            base,
            "GET",
            "/v1/prediction/series?key=loadforecast_power_w&interval=2%20hours"
            "&processing=resampled",
        ),
    )
    save("prediction_series_unknown", *call(base, "GET", "/v1/prediction/series?key=nope"))
    save("measurement_keys", *call(base, "GET", "/v1/measurement/keys"))
    save(
        "config_value_min_soc",
        *call(base, "GET", "/v1/config/devices/batteries/battery1/min_soc_percentage"),
    )
    save("config_value_unknown", *call(base, "GET", "/v1/config/devices/batteries/nope"))
    save(
        "config_put_min_soc",
        *call(base, "PUT", "/v1/config/devices/batteries/battery1/min_soc_percentage", 20),
    )
    save(
        "config_put_invalid",
        *call(base, "PUT", "/v1/config/devices/batteries/battery1/min_soc_percentage", 150),
    )
    save(
        "config_put_heat_source_enable",
        *call(base, "PUT", "/v1/config/devices/heat_sources/heater1/enabled", True),
    )
    save(
        "run_unknown_device",
        *call(base, "POST", "/v1/energy-management/run", {"changed_devices": ["nope"]}),
    )
    save("absences", *call(base, "GET", "/v1/thermal/absences"))
    save("absence_post", *call(base, "POST", "/v1/thermal/absences", {"label": "Holiday"}))
    save("absence_end", *call(base, "POST", "/v1/thermal/absences/back"))
    save(
        "measurement_put",
        *call(
            base,
            "PUT",
            "/v1/measurement/dataframe",
            {
                "data": {now: {"battery1-soc-factor": 0.56}},
                "dtypes": {},
                "tz": "UTC",
                "datetime_columns": [],
            },
        ),
    )
    save("config_save", *call(base, "PUT", "/v1/config/file"))
    save("config_reset", *call(base, "POST", "/v1/config/reset"))
    backups = call(base, "GET", "/v1/config/backup")[1]
    save("config_revert", *call(base, "PUT", "/v1/config/revert?backup_id=" + max(backups)))
    save("config_revert_unknown", *call(base, "PUT", "/v1/config/revert?backup_id=nope"))
    save("prediction_update", *call(base, "POST", "/v1/prediction/update"))

    # A failing price provider: broken import data. The price settings are restored
    # even when a recording fails.
    _, config = call(base, "GET", "/v1/config")
    price = config["elecprice"]
    call(
        base,
        "PUT",
        "/v1/config/elecprice",
        {"provider": "ElecPriceImport", "elecpriceimport": {"import_json": "{broken"}},
    )
    try:
        save(
            "prediction_update_failing",
            *call(base, "POST", "/v1/prediction/update?force_update=true"),
        )
        save(
            "prediction_dataframe_price_failing",
            *call(base, "GET", f"/v1/prediction/dataframe?{query}"),
        )
        record_log(base)
    finally:
        call(
            base,
            "PUT",
            "/v1/config/elecprice",
            {"provider": price["provider"], "elecpricefixed": price["elecpricefixed"]},
        )


def record_log(base: str) -> None:
    """Record the tail of the server log with the failing price provider.

    The filters of the log endpoint do not match the serialized log lines of the
    server, so the integration reads the tail of the log and filters it itself. The log
    exists only when file logging was on when the server started
    (``logging.file_level`` in ``server_config.json``).

    Raises:
        SystemExit: The server has no log file.
    """
    status, log = call(base, "GET", "/v1/logging/log?tail=true&limit=50")
    if status != 200 or not isinstance(log, list):
        raise SystemExit(
            f"The log cannot be read ({status}): start the server with file logging on."
        )
    for entry in log:
        # Tracebacks make the recording large; they are not read by the integration.
        entry["text"] = entry["text"].split("\n", 1)[0]
        entry["record"]["message"] = entry["record"]["message"].split("\n", 1)[0]
        entry["record"]["exception"] = None
        entry["record"]["template"] = entry["record"].get("template", "").split("\n", 1)[0]
        entry["record"]["file"]["path"] = entry["record"]["file"]["name"]
    save("log_provider_failing", status, log)


def main_never_run(base: str) -> None:
    """Record the answers of a server that has never optimized.

    Start it with ``ems.mode`` ``DISABLED``. Its health reports the current time as the
    last run, a moving value, while it has no plan.
    """
    FIXTURES.mkdir(parents=True, exist_ok=True)
    save("health_never_run", *call(base, "GET", "/v1/health"))
    save("plan_none", *call(base, "GET", "/v1/energy-management/plan"))
    save("solution_none", *call(base, "GET", "/v1/energy-management/optimization/solution"))


if __name__ == "__main__":
    arguments = [argument for argument in sys.argv[1:] if argument != "--never-run"]
    if len(arguments) > 1:
        FIXTURES = Path(arguments[1])
    if "--never-run" in sys.argv:
        main_never_run(arguments[0].rstrip("/"))
    else:
        main(arguments[0].rstrip("/"))
