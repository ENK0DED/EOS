"""The scenarios of the REST golden cases, by group (``parity.rest.format.GROUPS``).

Inputs that come from the project's test data (``tests/testdata``) are read from the
checkout of the reference (``parity.reference.source_checkout``), so they are those of the
reference commit.
"""

from __future__ import annotations

import functools
import gzip
import json
import math
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

from parity.rest import format as fmt
from parity.rest import harness, newendpoints
from parity.rest.harness import Fixture
from parity.rest.scenario import BUNDLED_PROFILES, NEW_PID, PID, Scenario, Step

# Times of the default instant (``scenario.NOW``: 2026-09-16 10:20:30.123456 in Berlin).
TODAY = "2026-09-16"
START = "2026-09-16T00:00:00+02:00"
END = "2026-09-17T00:00:00+02:00"

# The provider URLs of the legacy endpoints (``elecpriceakkudoktor``, ``pvforecastakkudoktor``).
AKKUDOKTOR_PRICES = "https://api.akkudoktor.net/prices"
AKKUDOKTOR_FORECAST = "https://api.akkudoktor.net/forecast"
# The weather of the local backend, the default of ``PVForecastAkkudoktor``.
OPEN_METEO_FORECAST = "https://api.open-meteo.com/v1/forecast"
NO_AKKUDOKTOR = (
    Fixture("GET", AKKUDOKTOR_PRICES, error="connection"),
    Fixture("GET", AKKUDOKTOR_FORECAST, error="connection"),
)


# The set-up variable of the test-only control routes (``harness.ENV_CONTROL``).
CONTROL = ((harness.ENV_CONTROL, "1"),)
STEP = harness.CONTROL_PREFIX + "/step"
CLOCK = harness.CONTROL_PREFIX + "/clock"


def _clock(label: str, now: str) -> Step:
    """Move the frozen clock of the server (``harness.CONTROL_PREFIX``)."""
    return Step(label, "PUT", CLOCK, json={"now": now})


@functools.cache
def testdata(name: str) -> Any:
    """A JSON file of ``tests/testdata`` of the reference checkout."""
    from parity import reference

    path = reference.source_checkout() / "tests" / "testdata" / name
    return json.loads(path.read_text(encoding="utf-8"))


@functools.cache
def packaged(relative: str) -> Any:
    """A JSON data file of the package ``akkudoktoreos`` (``src/akkudoktoreos/data``)."""
    import akkudoktoreos

    return json.loads((Path(akkudoktoreos.__file__).parent / "data" / relative).read_text("utf-8"))


def _open_meteo(today: str) -> Fixture:
    """Quarter-hourly Open-Meteo weather from two days before ``today`` to three days after."""
    first = datetime.fromisoformat(today).replace(tzinfo=timezone.utc) - timedelta(days=2)
    times = [first + timedelta(minutes=15 * i) for i in range(6 * 96)]
    # Daylight from 7 to 17 o'clock UTC, brighter from day to day.
    sun = [
        max(0.0, math.sin((time.hour + time.minute / 60 - 7) / 10 * math.pi))
        if 7 <= time.hour < 17
        else 0.0
        for time in times
    ]
    share = [0.5 + 0.1 * (i // 96) for i in range(len(times))]
    columns = {
        "temperature_2m": [round(6 + 8 * s, 1) for s in sun],
        "relative_humidity_2m": [round(90 - 30 * s) for s in sun],
        "wind_speed_10m": [round(2 + 3 * s, 2) for s in sun],
        "shortwave_radiation": [round(400 * s * c, 1) for s, c in zip(sun, share)],
        "diffuse_radiation": [round(120 * s, 1) for s in sun],
        "direct_normal_irradiance": [round(600 * s * (c - 0.3), 1) for s, c in zip(sun, share)],
    }
    answer = {
        "latitude": 52.52,
        "longitude": 13.41,
        "elevation": 38.0,
        "timezone": "GMT",
        "minutely_15": {"time": [f"{time:%Y-%m-%dT%H:%M}" for time in times], **columns},
    }
    return Fixture("GET", OPEN_METEO_FORECAST, body=json.dumps(answer).encode("utf-8"))


def _get(label: str, target: str, **kwargs: Any) -> Step:
    return Step(label, "GET", target, **kwargs)


def _docs() -> Scenario:
    return Scenario(
        "a/docs",
        "The OpenAPI document byte for byte, the documentation pages, the redirects of the "
        "root and of EOSdash paths, an unknown path (also from an untrusted host), a "
        "trailing slash, wrong methods (caught by the catch-all routes or answered 405), HEAD "
        "of the documentation routes, an unknown optimization algorithm, and the test-only "
        "control routes on a server without their variable.",
        (
            _get("openapi", "/openapi.json"),
            _get("docs", "/docs"),
            _get("redoc", "/redoc"),
            _get("oauth2 redirect", "/docs/oauth2-redirect"),
            _get("site map", "/site-map"),
            _get("root", "/"),
            _get("eosdash", "/eosdash"),
            _get("eosdash page", "/eosdash/configuration?tab=general"),
            _get("eosdash encoded traversal", "/eosdash/%2E%2E/%2E%2E/secret"),
            _get("eosdash scheme", "/eosdash//evil.example/x"),
            Step("control without its variable", "POST", STEP),
            Step(
                "clock without its variable",
                "PUT",
                CLOCK,
                json={"now": "2026-09-17T00:00:00+00:00"},
            ),
            _get("unknown path", "/nope"),
            _get("unknown path from untrusted host", "/nope", headers=(("host", "evil.example"),)),
            _get("unknown v1 path", "/v1/nope"),
            _get("trailing slash", "/v1/health/"),
            Step("post on a get route", "POST", "/v1/health"),
            Step("put on a get route", "PUT", "/v1/health"),
            Step("delete on a get route", "DELETE", "/v1/config"),
            Step("patch", "PATCH", "/v1/health"),
            Step("head", "HEAD", "/v1/health"),
            Step("options", "OPTIONS", "/v1/health"),
            Step("head of the catch-all", "HEAD", "/nope"),
            Step("head of openapi", "HEAD", "/openapi.json"),
            Step("head of docs", "HEAD", "/docs"),
            Step("head of redoc", "HEAD", "/redoc"),
            Step("head of oauth2 redirect", "HEAD", "/docs/oauth2-redirect"),
            _get(
                "openapi with accept-encoding gzip",
                "/openapi.json",
                headers=(("accept-encoding", "gzip"),),
            ),
            _get("unknown algorithm", "/v1/energy-management/optimization/solution/genetic"),
            _get(
                "unknown algorithm in capitals", "/v1/energy-management/optimization/solution/NOPE"
            ),
            _get("unknown algorithm with slash", "/v1/energy-management/optimization/solution/X/"),
        ),
        watch=(),
    )


def _group_a() -> list[Scenario]:
    absence = {"start": "2026-09-16T12:00:00+02:00", "end": "2026-09-16T18:00:00+02:00"}
    lfp = packaged("profile/battery/generic-lfp.json")
    hourly = testdata("genetic0/optimize_input_1.json")
    status = {
        "type": "PowerMeasurement",
        "measurement_timestamp": "2026-09-16T10:00:00+02:00",
        "values": [{"commodity_quantity": "ELECTRIC.POWER.L1", "value": 1200.0}],
    }
    series = {"data": {"2026-09-16T08:00:00+00:00": 1.0}, "dtype": "float64", "tz": "UTC"}
    frame = {"data": {"2026-09-16T08:00:00+00:00": {"x": 1.0}}, "dtypes": {}, "tz": "UTC"}
    window = f"start={START}&end={END}".replace("+", "%2B")
    unicode_id = "Gr%C3%BC%C3%9Fe%20%E2%98%80"
    return [
        _docs(),
        Scenario(
            "a/health",
            "GET /v1/health on a fresh server with the default configuration.",
            (_get("health", "/v1/health", exclude=(PID,)),),
        ),
        Scenario(
            "a/admin",
            "The cache and database operations of the admin API on a fresh server.",
            (
                _get("cache", "/v1/admin/cache"),
                Step("cache clear", "POST", "/v1/admin/cache/clear"),
                Step("cache clear expired", "POST", "/v1/admin/cache/clear-expired"),
                Step("cache save", "POST", "/v1/admin/cache/save"),
                Step("cache load", "POST", "/v1/admin/cache/load"),
                _get("database stats", "/v1/admin/database/stats"),
                Step("database save", "POST", "/v1/admin/database/save"),
                Step("database vacuum", "POST", "/v1/admin/database/vacuum"),
            ),
        ),
        Scenario(
            "a/admin_restart",
            "POST /v1/admin/server/restart: the answer; the server ends afterwards. The new "
            "process is not started in the recording.",
            (
                Step(
                    "restart",
                    "POST",
                    "/v1/admin/server/restart",
                    exclude=(NEW_PID,),
                    ends_server=True,
                ),
            ),
        ),
        Scenario(
            "a/admin_shutdown",
            "POST /v1/admin/server/shutdown: the answer; the server ends afterwards.",
            (
                Step(
                    "shutdown",
                    "POST",
                    "/v1/admin/server/shutdown",
                    exclude=(PID,),
                    ends_server=True,
                ),
            ),
        ),
        Scenario(
            "a/config",
            "Every configuration operation once: read, read a value, write a value, write "
            "settings, save the file, list backups, reset, revert to a backup id that does not "
            "exist (the save makes no backup with that id: 404).",
            (
                _get("config", "/v1/config"),
                _get("backups", "/v1/config/backup"),
                _get("value", "/v1/config/general/latitude"),
                Step("put value", "PUT", "/v1/config/general/latitude", json=48.1),
                Step("put settings", "PUT", "/v1/config", json={"general": {"longitude": 11.6}}),
                Step("save file", "PUT", "/v1/config/file"),
                _get("backups after save", "/v1/config/backup"),
                Step("reset", "POST", "/v1/config/reset"),
                Step("revert", "PUT", "/v1/config/revert?backup_id=20260916082030"),
            ),
        ),
        Scenario(
            "a/logging",
            "GET /v1/logging/log without a log file (file logging is off by default).",
            (_get("log", "/v1/logging/log"),),
        ),
        Scenario(
            "a/logging_file",
            "GET /v1/logging/log on a log file of the case (file logging stays off, so the "
            "server does not write to it): every filter once, a time without UTC offset (local "
            "time at the site), a bad time.",
            (
                _get("log", "/v1/logging/log"),
                _get("limit", "/v1/logging/log?limit=2"),
                _get("level", "/v1/logging/log?level=warning"),
                _get("contains", "/v1/logging/log?contains=BATTERY"),
                _get("contains no regular expression", "/v1/logging/log?contains=%5Eplan%20%5Cd"),
                _get(
                    "time window",
                    "/v1/logging/log?from_time=2026-09-16T08:00:30Z&to_time=2026-09-16T08:10:00Z",
                ),
                _get(
                    "time window at the site",
                    "/v1/logging/log?from_time=2026-09-16T10:00:30&to_time=2026-09-16T10:10:00",
                ),
                _get("tail", "/v1/logging/log?tail=true&limit=2"),
                _get("tail with filters", "/v1/logging/log?tail=true&limit=1&level=info"),
                _get("bad time", "/v1/logging/log?from_time=yesterday"),
                _get(
                    "every filter",
                    "/v1/logging/log?level=info&contains=ready&from_time=2026-09-16T08:00:00Z&to_time=2026-09-16T08:15:00Z",
                ),
                _get("limit zero", "/v1/logging/log?limit=0"),
                _get("negative limit", "/v1/logging/log?limit=-1"),
            ),
            files=(("output/eos.log", LOG_FILE),),
        ),
        Scenario(
            "a/resource",
            "The status of a resource: unknown, written, read back.",
            (
                _get("unknown", "/v1/resource/status?resource_id=bat1"),
                Step("put", "PUT", "/v1/resource/status?resource_id=bat1", json=status),
                _get("get", "/v1/resource/status?resource_id=bat1"),
            ),
        ),
        Scenario(
            "a/measurement",
            "Every measurement operation once on the default configuration, whose only "
            "measurement key is the date-time field.",
            (
                _get("keys", "/v1/measurement/keys"),
                _get("series of the only key", "/v1/measurement/series?key=date_time"),
                _get("series of an unknown key", "/v1/measurement/series?key=load0_mr"),
                Step(
                    "value of an unknown key",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-16T08:00:00Z&key=load0_mr&value=1.5",
                ),
                Step("series", "PUT", "/v1/measurement/series?key=load0_mr", json=series),
                Step("dataframe", "PUT", "/v1/measurement/dataframe", json=frame),
                Step(
                    "data",
                    "PUT",
                    "/v1/measurement/data",
                    json={"start_datetime": "2026-09-16T08:00:00+00:00", "interval": "1 hour"},
                ),
                Step("range", "DELETE", "/v1/measurement/range?key=load0_mr"),
                Step("samples", "PUT", "/v1/measurement/samples", json=[]),
                _get("samples back", f"/v1/measurement/samples?key=load0_mr&{window}"),
                _get("energy", f"/v1/measurement/energy?key=load0_mr&{window}"),
                _get("household", f"/v1/measurement/household?{window}"),
                Step(
                    "battery capacity",
                    "POST",
                    "/v1/measurement/battery-capacity/bat1",
                    json={
                        "start": "2026-09-15T00:00:00+02:00",
                        "end": "2026-09-16T00:00:00+02:00",
                        "start_soc_percentage": 20.0,
                        "end_soc_percentage": 80.0,
                        "soc_reference": "bat1_soc",
                    },
                ),
            ),
        ),
        Scenario(
            "a/prediction",
            "Every prediction operation once on the default configuration (no provider is "
            "enabled).",
            (
                _get("providers", "/v1/prediction/providers"),
                _get("enabled providers", "/v1/prediction/providers?enabled=true"),
                _get("keys", "/v1/prediction/keys"),
                _get("series", "/v1/prediction/series?key=pvforecast_ac_power"),
                _get("dataframe", "/v1/prediction/dataframe?keys=pvforecast_ac_power"),
                _get("list", "/v1/prediction/list?key=pvforecast_ac_power"),
                Step(
                    "import",
                    "PUT",
                    "/v1/prediction/import/PVForecastImport",
                    json={"pvforecast_ac_power": [0.0, 100.0]},
                ),
                Step("update", "POST", "/v1/prediction/update"),
                Step("update provider", "POST", "/v1/prediction/update/PVForecastAkkudoktor"),
                Step("range", "DELETE", "/v1/prediction/range?key=pvforecast_ac_power"),
                _get("pvlib modules", "/v1/prediction/pvforecast/pvlib/modules"),
                _get("pvlib inverters", "/v1/prediction/pvforecast/pvlib/inverters"),
            ),
        ),
        Scenario(
            "a/pvadaptive",
            "The adaptive PV forecast operations on the default configuration.",
            (
                _get("status", "/v1/prediction/pv-adaptive/status"),
                Step("samples", "PUT", "/v1/prediction/pv-adaptive/samples", json=[]),
                _get("comparisons", "/v1/prediction/pv-adaptive/comparisons"),
                _get("latest", "/v1/prediction/pv-adaptive/latest"),
            ),
        ),
        Scenario(
            "a/energy_management",
            "The energy management operations before any run, and a run on the default "
            "configuration (no forecasts).",
            (
                _get("solution", "/v1/energy-management/optimization/solution"),
                _get("ohmrakel42", "/v1/energy-management/optimization/solution/OHMRAKEL42"),
                _get("genetic", "/v1/energy-management/optimization/solution/GENETIC"),
                _get("genetic0", "/v1/energy-management/optimization/solution/GENETIC0"),
                _get("genetic pdf", "/v1/energy-management/optimization/solution/GENETIC/pdf"),
                _get("plan", "/v1/energy-management/plan"),
                _get("thermal plan", "/v1/energy-management/thermal-plan"),
                Step("run", "POST", "/v1/energy-management/run", json={}),
                Step("run without body", "POST", "/v1/energy-management/run"),
            ),
        ),
        Scenario(
            "a/presence",
            "Reported absences: list, report one, create one by id, back home, revoke.",
            (
                _get("list", "/v1/thermal/absences"),
                Step("report", "POST", "/v1/thermal/absences", json=absence),
                Step("put", "PUT", "/v1/thermal/absences/trip1", json={**absence, "label": "trip"}),
                _get("list again", "/v1/thermal/absences"),
                Step("back", "POST", "/v1/thermal/absences/back"),
                Step("delete", "DELETE", "/v1/thermal/absences/trip1"),
            ),
        ),
        Scenario(
            "a/profile",
            "The device profile store: kinds, profiles of a kind, schema, a packaged profile, "
            "a user profile saved and deleted.",
            (
                _get("kinds", "/v1/profile"),
                _get("battery profiles", "/v1/profile/battery"),
                _get("inverter profiles", "/v1/profile/inverter"),
                _get("battery schema", "/v1/profile/battery/schema"),
                _get("packaged", "/v1/profile/battery/generic-lfp"),
                Step("put", "PUT", "/v1/profile/battery/parity-test", json=lfp),
                _get("user profile", "/v1/profile/battery/parity-test"),
                _get("battery profiles after put", "/v1/profile/battery"),
                Step("delete", "DELETE", "/v1/profile/battery/parity-test"),
                _get("inverter schema", "/v1/profile/inverter/schema"),
                Step(
                    "override a packaged profile",
                    "PUT",
                    "/v1/profile/battery/generic-lfp",
                    json={**lfp, "battery_model": "parity override"},
                ),
                _get("the override", "/v1/profile/battery/generic-lfp"),
                Step("delete the override", "DELETE", "/v1/profile/battery/generic-lfp"),
                _get("packaged again", "/v1/profile/battery/generic-lfp"),
            ),
            watch=("profile/*",),
        ),
        Scenario(
            "a/wire",
            "Wire formats: floats at the edges of their notation, a trailing slash on a "
            "path parameter, an Accept of text/plain, a vendor JSON type with a charset, "
            "invalid UTF-8, a gzip body, a query field twice and empty, a non-ASCII "
            "resource id round trip.",
            (
                Step("configure", "PUT", "/v1/config/measurement", json=MEASUREMENT_SETTINGS),
                *(
                    Step(
                        f"value {value}",
                        "PUT",
                        f"/v1/measurement/value?datetime=2026-09-16T0{hour}:00:00Z&key=load0_emr&value={value}",
                    )
                    for hour, value in ((1, "1e-7"), (2, "-0.0"), (3, "1e%2B20"), (4, "0.1"))
                ),
                _get("values back", "/v1/measurement/series?key=load0_emr"),
                _get("trailing slash on a path", "/v1/config/general/latitude/"),
                _get(
                    "accept text",
                    "/v1/config/general/latitude",
                    headers=(("accept", "text/plain"),),
                ),
                Step(
                    "vendor JSON with a charset",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=b"51.5",
                    content_type="application/vnd.parity+json; charset=utf-8",
                ),
                Step(
                    "invalid UTF-8",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=b'"\xff"',
                    content_type="application/json",
                ),
                Step(
                    "gzip body",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=gzip.compress(b"52.0", mtime=0),
                    content_type="application/json",
                    headers=(("content-encoding", "gzip"),),
                ),
                _get("latitude at the end", "/v1/config/general/latitude"),
                _get("a query field twice", "/v1/measurement/series?key=load0_emr&key=nope"),
                _get("an empty query field", "/v1/measurement/series?key="),
                Step(
                    "non-ASCII resource id",
                    "PUT",
                    f"/v1/resource/status?resource_id={unicode_id}",
                    json=status,
                ),
                _get("non-ASCII resource id back", f"/v1/resource/status?resource_id={unicode_id}"),
            ),
        ),
        Scenario(
            "a/optimize",
            "The optimization compatibility operations on the default configuration: the "
            "configured run, the hourly run with the request of tests/testdata/genetic0, and "
            "its report.",
            (
                _get("report before", "/visualization_results.pdf"),
                Step("configured", "POST", "/v1/optimize", json={}),
                Step("hourly", "POST", "/optimize", json=hourly),
                _get("report", "/visualization_results.pdf"),
            ),
        ),
        Scenario(
            "a/legacy",
            "The legacy prediction endpoints on the default configuration without a network "
            "(the provider requests fail as without a connection).",
            (
                _get("strompreis", "/strompreis"),
                Step(
                    "gesamtlast",
                    "POST",
                    "/gesamtlast",
                    json={"year_energy": 4000.0, "measured_data": [], "hours": 48},
                ),
                _get("gesamtlast simple", "/gesamtlast_simple?year_energy=4000000"),
                _get("pvforecast", "/pvforecast"),
            ),
            fixtures=NO_AKKUDOKTOR,
        ),
    ]


def _without(body: dict[str, Any], field: str) -> dict[str, Any]:
    return {key: value for key, value in body.items() if key != field}


def _body_checks(
    name: str,
    method: str,
    target: str,
    valid: Any,
    *,
    missing: str | None = None,
    wrong: tuple[str, Any] | None = None,
    required: bool = True,
) -> list[Step]:
    """The failing variants of a request with a JSON body.

    Malformed JSON, a valid body under a wrong content type and without one, an extra
    field, a missing field, a field of a wrong type and no body. For a list body the
    changes apply to its first item.
    """
    encoded = json.dumps(valid, separators=(",", ":")).encode("utf-8")
    item = valid[0] if isinstance(valid, list) else valid
    wrap = (lambda changed: [changed]) if isinstance(valid, list) else (lambda changed: changed)
    steps = [
        Step(
            f"{name}: malformed json",
            method,
            target,
            content=b'{"parity": ',
            content_type="application/json",
        ),
        Step(
            f"{name}: json of another type",
            method,
            target,
            content=b'"text"',
            content_type="application/json",
        ),
        Step(
            f"{name}: wrong content type",
            method,
            target,
            content=encoded,
            content_type="text/plain",
        ),
        Step(
            f"{name}: form content type",
            method,
            target,
            content=b"a=1",
            content_type="application/x-www-form-urlencoded",
        ),
        Step(f"{name}: no content type", method, target, content=encoded),
        Step(f"{name}: extra field", method, target, json=wrap({**item, "parity_extra": 1})),
    ]
    if missing is not None:
        steps.append(
            Step(f"{name}: missing field", method, target, json=wrap(_without(item, missing)))
        )
    if wrong is not None:
        steps.append(
            Step(f"{name}: wrong type", method, target, json=wrap({**item, wrong[0]: wrong[1]}))
        )
    if required:
        steps.append(Step(f"{name}: no body", method, target))
        steps.append(
            Step(
                f"{name}: empty json body",
                method,
                target,
                content=b"",
                content_type="application/json",
            )
        )
    return steps


def _group_b() -> list[Scenario]:
    window = f"start={START}&end={END}".replace("+", "%2B")
    sample = {"date_time": "2026-09-16T08:00:00+00:00", "key": "load0_mr", "value": 1.0}
    absence = {"start": "2026-09-16T12:00:00+02:00", "end": "2026-09-16T18:00:00+02:00"}
    capacity = {
        "start": "2026-09-15T00:00:00+02:00",
        "end": "2026-09-16T00:00:00+02:00",
        "start_soc_percentage": 20.0,
        "end_soc_percentage": 80.0,
        "soc_reference": "bat1_soc",
    }
    status = {
        "type": "PowerMeasurement",
        "measurement_timestamp": "2026-09-16T10:00:00+02:00",
        "values": [{"commodity_quantity": "ELECTRIC.POWER.L1", "value": 1200.0}],
    }
    series = {"data": {"2026-09-16T08:00:00+00:00": 1.0}, "dtype": "float64", "tz": "UTC"}
    frame = {"data": {"2026-09-16T08:00:00+00:00": {"x": 1.0}}, "dtypes": {}, "tz": "UTC"}
    hourly = testdata("genetic0/optimize_input_1.json")
    return [
        Scenario(
            "b/measurement",
            "Measurement requests that fail validation: missing and wrong query parameters, "
            "and every body variant of the body operations.",
            (
                _get("series without key", "/v1/measurement/series"),
                _get(
                    "series with a wrong fill method",
                    "/v1/measurement/series?key=date_time&fill_method=cubic",
                ),
                _get(
                    "series with a wrong resample method",
                    "/v1/measurement/series?key=date_time&resample_method=max",
                ),
                _get(
                    "series with a wrong boolean",
                    "/v1/measurement/series?key=date_time&dropna=maybe",
                ),
                _get(
                    "series with a wrong boundary",
                    "/v1/measurement/series?key=date_time&boundary=loose",
                ),
                _get(
                    "series with a wrong processing",
                    "/v1/measurement/series?key=date_time&processing=cooked",
                ),
                _get("series with a key twice", "/v1/measurement/series?key=date_time&key=x"),
                Step("value without parameters", "PUT", "/v1/measurement/value"),
                Step(
                    "value without a value",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-16T08:00:00Z&key=date_time",
                ),
                Step(
                    "value not a number",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-16T08:00:00Z&key=date_time&value=abc",
                ),
                Step(
                    "value with a wrong datetime",
                    "PUT",
                    "/v1/measurement/value?datetime=yesterday-ish&key=date_time&value=1",
                ),
                Step("range without key", "DELETE", "/v1/measurement/range"),
                _get("samples without parameters", "/v1/measurement/samples"),
                _get(
                    "samples with a naive datetime",
                    "/v1/measurement/samples?key=x&start=2026-09-16T00:00:00&end=2026-09-17T00:00:00",
                ),
                _get(
                    "samples with a wrong datetime",
                    "/v1/measurement/samples?key=x&start=tomorrow&end=2026-09-17T00:00:00Z",
                ),
                _get(
                    "energy with interval zero",
                    f"/v1/measurement/energy?key=x&{window}&interval_seconds=0",
                ),
                _get(
                    "energy with a fractional interval",
                    f"/v1/measurement/energy?key=x&{window}&interval_seconds=1.5",
                ),
                _get(
                    "household without end", "/v1/measurement/household?start=2026-09-16T00:00:00Z"
                ),
                *_body_checks(
                    "samples",
                    "PUT",
                    "/v1/measurement/samples",
                    [sample],
                    missing="value",
                    wrong=("value", "1.0"),
                ),
                *_body_checks(
                    "series",
                    "PUT",
                    "/v1/measurement/series?key=date_time",
                    series,
                    missing="data",
                    wrong=("data", [1.0]),
                ),
                *_body_checks(
                    "dataframe",
                    "PUT",
                    "/v1/measurement/dataframe",
                    frame,
                    missing="data",
                    wrong=("dtypes", "float"),
                ),
                *_body_checks(
                    "data",
                    "PUT",
                    "/v1/measurement/data",
                    {"start_datetime": "2026-09-16T08:00:00+00:00"},
                    wrong=("start_datetime", 5),
                ),
                *_body_checks(
                    "battery capacity",
                    "POST",
                    "/v1/measurement/battery-capacity/bat1",
                    capacity,
                    missing="start",
                    wrong=("start_soc_percentage", "twenty"),
                ),
            ),
        ),
        Scenario(
            "b/prediction",
            "Prediction requests that fail validation.",
            (
                _get(
                    "providers with a wrong boolean", "/v1/prediction/providers?enabled=sometimes"
                ),
                _get("series without key", "/v1/prediction/series"),
                _get(
                    "series with a wrong datetime",
                    "/v1/prediction/series?key=x&start_datetime=soon",
                ),
                _get("dataframe without keys", "/v1/prediction/dataframe"),
                _get("list without key", "/v1/prediction/list"),
                _get("list with a wrong interval", "/v1/prediction/list?key=x&interval=fortnight"),
                Step(
                    "import with a wrong boolean",
                    "PUT",
                    "/v1/prediction/import/PVForecastImport?force_enable=perhaps",
                ),
                *_body_checks(
                    "import",
                    "PUT",
                    "/v1/prediction/import/PVForecastImport?force_enable=true",
                    {"pvforecast_ac_power": [0.0, 1.0]},
                    required=False,
                ),
                Step(
                    "update with a wrong boolean",
                    "POST",
                    "/v1/prediction/update?force_update=yes-ish",
                ),
                Step(
                    "update of an unknown provider", "POST", "/v1/prediction/update/NoSuchProvider"
                ),
                Step("range without key", "DELETE", "/v1/prediction/range"),
                _get("comparisons with days zero", "/v1/prediction/pv-adaptive/comparisons?days=0"),
                _get(
                    "comparisons with too many days",
                    "/v1/prediction/pv-adaptive/comparisons?days=31",
                ),
                _get(
                    "comparisons with a negative since",
                    "/v1/prediction/pv-adaptive/comparisons?since_ms=-1",
                ),
                *_body_checks(
                    "pv-adaptive samples",
                    "PUT",
                    "/v1/prediction/pv-adaptive/samples",
                    [sample],
                    missing="key",
                    wrong=("value", [1]),
                ),
            ),
        ),
        Scenario(
            "b/config",
            "Configuration requests that fail validation or the update of the configuration.",
            (
                Step("revert without backup id", "PUT", "/v1/config/revert"),
                *_body_checks(
                    "settings",
                    "PUT",
                    "/v1/config",
                    {"general": {"latitude": 50.0}},
                    wrong=("general", {"latitude": "north"}),
                ),
                Step(
                    "settings with an unknown section",
                    "PUT",
                    "/v1/config",
                    json={"parity": {"x": 1}},
                ),
                Step(
                    "settings out of range",
                    "PUT",
                    "/v1/config",
                    json={"general": {"latitude": 123.0}},
                ),
                Step("value of a wrong type", "PUT", "/v1/config/general/latitude", json="north"),
                Step("value out of range", "PUT", "/v1/config/general/latitude", json=-91.0),
                Step("value of an unknown key", "PUT", "/v1/config/general/parity", json=1),
                Step(
                    "value malformed",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=b"5x",
                    content_type="application/json",
                ),
                Step("value without body", "PUT", "/v1/config/general/latitude"),
                Step(
                    "value as plain text",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=b"5",
                    content_type="text/plain",
                ),
                Step(
                    "value as a form",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=b"value=5",
                    content_type="application/x-www-form-urlencoded",
                ),
                Step(
                    "value without content type",
                    "PUT",
                    "/v1/config/general/latitude",
                    content=b"6",
                ),
                _get("unknown key", "/v1/config/general/parity"),
                _get("unknown section", "/v1/config/parity"),
                _get("index into a value", "/v1/config/general/latitude/0"),
                _get("logging with a wrong limit", "/v1/logging/log?limit=many"),
                _get("logging with a wrong tail", "/v1/logging/log?tail=often"),
            ),
        ),
        Scenario(
            "b/resource",
            "Resource status requests that fail validation.",
            (
                _get("status without resource", "/v1/resource/status"),
                Step("put without resource", "PUT", "/v1/resource/status", json=status),
                *_body_checks(
                    "status",
                    "PUT",
                    "/v1/resource/status?resource_id=bat1",
                    status,
                    missing="values",
                    wrong=("values", "1200"),
                ),
                Step(
                    "status of an unknown type",
                    "PUT",
                    "/v1/resource/status?resource_id=bat1",
                    json={**status, "type": "Parity"},
                ),
            ),
        ),
        Scenario(
            "b/presence_profile",
            "Absence and profile requests that fail validation.",
            (
                *_body_checks(
                    "absence", "POST", "/v1/thermal/absences", absence, wrong=("start", "noon")
                ),
                Step(
                    "absence ending before it starts",
                    "POST",
                    "/v1/thermal/absences",
                    json={"start": absence["end"], "end": absence["start"]},
                ),
                *_body_checks(
                    "put absence",
                    "PUT",
                    "/v1/thermal/absences/trip1",
                    absence,
                    wrong=("end", "later"),
                ),
                Step("delete of an unknown absence", "DELETE", "/v1/thermal/absences/nothing"),
                _get("profiles of an unknown kind", "/v1/profile/heatpump"),
                _get("schema of an unknown kind", "/v1/profile/heatpump/schema"),
                _get("unknown profile", "/v1/profile/battery/none", exclude=(BUNDLED_PROFILES,)),
                _get("profile with an invalid name", "/v1/profile/battery/.hidden"),
                _get("document of an unknown kind", "/v1/profile/heatpump/x"),
                Step("delete with an invalid name", "DELETE", "/v1/profile/battery/.hidden"),
                *_body_checks(
                    "profile",
                    "PUT",
                    "/v1/profile/battery/parity-b",
                    packaged("profile/battery/generic-lfp.json"),
                    wrong=("chemistry", 5),
                ),
                Step(
                    "profile named schema",
                    "PUT",
                    "/v1/profile/battery/schema",
                    json=packaged("profile/battery/generic-lfp.json"),
                ),
                Step("delete of a packaged profile", "DELETE", "/v1/profile/battery/generic-lfp"),
                Step("delete of an unknown profile", "DELETE", "/v1/profile/battery/none"),
            ),
            watch=("profile/*",),
        ),
        Scenario(
            "b/energy_management",
            "Energy management and optimization requests that fail validation, and the "
            "hourly run at the last start hour and with a valid ngen on the same input.",
            (
                Step("run with a query", "POST", "/v1/energy-management/run?soc=50", json={}),
                *_body_checks(
                    "run",
                    "POST",
                    "/v1/energy-management/run",
                    {"soc": {"bat1": 50.0}},
                    wrong=("soc", [50]),
                    required=False,
                ),
                Step(
                    "run with a wrong forecast",
                    "POST",
                    "/v1/energy-management/run",
                    json={"forecasts": {"pv_forecast_wh": ["sun"]}},
                ),
                Step("configured run with a query", "POST", "/v1/optimize?ngen=1", json={}),
                *_body_checks(
                    "configured run",
                    "POST",
                    "/v1/optimize",
                    {"soc": {"bat1": 50.0}},
                    wrong=("start_solution", "x"),
                    required=False,
                ),
                Step("hourly with start hour 24", "POST", "/optimize?start_hour=24", json=hourly),
                Step(
                    "hourly with a negative start hour",
                    "POST",
                    "/optimize?start_hour=-1",
                    json=hourly,
                ),
                Step("hourly with a wrong ngen", "POST", "/optimize?ngen=many", json=hourly),
                Step("hourly with start hour 23", "POST", "/optimize?start_hour=23", json=hourly),
                Step("hourly with a valid ngen", "POST", "/optimize?ngen=10", json=hourly),
                Step(
                    "hourly with a device id twice",
                    "POST",
                    "/optimize",
                    json={
                        **hourly,
                        "eauto": {**hourly["eauto"], "device_id": hourly["pv_akku"]["device_id"]},
                    },
                ),
                *_body_checks(
                    "hourly",
                    "POST",
                    "/optimize",
                    hourly,
                    missing="ems",
                    wrong=("temperature_forecast", "warm"),
                ),
            ),
        ),
        Scenario(
            "b/legacy",
            "Legacy requests that fail validation.",
            (
                _get("gesamtlast simple without year energy", "/gesamtlast_simple"),
                _get(
                    "gesamtlast simple with a wrong year energy",
                    "/gesamtlast_simple?year_energy=lots",
                ),
                *_body_checks(
                    "gesamtlast",
                    "POST",
                    "/gesamtlast",
                    {"year_energy": 4000.0, "measured_data": [], "hours": 48},
                    missing="hours",
                    wrong=("hours", "48h"),
                ),
            ),
            fixtures=NO_AKKUDOKTOR,
        ),
    ]


def _config_file(name: str) -> bytes:
    """A configuration file of ``tests/testdata`` as the bytes of ``EOS.config.json``."""
    from parity import reference

    return (reference.source_checkout() / "tests" / "testdata" / name).read_bytes()


def _tag(number: int) -> str:
    """The entity tag that the server sent as the given one of the case."""
    return f'"{fmt.ETAG_TOKEN.format(number)}"'


def _if_match(label: str, path: str, value: Any, tags: str) -> Step:
    """Set a configuration value if it still has one of the tags."""
    return Step(label, "PUT", f"/v1/config/{path}", json=value, headers=(("if-match", tags),))


def _current_file(settings: dict[str, Any]) -> bytes:
    """Settings as a configuration file of the current version, which is not migrated."""
    from akkudoktoreos.core.version import __version__

    general = {"version": __version__, **settings.get("general", {})}
    return json.dumps({**settings, "general": general}).encode()


# A thermal zone with the heat source and the presence area it needs.
HEAT_PUMP = {"device_id": "hp", "zone_ids": ["living"], "max_electric_power_w": 3000.0}
HEATED_HOME = {
    "general": {"latitude": 50.0, "longitude": 8.0},
    "thermal": {"zones": {"living": {"zone_id": "living", "presence_area_id": "home"}}},
    "presence": {"zones": {"home": {"measurement_key": "pir"}}},
    "devices": {"heat_sources": {"hp": HEAT_PUMP}},
}


def _group_c() -> list[Scenario]:
    return [
        Scenario(
            "c/lifecycle",
            "The configuration life cycle from a fresh server: read; change single values "
            "through PUT /v1/config/{path} (a value, null, a list, a list item, a section, an "
            "invalid value) and through PUT /v1/config; save the file; change again; reset to "
            "the file; save again. The file and its backups after every step.",
            (
                _get("config", "/v1/config"),
                _get("section", "/v1/config/general"),
                _get("value", "/v1/config/prediction/hours"),
                Step("put value", "PUT", "/v1/config/prediction/hours", json=24),
                Step("value as text", "PUT", "/v1/config/prediction/historic_hours", json="72"),
                Step("null", "PUT", "/v1/config/general/timezone_override", json=None),
                Step(
                    "timezone", "PUT", "/v1/config/general/timezone_override", json="Europe/Lisbon"
                ),
                Step(
                    "list",
                    "PUT",
                    "/v1/config/measurement/load_emr_keys",
                    json=["load0_emr", "load1_emr"],
                ),
                Step(
                    "put list item",
                    "PUT",
                    "/v1/config/measurement/load_emr_keys/1",
                    json="load2_emr",
                ),
                _get("list item", "/v1/config/measurement/load_emr_keys/0"),
                Step(
                    "list item out of range",
                    "PUT",
                    "/v1/config/measurement/load_emr_keys/5",
                    json="x",
                ),
                Step(
                    "put section",
                    "PUT",
                    "/v1/config/elecprice",
                    json={"charges_kwh": 0.21, "vat_rate": 1.19},
                ),
                Step("invalid value", "PUT", "/v1/config/elecprice/vat_rate", json=-1),
                Step(
                    "settings",
                    "PUT",
                    "/v1/config",
                    json={
                        "general": {"latitude": 47.0, "longitude": 8.5},
                        "ems": {"interval": 900.0},
                    },
                ),
                _get("after settings", "/v1/config"),
                Step("save", "PUT", "/v1/config/file"),
                Step("change after save", "PUT", "/v1/config/prediction/hours", json=36),
                Step("reset", "POST", "/v1/config/reset"),
                _get("value after reset", "/v1/config/prediction/hours"),
                Step("settings again", "PUT", "/v1/config", json={"prediction": {"hours": 72}}),
                Step("save again", "PUT", "/v1/config/file"),
                _get("backups", "/v1/config/backup"),
            ),
        ),
        Scenario(
            "c/migration",
            "A server started with the configuration file of version 0.1.0 of "
            "tests/testdata/eos_config_minimal_0_1_0.json: the migrated file and its backup, "
            "the backups listed, a revert to the backup, the file saved, reset.",
            (
                _get("config", "/v1/config"),
                _get("backups", "/v1/config/backup"),
                Step("change", "PUT", "/v1/config/general/latitude", json=10.0),
                Step("revert", "PUT", "/v1/config/revert?backup_id=20260916082030"),
                Step(
                    "revert to an unknown backup",
                    "PUT",
                    "/v1/config/revert?backup_id=19990101000000",
                ),
                Step("save", "PUT", "/v1/config/file"),
                Step("reset", "POST", "/v1/config/reset"),
                _get("backups at the end", "/v1/config/backup"),
            ),
            files=(("EOS.config.json", _config_file("eos_config_minimal_0_1_0.json")),),
        ),
        Scenario(
            "c/unreadable",
            "A server started with a configuration file that is no JSON: the default "
            "configuration, the file kept; saving keeps a copy of the unreadable file.",
            (
                _get("config", "/v1/config"),
                Step("change", "PUT", "/v1/config/general/latitude", json=51.0),
                Step("save", "PUT", "/v1/config/file"),
                Step("reset", "POST", "/v1/config/reset"),
                _get("latitude", "/v1/config/general/latitude"),
            ),
            files=(("EOS.config.json", b'{"general": {"latitude": 50.0,'),),
        ),
        Scenario(
            "c/invalid_file",
            "A server started with a configuration file that holds invalid values: it runs "
            "with the defaults, reports the settings and keeps the file, also at the "
            "automatic save; reset is refused and saving keeps a copy of the file.",
            (
                _get("config", "/v1/config/general"),
                _get("valid value of the file", "/v1/config/server/port"),
                Step("reset refused", "POST", "/v1/config/reset"),
                Step("change", "PUT", "/v1/config/general/latitude", json=51.0),
                Step("automatic save", "POST", STEP),
                Step("save", "PUT", "/v1/config/file"),
                _get("latitude", "/v1/config/general/latitude"),
            ),
            environment=CONTROL,
            files=(
                (
                    "EOS.config.json",
                    _current_file(
                        {
                            "general": {"latitude": "north", "longitude": 500},
                            "server": {"port": 8555},
                        }
                    ),
                ),
            ),
        ),
        Scenario(
            "c/conditional",
            "Changes on condition that a value is the one read (ETag, If-Match): accepted, "
            "refused after another change, a list of tags, any value, no value, a secret, "
            "and the tag of a former path.",
            (
                _get("value", "/v1/config/prediction/hours"),
                _get("value again", "/v1/config/prediction/hours/"),
                _get("same value elsewhere", "/v1/config/prediction/historic_hours"),
                _if_match("change", "prediction/hours", 24, _tag(1)),
                _if_match("changed meanwhile", "prediction/hours", 36, _tag(1)),
                _get("new value", "/v1/config/prediction/hours"),
                _if_match("one of two tags", "prediction/hours", 48, f'"x", {_tag(3)}'),
                _get("former value", "/v1/config/prediction/hours"),
                _if_match("any value", "prediction/hours", 72, "*"),
                _if_match("empty condition", "prediction/hours", 24, ""),
                _if_match("invalid value", "prediction/hours", "x", "*"),
                _if_match("no value", "prediction/parity", 1, "*"),
                _get("no secret", "/v1/config/elecprice/tibber/access_token"),
                _if_match("secret", "elecprice/tibber/access_token", "example-credential", _tag(4)),
                _get("secret set", "/v1/config/elecprice/tibber/access_token"),
                _if_match("mask", "elecprice/tibber/access_token", "***", _tag(5)),
                _get("secret kept", "/v1/config/elecprice/tibber/access_token"),
                _get("section", "/v1/config/elecprice/tibber"),
            ),
        ),
        Scenario(
            "c/refused",
            "Changes and backups the configuration refuses: the answer names the setting and "
            "nothing changes. Then a backup that is accepted: what it does not hold is gone.",
            (
                Step(
                    "two invalid settings",
                    "PUT",
                    "/v1/config",
                    json={"prediction": {"hours": 60}, "general": {"latitude": 91, "x": 1}},
                ),
                Step("zones without presence", "PUT", "/v1/config/presence/zones", json={}),
                Step(
                    "battery with the id of another device",
                    "PUT",
                    "/v1/config",
                    json={"devices": {"batteries": {"hp": {}}}, "prediction": {"hours": 60}},
                ),
                Step("remove the heat source", "PUT", "/v1/config/devices/heat_sources", json={}),
                _get("horizon", "/v1/config/prediction/hours"),
                Step("invalid backup", "PUT", "/v1/config/revert?backup_id=1"),
                Step("backup that is no object", "PUT", "/v1/config/revert?backup_id=2"),
                Step("backup that is no JSON", "PUT", "/v1/config/revert?backup_id=3"),
                _get("latitude", "/v1/config/general/latitude"),
                Step("backup", "PUT", "/v1/config/revert?backup_id=4"),
                _get("zones", "/v1/config/thermal/zones"),
                _get("latitude of the backup", "/v1/config/general/latitude"),
                Step("save", "PUT", "/v1/config/file"),
            ),
            files=(
                ("EOS.config.json", _current_file(HEATED_HOME)),
                ("EOS.config.1", b'{"general": {"version": "0.4.0", "latitude": "north"}}'),
                ("EOS.config.2", b"[]"),
                ("EOS.config.3", b"{"),
                ("EOS.config.4", b'{"general": {"version": "0.4.0", "longitude": 7.5}}'),
            ),
        ),
        Scenario(
            "c/groups",
            "Devices replaced as a whole: the ones of the file do not come back, the former "
            "import limit of a replaced inverter is kept, and the ids follow the keys.",
            (
                Step(
                    "replace the batteries",
                    "PUT",
                    "/v1/config/devices/batteries",
                    json={"new": {"min_soc_percentage": 10}},
                ),
                Step(
                    "another setting",
                    "PUT",
                    "/v1/config",
                    json={"devices": {"batteries": {"new": {"max_soc_percentage": 90}}}},
                ),
                _get("batteries", "/v1/config/devices/batteries/new/max_soc_percentage"),
                _get("former battery", "/v1/config/devices/batteries/bat/device_id"),
                Step(
                    "replace the inverters",
                    "PUT",
                    "/v1/config/devices/inverters",
                    json={"inv2": {}},
                ),
                _get("import limit", "/v1/config/devices/grid_connection/import_limit_w"),
                Step(
                    "generic profile without a rating",
                    "PUT",
                    "/v1/config/devices/inverters/inv2/inverter_profile",
                    json="generic-hybrid",
                ),
                _get("rating missing", "/v1/config/devices/inverters/inv2/max_power_w"),
                _get("curve", "/v1/config/devices/inverters/inv2/dc_to_ac_efficiency_curve"),
                _get("capacity missing", "/v1/config/devices/batteries/new/capacity_wh"),
                Step("remove the batteries", "PUT", "/v1/config/devices/batteries", json=None),
                Step("save", "PUT", "/v1/config/file"),
                Step("reset", "POST", "/v1/config/reset"),
                _get("batteries after reset", "/v1/config/devices/batteries"),
            ),
            files=(
                (
                    "EOS.config.json",
                    b'{"general": {"version": "0.4.0"}, "devices": {'
                    b'"batteries": {"0": {"device_id": "bat"}}, "inverters": '
                    b'{"inv": {"device_id": "inv", "max_grid_import_power_w": 7000.0}}}}',
                ),
            ),
        ),
        Scenario(
            "c/secrets",
            "Credentials: one from the environment, one written through the API; masked in "
            "every answer, kept when the mask is written back, and in the saved file.",
            (
                _get("config", "/v1/config/elecprice/tibber"),
                Step(
                    "token",
                    "PUT",
                    "/v1/config/pvforecast/homeassistant/token",
                    json="example-credential",
                ),
                _get("token back", "/v1/config/pvforecast/homeassistant/token"),
                Step("mask back", "PUT", "/v1/config/pvforecast/homeassistant/token", json="***"),
                Step(
                    "section with the mask",
                    "PUT",
                    "/v1/config/elecprice/tibber",
                    json={"access_token": "***"},
                ),
                _get("section", "/v1/config/pvforecast/homeassistant"),
                Step(
                    "dsn",
                    "PUT",
                    "/v1/config/database/dsn",
                    json="postgresql://user:pw@localhost/eos",
                ),
                _get("dsn back", "/v1/config/database/dsn"),
                Step("save", "PUT", "/v1/config/file"),
            ),
            environment=(
                ("EOS_ELECPRICE__TIBBER__ACCESS_TOKEN", "example-environment-credential"),
            ),
        ),
        Scenario(
            "c/adapter",
            "The settings of the adapters: the login of the MQTT broker and the token of Home "
            "Assistant masked in every answer and kept when the mask is written back, refused "
            "values, and the saved file.",
            (
                _get("defaults", "/v1/config/adapter"),
                Step(
                    "login",
                    "PUT",
                    "/v1/config/adapter/mqtt",
                    json={"host": "192.0.2.5", "username": "eos", "password": "example-password"},
                ),
                _get("password back", "/v1/config/adapter/mqtt/password"),
                Step("password mask", "PUT", "/v1/config/adapter/mqtt/password", json="***"),
                Step(
                    "access",
                    "PUT",
                    "/v1/config",
                    json={
                        "adapter": {
                            "provider": ["MQTT"],
                            "homeassistant": {
                                "base_url": "http://192.0.2.6:8123/",
                                "token": "example-token",
                            },
                        }
                    },
                ),
                Step(
                    "section with the mask",
                    "PUT",
                    "/v1/config/adapter/homeassistant",
                    json={"base_url": "https://192.0.2.6/ha", "token": "***"},
                ),
                Step(
                    "base URL without a scheme",
                    "PUT",
                    "/v1/config/adapter/homeassistant/base_url",
                    json="192.0.2.6",
                ),
                Step(
                    "topic with a wildcard",
                    "PUT",
                    "/v1/config/adapter/mqtt/base_topic",
                    json="home/#",
                ),
                Step("port", "PUT", "/v1/config/adapter/mqtt/port", json=0),
                Step("unknown adapter", "PUT", "/v1/config/adapter/provider", json=["Mqtt"]),
                _get("adapters", "/v1/config/adapter"),
                Step("save", "PUT", "/v1/config/file"),
            ),
        ),
        Scenario(
            "c/environment",
            "Settings from the environment: shown in the configuration, a PUT overrides them "
            "until a reset, and the saved file.",
            (
                _get("config", "/v1/config/general"),
                Step("override", "PUT", "/v1/config/general/latitude", json=40.0),
                Step("save", "PUT", "/v1/config/file"),
                Step("reset", "POST", "/v1/config/reset"),
                _get("after reset", "/v1/config/general"),
            ),
            environment=(("EOS_GENERAL__LATITUDE", "45.5"), ("EOS_PREDICTION__HOURS", "24")),
        ),
        Scenario(
            "c/first_step",
            "What a normally started server does at its first tick, stepped by the control "
            "(every periodic job once: automatic save of the configuration, cache cleanup, "
            "database save and compaction, energy management): the configuration and the "
            "file before and after; a change of the settings, a second step, reset and save.",
            (
                _get("config before", "/v1/config"),
                Step("first step", "POST", STEP),
                _get("config after", "/v1/config"),
                Step("settings", "PUT", "/v1/config", json={"general": {"latitude": 47.0}}),
                Step("second step", "POST", STEP),
                Step("reset", "POST", "/v1/config/reset"),
                _get("latitude after reset", "/v1/config/general/latitude"),
                Step("save", "PUT", "/v1/config/file"),
                _get("backups", "/v1/config/backup"),
            ),
            environment=CONTROL,
        ),
        Scenario(
            "c/first_step_file",
            "The first tick of a server started with a configuration file of an older "
            "version and a manual save mode set in the environment: the file stays as it is.",
            (
                Step("first step", "POST", STEP),
                _get("config", "/v1/config/general"),
                Step(
                    "manual mode off",
                    "PUT",
                    "/v1/config/general/config_save_mode",
                    json="AUTOMATIC",
                ),
                Step("second step", "POST", STEP),
                _get("backups", "/v1/config/backup"),
            ),
            environment=CONTROL + (("EOS_GENERAL__CONFIG_SAVE_MODE", "MANUAL"),),
            files=(("EOS.config.json", _config_file("eos_config_minimal_0_1_0.json")),),
        ),
    ]


LOG_FILE = (
    b'{"time": "2026-09-16T08:00:00.000000+00:00", "level": {"name": "INFO"}, '
    b'"message": "plan 1 ready"}\n'
    b'{"time": "2026-09-16T08:05:00.000000+00:00", "level": {"name": "WARNING"}, '
    b'"message": "battery bat1 slow"}\n'
    b"not a JSON line\n"
    b"\n"
    b'{"time": "2026-09-16T08:15:00.000000+00:00", "level": {"name": "INFO"}, '
    b'"message": "plan 2 ready"}\n'
)

MEASUREMENT_SETTINGS = {
    "load_emr_keys": ["load0_emr"],
    "grid_import_emr_keys": ["grid_import_emr"],
    "channels": {
        "grid_power_w": {
            "quantity": "power",
            "unit": "W",
            "integration_method": "hold",
            "max_gap_seconds": 3600,
        },
        "room_temp": {"quantity": "temperature", "unit": "degC"},
    },
}


def _naive_time_cases() -> list[Scenario]:
    """Local times of the location, measurements that are text and rejected imports."""
    value = "/v1/measurement/value?key=load0_emr&datetime="
    series = "/v1/measurement/series?key=load0_emr"
    hours = [f"2026-07-01T{hour:02}:00:00" for hour in (8, 9, 10)]
    day = "start_datetime=2026-07-01T08:00&end_datetime=2026-07-01%2012:00"
    load = "/v1/prediction/import/LoadImport"
    frame = "/v1/prediction/dataframe?keys=loadforecast_power_w"
    forecast = "/v1/prediction/series?key=loadforecast_power_w"
    listed = "/v1/prediction/list?key=loadforecast_power_w"
    nowhere = Step(
        "a location without a time zone",
        "PUT",
        "/v1/config/general",
        json={"latitude": None, "longitude": None},
    )

    def put(label: str, path: str, body: Any) -> Step:
        return Step(label, "PUT", f"/v1/measurement/{path}", json=body)

    def put_series(label: str, values: list[Any], **fields: Any) -> Step:
        return put(label, "series?key=load0_emr", {"data": dict(zip(hours, values)), **fields})

    def put_frame(label: str, values: list[Any], **fields: Any) -> Step:
        rows = {hour: {"load0_emr": value} for hour, value in zip(hours, values)}
        return put(label, "dataframe", {"data": rows, **fields})

    def put_forecast(label: str, body: Any) -> Step:
        return Step(label, "PUT", load, json=body)

    energy = [
        {"date_time": f"2026-07-01T{time}:00Z", "key": "pv_energy", "value": 100.0}
        for time in ("06:00", "07:00", "07:30", "08:30")
    ]
    return [
        Scenario(
            "d/measurement_times",
            "Measurements with times without an offset, which are local times of the location "
            "(Berlin, the host is in UTC): as value, series, data frame, data and bounds, in "
            "the skipped and the repeated hour of the clock; numbers as text, other text, "
            "null and a dtype that is ignored; intervals that do not fit into an hour; the "
            "index as a key; overlapping energy; a location without a time zone, which is UTC.",
            (
                Step(
                    "configure",
                    "PUT",
                    "/v1/config/measurement",
                    json={
                        **MEASUREMENT_SETTINGS,
                        "channels": {
                            **MEASUREMENT_SETTINGS["channels"],
                            "pv_energy": {
                                "quantity": "interval_energy",
                                "unit": "Wh",
                                "interval_seconds": 3600,
                                "timestamp_reference": "start",
                            },
                        },
                    },
                ),
                Step("a local time", "PUT", f"{value}2026-07-01T08:00:00&value=1"),
                Step("a local time without seconds", "PUT", f"{value}2026-07-01%2009:00&value=2"),
                Step("a time with offset", "PUT", f"{value}2026-07-01T12:00:00%2B02:00&value=3"),
                Step("the skipped hour", "PUT", f"{value}2026-03-29T02:30:00&value=0.25"),
                Step("the repeated hour", "PUT", f"{value}2026-10-25T02:30:00&value=4"),
                Step("a date only", "PUT", f"{value}2026-07-02&value=3.5"),
                Step("a bad time", "PUT", f"{value}noon&value=3.5"),
                Step("text as value", "PUT", f"{value}2026-07-01T08:00:00&value=unavailable"),
                Step(
                    "the index as key",
                    "PUT",
                    "/v1/measurement/value?key=date_time&datetime=2026-07-01T08:00&value=1.5",
                ),
                _get("raw in local bounds", f"{series}&{day}"),
                _get(
                    "resampled in local bounds",
                    f"{series}&processing=resampled&interval=30%20minutes&{day}",
                ),
                _get("the index", f"/v1/measurement/series?key=date_time&{day}"),
                _get(
                    "the index resampled",
                    f"/v1/measurement/series?key=date_time&processing=resampled&{day}",
                ),
                Step(
                    "delete in local bounds", "DELETE", f"/v1/measurement/range?key=load0_emr&{day}"
                ),
                Step(
                    "delete with a bad start",
                    "DELETE",
                    "/v1/measurement/range?key=load0_emr&start_datetime=noon",
                ),
                put_series("series with text", ["10", "unavailable", 12.0], dtype="bool"),
                put_series("series of text", ["unavailable", "nan"]),
                put_series("series with null", [None, "unavailable", 12.5]),
                put_series("series of a bool dtype", [10.5, 11.5], dtype="bool"),
                put_series("series of an unknown dtype", [10.5], dtype="fathom", tz="Asia/Tokyo"),
                put_series("series with true", [True, 7]),
                put_series("series with a dict", [{"value": 1.0}]),
                put(
                    "series over the repeated hour",
                    "series?key=load0_emr",
                    {
                        "data": {
                            "2026-10-25T01:30:00": 5.0,
                            "2026-10-25T02:30:00": 5.25,
                            "2026-10-25T02:30:00+01:00": 5.5,
                            "2026-10-25T03:30:00": 5.75,
                        }
                    },
                ),
                put_series("series without values", []),
                put_frame(
                    "data frame with text",
                    ["20", "unknown", 22.0],
                    dtypes={"load0_emr": "bool"},
                ),
                put_frame("data frame of text", ["unknown", "nan"]),
                put_frame("data frame of numbers as bool", [20.5], dtypes={"load0_emr": "bool"}),
                put_frame("data frame in another zone", [None, 21.5], tz="Asia/Tokyo"),
                _get("raw after the data frames", series),
                put(
                    "data with text",
                    "data",
                    {"start_datetime": "2026-07-01 08:00:00", "load0_emr": ["30", "off", 32.0]},
                ),
                put(
                    "data of text",
                    "data",
                    {"start_datetime": "2026-07-01 08:00:00", "load0_emr": ["off", "nan"]},
                ),
                _get("raw after the bodies", series),
                put("data of 50 minutes", "data", {"interval": "50 minutes", "load0_emr": [1.0]}),
                put(
                    "data of 900 seconds",
                    "data",
                    {
                        "start_datetime": "2026-07-03 08:00:00",
                        "interval": "900",
                        "load0_emr": [41.0, 42.0],
                    },
                ),
                put("data of -900 seconds", "data", {"interval": "-900", "load0_emr": [1.0]}),
                _get(
                    "raw after 900 seconds",
                    f"{series}&start_datetime=2026-07-03&end_datetime=2026-07-04",
                ),
                put("data of 22.5 s", "data", {"interval": "22.5 seconds", "load0_emr": [1.0]}),
                put(
                    "data without a known key",
                    "data",
                    {"start_datetime": "2026-07-01 00:00:00", "load9_emr": [1.0, 2.0]},
                ),
                put("overlapping energy", "samples", energy),
                _get(
                    "energy of the overlap",
                    "/v1/measurement/energy?key=pv_energy&start=2026-07-01T05:00:00Z"
                    "&end=2026-07-01T09:00:00Z&interval_seconds=1800",
                ),
                nowhere,
                Step("a time in UTC", "PUT", f"{value}2026-08-01T08:00:00&value=6"),
                put("series in UTC", "series?key=load0_emr", {"data": {"2026-08-01T09:00:00": 7}}),
                put(
                    "data in UTC", "data", {"start_datetime": "2026-08-01 10:00", "load0_emr": [8]}
                ),
                _get("raw in UTC", f"{series}&start_datetime=2026-08-01T09:00"),
            ),
        ),
        Scenario(
            "d/prediction_times",
            "Imported forecasts with times without an offset, which are local times of the "
            "location (Berlin, the host is in UTC), and reads and deletes with such bounds; "
            "an import on another time grid; imports that are rejected; a location without a "
            "time zone, which is UTC.",
            (
                Step("configure", "PUT", "/v1/config/load", json={"provider": "LoadImport"}),
                put_forecast(
                    "data frame",
                    {"data": {time: {"loadforecast_power_w": 1.5} for time in hours}},
                ),
                put_forecast(
                    "data",
                    {
                        "start_datetime": "2026-07-01 11:00:00",
                        "interval": "30 minutes",
                        "loadforecast_power_w": [1, "2.5", None, 4.0],
                    },
                ),
                _get("raw in local bounds", f"{forecast}&{day}"),
                _get(
                    "resampled in local bounds",
                    f"{forecast}&processing=resampled&interval=30%20minutes&{day}",
                ),
                _get("data frame in local bounds", f"{frame}&{day}"),
                _get("list in local bounds", f"{listed}&{day}"),
                _get("data frame of the index", f"{frame}&keys=date_time&{day}"),
                _get("data frame without an interval", f"{frame}&interval=0%20minutes&{day}"),
                _get("list without an interval", f"{listed}&interval=0%20minutes&{day}"),
                put_forecast(
                    "data on another grid",
                    {"start_datetime": "2026-07-01 11:00:00", "loadforecast_power_w": [7.0, 8.0]},
                ),
                Step(
                    "delete in local bounds",
                    "DELETE",
                    "/v1/prediction/range?key=loadforecast_power_w"
                    "&start_datetime=2026-07-01T09:00&end_datetime=2026-07-01T10:00",
                ),
                put_forecast(
                    "data frame of an unknown key",
                    {"data": {"2026-07-01T08:00:00": {"unknown_key": 1.0}}},
                ),
                put_forecast(
                    "data of an unknown key", {"start_datetime": "2026-07-01", "unknown_key": [1.0]}
                ),
                put_forecast(
                    "data of 7 minutes", {"interval": "7 minutes", "loadforecast_power_w": [1.0]}
                ),
                put_forecast(
                    "data of an unknown interval",
                    {"interval": "often", "loadforecast_power_w": [1.0]},
                ),
                put_forecast("data of text", {"loadforecast_power_w": ["much"]}),
                put_forecast(
                    "data frame of text",
                    {"data": {"2026-07-01T08:00:00": {"loadforecast_power_w": "much"}}},
                ),
                put_forecast(
                    "data with an unknown key besides",
                    {"loadforecast_power_w": [1.0], "loadforecastadjusted_power_w": [1.0, 2.0]},
                ),
                put_forecast("data of a number", {"loadforecast_power_w": 1.0}),
                put_forecast("data with a bad start", {"start_datetime": "noon", "x": [1.0]}),
                put_forecast("no data", {}),
                put_forecast("null", None),
                Step("no body", "PUT", load),
                put_forecast("data frame without rows", {"data": {}}),
                _get("raw after the rejected imports", f"{forecast}&{day}"),
                nowhere,
                put_forecast(
                    "data in UTC",
                    {"start_datetime": "2026-08-01 08:00", "loadforecast_power_w": [8.0, 9.0]},
                ),
                _get(
                    "data frame in UTC",
                    f"{frame}&start_datetime=2026-08-01T08:00&end_datetime=2026-08-01T10:00",
                ),
            ),
        ),
    ]


def _group_d() -> list[Scenario]:
    q = "%2B"
    readings = {f"2026-09-16T0{hour}:00:00+00:00": 1000.0 + 0.4 * hour for hour in range(8)}
    samples = [
        {
            "date_time": f"2026-09-16T0{hour}:00:00+00:00",
            "key": "grid_power_w",
            "value": 500.0 + 25.0 * hour,
        }
        for hour in range(8)
    ]
    battery_samples = [
        {
            "date_time": f"2026-09-16T0{hour}:00:00+00:00",
            "key": "bat_dc_power_w",
            "value": 900.0 + 50.0 * hour,
        }
        for hour in range(9)
    ]
    anchors = {
        "start": "2026-09-16T00:00:00+00:00",
        "end": "2026-09-16T08:00:00+00:00",
        "start_soc_percentage": 20.0,
        "soc_reference": "bms",
    }
    samples[3]["quality"] = {"status": "estimated"}
    samples[5]["value"] = None
    samples[5]["quality"] = {"status": "unavailable"}
    window = f"start=2026-09-16T00:00:00{q}00:00&end=2026-09-16T08:00:00{q}00:00"
    series = "/v1/measurement/series?key=load0_emr"
    prediction = {
        "pvforecast_ac_power": [float(10 * hour) for hour in range(48)],
        "pvforecast_dc_power": [float(11 * hour) for hour in range(48)],
    }
    start, end = f"2026-09-16T00:00:00{q}00:00", f"2026-09-16T08:00:00{q}00:00"
    m_series = "/v1/measurement/series?key=load0_emr"
    reads_settings = {
        "measurement": MEASUREMENT_SETTINGS,
        "devices": {"batteries": {"bat1": BATTERY}},
        "pvforecast": {
            "planes": [
                {
                    "peakpower": 5.0,
                    "surface_azimuth": 180.0,
                    "surface_tilt": 30.0,
                    "measurement_key": "pv1_power_w",
                    "curtailment_key": "pv1_curtailed",
                }
            ]
        },
    }
    status_a = {
        "type": "PowerMeasurement",
        "measurement_timestamp": "2026-09-16T10:00:00+02:00",
        "values": [{"commodity_quantity": "ELECTRIC.POWER.L1", "value": 1200.0}],
    }
    status_b = {
        **status_a,
        "values": [{"commodity_quantity": "ELECTRIC.POWER.L1", "value": -300.0}],
    }
    pv_samples = [
        {"date_time": f"2026-09-1{day_}T{hour:02d}:00:00+00:00", "key": "pv1_power_w", "value": v}
        for day_ in (4, 5)
        for hour, v in ((6, 120.0), (9, 2400.0), (12, 3900.0), (15, 1800.0), (18, 60.0))
    ]
    day = f"start_datetime=2026-09-16T11:00:00{q}02:00&end_datetime=2026-09-16T15:00:00{q}02:00"
    p_series = "/v1/prediction/series?key=pvforecast_ac_power"
    p_frame = "/v1/prediction/dataframe?keys=pvforecast_ac_power"
    p_listed = "/v1/prediction/list?key=pvforecast_ac_power"
    update_day = (
        f"start_datetime=2024-12-10T00:00:00{q}01:00&end_datetime=2024-12-11T00:00:00{q}01:00"
    )
    pv_day = f"start_datetime=2024-10-08T00:00:00{q}02:00&end_datetime=2024-10-09T00:00:00{q}02:00"
    update_settings = {
        "prediction": {"hours": 48},
        "elecprice": {"provider": "ElecPriceAkkudoktor"},
        "pvforecast": {
            "provider": "PVForecastAkkudoktor",
            "planes": [
                {
                    "peakpower": 5.0,
                    "surface_azimuth": 180.0,
                    "surface_tilt": 30.0,
                    "inverter_paco": 5000,
                }
            ],
        },
    }
    akkudoktor_prices = json.dumps(testdata("elecpriceforecast_akkudoktor_1.json")).encode("utf-8")
    akkudoktor_pv = json.dumps(testdata("pv_forecast_input_1.json")).encode("utf-8")
    return [
        Scenario(
            "d/measurement",
            "Measurements: configure keys and channels, put values singly, as series, as "
            "data frame, as data and as samples with quality, read them back raw and "
            "resampled in every offered form, as samples and energy, delete a range.",
            (
                Step("configure", "PUT", "/v1/config/measurement", json=MEASUREMENT_SETTINGS),
                _get("keys", "/v1/measurement/keys"),
                Step(
                    "value",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-15T22:00:00%2B00:00&key=load0_emr&value=999.5",
                ),
                Step(
                    "value as text",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-15T23:30:00Z&key=load0_emr&value=999.75",
                ),
                Step(
                    "series",
                    "PUT",
                    "/v1/measurement/series?key=load0_emr",
                    json={"data": readings, "dtype": "float64", "tz": "UTC"},
                ),
                _get("raw", series),
                _get(
                    "raw in a range",
                    f"{series}&start_datetime=2026-09-16T02:00:00Z&end_datetime=2026-09-16T05:00:00Z",
                ),
                _get("resampled", f"{series}&processing=resampled"),
                _get(
                    "resampled 30 minutes",
                    f"{series}&processing=resampled&interval=30%20minutes&start_datetime=2026-09-16T00:00:00Z&end_datetime=2026-09-16T04:00:00Z",
                ),
                _get(
                    "resampled first ffill",
                    f"{series}&processing=resampled&interval=2%20hours&resample_method=first&fill_method=ffill",
                ),
                _get(
                    "resampled interval mean strict",
                    f"{series}&processing=resampled&interval=1%20hour&resample_method=interval_mean&boundary=strict&start_datetime=2026-09-16T01:00:00Z&end_datetime=2026-09-16T06:00:00Z",
                ),
                _get(
                    "resampled aligned",
                    f"{series}&processing=resampled&interval=15%20minutes&align_to_interval=true&start_datetime=2026-09-16T01:07:00Z&end_datetime=2026-09-16T02:07:00Z",
                ),
                _get(
                    "resampled bfill without dropna",
                    f"{series}&processing=resampled&interval=45%20minutes&fill_method=bfill&dropna=false&start_datetime=2026-09-16T00:00:00Z&end_datetime=2026-09-16T03:00:00Z",
                ),
                Step(
                    "dataframe",
                    "PUT",
                    "/v1/measurement/dataframe",
                    json={
                        "data": {
                            "2026-09-16T08:00:00+00:00": {
                                "load0_emr": 1003.5,
                                "grid_import_emr": 50.0,
                            },
                            "2026-09-16T09:00:00+00:00": {
                                "load0_emr": 1004.0,
                                "grid_import_emr": 50.25,
                            },
                        },
                        "dtypes": {"load0_emr": "float64", "grid_import_emr": "float64"},
                        "tz": "UTC",
                        "datetime_columns": [],
                    },
                ),
                Step(
                    "data",
                    "PUT",
                    "/v1/measurement/data",
                    json={
                        "start_datetime": "2026-09-16T10:00:00+00:00",
                        "interval": "1 hour",
                        "grid_import_emr": [50.5, 51.0, None],
                    },
                ),
                _get("grid import", "/v1/measurement/series?key=grid_import_emr"),
                Step("samples", "PUT", "/v1/measurement/samples", json=samples),
                _get("samples back", f"/v1/measurement/samples?key=grid_power_w&{window}"),
                _get(
                    "energy",
                    f"/v1/measurement/energy?key=grid_power_w&{window}&interval_seconds=3600",
                ),
                _get(
                    "energy of a meter",
                    f"/v1/measurement/energy?key=load0_emr&{window}&interval_seconds=7200",
                ),
                _get("samples series", "/v1/measurement/series?key=grid_power_w"),
                Step(
                    "delete a range",
                    "DELETE",
                    "/v1/measurement/range?key=load0_emr&start_datetime=2026-09-16T02:00:00Z&end_datetime=2026-09-16T04:00:00Z",
                ),
                _get("after delete", series),
                Step("delete everything", "DELETE", "/v1/measurement/range?key=grid_import_emr"),
                Step("database save", "POST", "/v1/admin/database/save"),
                _get("database stats", "/v1/admin/database/stats"),
            ),
        ),
        Scenario(
            "d/battery_capacity",
            "Battery capacity from two SoC anchors and a DC power channel: estimate, store, "
            "read the stored estimate, a too small SoC change.",
            (
                Step(
                    "configure",
                    "PUT",
                    "/v1/config",
                    json={
                        "measurement": {
                            "channels": {
                                "bat_dc_power_w": {
                                    "quantity": "power",
                                    "unit": "W",
                                    "integration_method": "hold",
                                    "max_gap_seconds": 3600,
                                }
                            }
                        },
                        "devices": {
                            "batteries": {
                                "bat1": {
                                    **BATTERY,
                                    "capacity_estimation": {
                                        "power_key": "bat_dc_power_w",
                                        "positive_power": "charging",
                                    },
                                }
                            }
                        },
                    },
                ),
                Step("samples", "PUT", "/v1/measurement/samples", json=battery_samples),
                Step("estimate", "POST", "/v1/measurement/battery-capacity/bat1", json=anchors),
                Step(
                    "estimate and store",
                    "POST",
                    "/v1/measurement/battery-capacity/bat1",
                    json={**anchors, "store_estimate": True},
                ),
                _get("stored", "/v1/config/devices/batteries/bat1/capacity_estimate"),
                Step(
                    "too small a change",
                    "POST",
                    "/v1/measurement/battery-capacity/bat1",
                    json={**anchors, "start_soc_percentage": 90.0},
                ),
            ),
        ),
        Scenario(
            "d/household",
            "The household energy balance from typed power channels.",
            (
                Step(
                    "configure without topology",
                    "PUT",
                    "/v1/config/measurement",
                    json={
                        **MEASUREMENT_SETTINGS,
                        "household": {"inputs": [{"key": "grid_power_w", "role": "grid"}]},
                    },
                ),
                Step(
                    "configure",
                    "PUT",
                    "/v1/config/measurement",
                    json={
                        **MEASUREMENT_SETTINGS,
                        "household": {
                            "topology": "separate_ac",
                            "inputs": [{"key": "grid_power_w", "branch": "mains", "role": "grid"}],
                        },
                    },
                ),
                Step("samples", "PUT", "/v1/measurement/samples", json=samples),
                _get("household", f"/v1/measurement/household?{window}&interval_seconds=7200"),
            ),
        ),
        Scenario(
            "d/prediction",
            "Prediction data: enable the import provider, import 48 hourly values (they start "
            "at the start of the prediction, 08:00Z, the hour of the frozen instant), read "
            "them back as keys, series (raw and resampled), list and data frame, delete a "
            "range.",
            (
                Step(
                    "configure",
                    "PUT",
                    "/v1/config/pvforecast",
                    json={"provider": "PVForecastImport"},
                ),
                _get("enabled providers", "/v1/prediction/providers?enabled=true"),
                Step("import", "PUT", "/v1/prediction/import/PVForecastImport", json=prediction),
                _get("keys", "/v1/prediction/keys"),
                _get("series", "/v1/prediction/series?key=pvforecast_ac_power"),
                _get(
                    "series resampled",
                    "/v1/prediction/series?key=pvforecast_ac_power&processing=resampled&interval=2%20hours",
                ),
                _get("list", "/v1/prediction/list?key=pvforecast_ac_power"),
                _get(
                    "list 15 minutes",
                    "/v1/prediction/list?key=pvforecast_ac_power&interval=15%20minutes&start_datetime=2026-09-16T10:00:00%2B02:00&end_datetime=2026-09-16T12:00:00%2B02:00",
                ),
                _get(
                    "dataframe",
                    "/v1/prediction/dataframe?keys=pvforecast_ac_power&keys=pvforecast_dc_power&end_datetime=2026-09-16T16:00:00%2B02:00",
                ),
                Step(
                    "delete a range",
                    "DELETE",
                    "/v1/prediction/range?key=pvforecast_ac_power&start_datetime=2026-09-16T12:00:00%2B02:00&end_datetime=2026-09-16T14:00:00%2B02:00",
                ),
                _get(
                    "list after delete",
                    "/v1/prediction/list?key=pvforecast_ac_power&end_datetime=2026-09-16T16:00:00%2B02:00",
                ),
                Step(
                    "import as data frame",
                    "PUT",
                    "/v1/prediction/import/PVForecastImport",
                    json={
                        "data": {"2026-09-16T12:00:00+02:00": {"pvforecast_ac_power": 5.5}},
                        "dtypes": {"pvforecast_ac_power": "float64"},
                        "tz": "Europe/Berlin",
                    },
                ),
                _get(
                    "list after the data frame",
                    "/v1/prediction/list?key=pvforecast_ac_power&end_datetime=2026-09-16T16:00:00%2B02:00",
                ),
                Step("database save", "POST", "/v1/admin/database/save"),
            ),
        ),
        Scenario(
            "d/measurement_reads",
            "Measurement branches after valid set-up: one timestamp overwritten as value, "
            "series and data frame; a series without its key; a data frame with a failing "
            "column and the read after it; nulls in a raw read; linear and time fill; a DST "
            "fold with both offsets; deletes with one and an invalid bound; samples, energy "
            "and household with the default interval and edge windows; a capacity estimate "
            "with the bms reference; two actuators of one resource and a second status "
            "type; the adaptive PV forecast with a string and valid samples.",
            (
                Step("configure", "PUT", "/v1/config", json=reads_settings),
                Step(
                    "value",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-16T01:00:00Z&key=load0_emr&value=1000",
                ),
                Step(
                    "series over the value",
                    "PUT",
                    "/v1/measurement/series?key=load0_emr",
                    json={
                        "data": {
                            "2026-09-16T01:00:00+00:00": 1001.0,
                            "2026-09-16T02:00:00+00:00": None,
                            "2026-09-16T03:00:00+00:00": 1003.0,
                        },
                        "dtype": "float64",
                        "tz": "UTC",
                    },
                ),
                Step(
                    "data frame over the series",
                    "PUT",
                    "/v1/measurement/dataframe",
                    json={
                        "data": {"2026-09-16T03:00:00+00:00": {"load0_emr": 1003.5}},
                        "dtypes": {"load0_emr": "float64"},
                        "tz": "UTC",
                        "datetime_columns": [],
                    },
                ),
                _get("raw with nulls", f"{m_series}&dropna=false"),
                _get("raw", m_series),
                Step(
                    "series without its key",
                    "PUT",
                    "/v1/measurement/series",
                    json={
                        "data": {"2026-09-16T04:00:00+00:00": 1.0},
                        "dtype": "float64",
                        "tz": "UTC",
                    },
                ),
                Step(
                    "data frame with a failing column",
                    "PUT",
                    "/v1/measurement/dataframe",
                    json={
                        "data": {"2026-09-16T04:00:00+00:00": {"load0_emr": 1004.0, "nope": 1.0}},
                        "dtypes": {"load0_emr": "float64", "nope": "float64"},
                        "tz": "UTC",
                        "datetime_columns": [],
                    },
                ),
                _get("raw after the failing column", m_series),
                _get(
                    "linear fill",
                    f"{m_series}&processing=resampled&interval=30%20minutes&fill_method=linear"
                    "&start_datetime=2026-09-16T01:00:00Z&end_datetime=2026-09-16T04:00:00Z",
                ),
                _get(
                    "time fill",
                    f"{m_series}&processing=resampled&interval=20%20minutes&fill_method=time"
                    "&start_datetime=2026-09-16T01:00:00Z&end_datetime=2026-09-16T04:00:00Z",
                ),
                Step(
                    "a DST fold",
                    "PUT",
                    "/v1/measurement/series?key=grid_import_emr",
                    json={
                        "data": {
                            "2026-10-25T02:30:00+02:00": 10.0,
                            "2026-10-25T02:30:00+01:00": 11.0,
                            "2026-10-25T03:30:00+01:00": 12.0,
                        },
                        "dtype": "float64",
                        "tz": "Europe/Berlin",
                    },
                ),
                _get("the fold", "/v1/measurement/series?key=grid_import_emr"),
                Step(
                    "delete from a start",
                    "DELETE",
                    "/v1/measurement/range?key=grid_import_emr&start_datetime=2026-10-25T01:00:00Z",
                ),
                Step(
                    "delete to an end",
                    "DELETE",
                    "/v1/measurement/range?key=load0_emr&end_datetime=2026-09-16T02:00:00Z",
                ),
                Step(
                    "delete with a bad end",
                    "DELETE",
                    "/v1/measurement/range?key=load0_emr&end_datetime=later",
                ),
                _get("raw after the deletes", m_series),
                _get("fold after the delete", "/v1/measurement/series?key=grid_import_emr"),
                Step("samples", "PUT", "/v1/measurement/samples", json=samples),
                _get(
                    "energy with the default interval",
                    f"/v1/measurement/energy?key=grid_power_w&{window}",
                ),
                _get("household with the default interval", f"/v1/measurement/household?{window}"),
                _get(
                    "energy of a reversed window",
                    f"/v1/measurement/energy?key=grid_power_w&start={end}&end={start}",
                ),
                _get(
                    "energy without an end",
                    f"/v1/measurement/energy?key=grid_power_w&start={start}",
                ),
                _get(
                    "energy beyond the data",
                    f"/v1/measurement/energy?key=grid_power_w&start=2026-09-16T06:00:00{q}00:00&end=2026-09-16T10:00:00{q}00:00&interval_seconds=3600",
                ),
                Step(
                    "negative power",
                    "PUT",
                    "/v1/measurement/samples",
                    json=[
                        {
                            "date_time": "2026-09-16T08:00:00+00:00",
                            "key": "grid_power_w",
                            "value": -400.0,
                        }
                    ],
                ),
                _get(
                    "energy with negative power",
                    f"/v1/measurement/energy?key=grid_power_w&start=2026-09-16T06:00:00{q}00:00&end=2026-09-16T10:00:00{q}00:00&interval_seconds=3600",
                ),
                Step(
                    "capacity with the bms reference",
                    "POST",
                    "/v1/measurement/battery-capacity/bat1",
                    json={**anchors, "end_soc_percentage": 80.0},
                ),
                Step(
                    "status of actuator a",
                    "PUT",
                    "/v1/resource/status?resource_id=bat1&actuator_id=a",
                    json=status_a,
                ),
                Step(
                    "status of actuator b",
                    "PUT",
                    "/v1/resource/status?resource_id=bat1&actuator_id=b",
                    json=status_b,
                ),
                Step(
                    "older status of actuator a",
                    "PUT",
                    "/v1/resource/status?resource_id=bat1&actuator_id=a",
                    json={**status_a, "measurement_timestamp": "2026-09-16T09:00:00+02:00"},
                ),
                _get("status of a", "/v1/resource/status?resource_id=bat1&actuator_id=a"),
                _get("status of b", "/v1/resource/status?resource_id=bat1&actuator_id=b"),
                _get("status without actuator", "/v1/resource/status?resource_id=bat1"),
                Step(
                    "energy status",
                    "PUT",
                    "/v1/resource/status?resource_id=bat1",
                    json={**status_a, "type": "EnergyMeasurement"},
                ),
                _get("energy status back", "/v1/resource/status?resource_id=bat1"),
                Step("pv samples", "PUT", "/v1/prediction/pv-adaptive/samples", json=pv_samples),
                Step(
                    "pv samples with negative power",
                    "PUT",
                    "/v1/prediction/pv-adaptive/samples",
                    json=[{**pv_samples[0], "value": -1.0}],
                ),
                Step(
                    "pv samples of a wrong key",
                    "PUT",
                    "/v1/prediction/pv-adaptive/samples",
                    json=[{**pv_samples[0], "key": "nope"}],
                ),
                Step(
                    "pv samples with a bad flag",
                    "PUT",
                    "/v1/prediction/pv-adaptive/samples",
                    json=[{**pv_samples[0], "key": "pv1_curtailed", "value": 0.5}],
                ),
                _get("pv status", "/v1/prediction/pv-adaptive/status"),
                _get(
                    "pv comparisons",
                    "/v1/prediction/pv-adaptive/comparisons?days=30&limit=20000&since_ms=1",
                ),
                _get(
                    "pv comparisons with limit 0", "/v1/prediction/pv-adaptive/comparisons?limit=0"
                ),
                _get(
                    "pv comparisons beyond the limit",
                    "/v1/prediction/pv-adaptive/comparisons?limit=20001",
                ),
                _get("pv latest", "/v1/prediction/pv-adaptive/latest"),
            ),
        ),
        Scenario(
            "d/update",
            "Prediction updates with two enabled providers answered by fixtures (Akkudoktor "
            "prices of tests/testdata and the local PV forecast from generated weather, at the "
            "date of the prices): both update "
            "paths, cached and forced, the data they store; imports to an unknown provider, to "
            "a provider without import, with a null body, to a disabled provider without and "
            "with force_enable; then the load import enabled, a valid import read back, a "
            "failing import and the same values read again.",
            (
                Step("configure", "PUT", "/v1/config", json=update_settings),
                _get("enabled providers", "/v1/prediction/providers?enabled=true"),
                Step(
                    "update with a bad flag",
                    "POST",
                    "/v1/prediction/update/ElecPriceAkkudoktor?force_enable=bad",
                ),
                Step("update", "POST", "/v1/prediction/update"),
                _get("keys", "/v1/prediction/keys"),
                _get("prices", f"/v1/prediction/list?key=elecprice_marketprice_wh&{update_day}"),
                _get("pv", f"/v1/prediction/list?key=pvforecast_ac_power&{update_day}"),
                Step("update again", "POST", "/v1/prediction/update"),
                Step("forced update", "POST", "/v1/prediction/update?force_update=true"),
                Step(
                    "forced update of one provider",
                    "POST",
                    "/v1/prediction/update/ElecPriceAkkudoktor?force_update=true",
                ),
                Step("update of the other", "POST", "/v1/prediction/update/PVForecastAkkudoktor"),
                Step(
                    "import to an unknown provider",
                    "PUT",
                    "/v1/prediction/import/NoSuchProvider",
                    json={"elecprice_marketprice_wh": [0.1]},
                ),
                Step(
                    "import to a provider without import",
                    "PUT",
                    "/v1/prediction/import/ElecPriceAkkudoktor",
                    json={"elecprice_marketprice_wh": [0.1]},
                ),
                Step(
                    "import of null",
                    "PUT",
                    "/v1/prediction/import/LoadImport?force_enable=true",
                    json=None,
                ),
                Step(
                    "import to a disabled provider",
                    "PUT",
                    "/v1/prediction/import/LoadImport",
                    json={"loadforecast_power_w": [500.0, 600.0]},
                ),
                Step(
                    "import to a disabled provider, forced",
                    "PUT",
                    "/v1/prediction/import/LoadImport?force_enable=true",
                    json={"loadforecast_power_w": [500.0, 600.0]},
                ),
                *(
                    Step(
                        f"import of times to {provider}",
                        "PUT",
                        f"/v1/prediction/import/{provider}?force_enable=true",
                        json={"date_time": ["2026-09-16T08:00:00Z"]},
                    )
                    for provider in ("LoadImport", "PVForecastImport", "ElecPriceImport")
                ),
                _get(
                    "load of the disabled provider",
                    f"/v1/prediction/list?key=loadforecast_power_w&{update_day}",
                ),
                Step(
                    "enable the load import", "PUT", "/v1/config/load/provider", json="LoadImport"
                ),
                Step(
                    "import to the enabled provider",
                    "PUT",
                    "/v1/prediction/import/LoadImport",
                    json={"loadforecast_power_w": [500.0, 600.0, 700.0, 800.0]},
                ),
                _get("load", f"/v1/prediction/list?key=loadforecast_power_w&{update_day}"),
                Step(
                    "failing import",
                    "PUT",
                    "/v1/prediction/import/LoadImport",
                    json={"loadforecast_power_w": "many"},
                ),
                _get(
                    "load after the failure",
                    f"/v1/prediction/list?key=loadforecast_power_w&{update_day}",
                ),
                _get(
                    "prices at the end",
                    f"/v1/prediction/list?key=elecprice_marketprice_wh&{update_day}",
                ),
            ),
            now="2024-12-10T08:20:30.123456+00:00",
            fixtures=(
                Fixture("GET", AKKUDOKTOR_PRICES, body=akkudoktor_prices),
                _open_meteo("2024-12-10"),
            ),
        ),
        Scenario(
            "d/update_failure",
            "Updates of an enabled provider without a network, of one provider and of all, of a "
            "disabled provider and of one that is forced.",
            (
                Step(
                    "configure",
                    "PUT",
                    "/v1/config",
                    json={
                        "elecprice": {"provider": "ElecPriceAkkudoktor"},
                        "load": {
                            "provider": "LoadAkkudoktor",
                            "loadakkudoktor": {"loadakkudoktor_year_energy_kwh": 4000.0},
                        },
                    },
                ),
                Step("update", "POST", "/v1/prediction/update"),
                _get("load", f"/v1/prediction/list?key=loadforecast_power_w&{update_day}"),
                Step("failing provider", "POST", "/v1/prediction/update/ElecPriceAkkudoktor"),
                Step("other provider", "POST", "/v1/prediction/update/LoadAkkudoktor"),
                Step("disabled provider", "POST", "/v1/prediction/update/PVForecastAkkudoktor"),
                Step(
                    "disabled provider, forced",
                    "POST",
                    "/v1/prediction/update/LoadImport?force_enable=true",
                ),
            ),
            now="2024-12-10T08:20:30.123456+00:00",
            fixtures=NO_AKKUDOKTOR,
        ),
        Scenario(
            "d/update_pv",
            "The Akkudoktor PV forecast on a date of its fixture (tests/testdata, 2024-10-06 to "
            "2024-10-17), first of the local backend, the default, then of the remote service, "
            "whose hours replace the quarter hours: the update and the values it stores, read "
            "as a list and as a raw series.",
            (
                Step(
                    "configure",
                    "PUT",
                    "/v1/config",
                    json={"prediction": {"hours": 48}, "pvforecast": update_settings["pvforecast"]},
                ),
                Step("update", "POST", "/v1/prediction/update/PVForecastAkkudoktor"),
                _get("keys", "/v1/prediction/keys"),
                _get("pv", f"/v1/prediction/list?key=pvforecast_ac_power&{pv_day}"),
                _get("pv dc", f"/v1/prediction/list?key=pvforecast_dc_power&{pv_day}"),
                _get("pv raw", f"/v1/prediction/series?key=pvforecast_ac_power&{pv_day}"),
                Step(
                    "remote backend",
                    "PUT",
                    "/v1/config/pvforecast/akkudoktor/backend",
                    json="remote",
                ),
                Step(
                    "remote update",
                    "POST",
                    "/v1/prediction/update/PVForecastAkkudoktor?force_update=true",
                ),
                _get("remote pv", f"/v1/prediction/list?key=pvforecast_ac_power&{pv_day}"),
                _get("remote pv dc", f"/v1/prediction/list?key=pvforecast_dc_power&{pv_day}"),
                _get("remote pv raw", f"/v1/prediction/series?key=pvforecast_ac_power&{pv_day}"),
            ),
            now="2024-10-08T08:20:30.123456+00:00",
            fixtures=(
                Fixture("GET", AKKUDOKTOR_FORECAST, body=akkudoktor_pv),
                _open_meteo("2024-10-08"),
            ),
        ),
        Scenario(
            "d/prediction_reads",
            "Prediction reads after a valid import of hourly values, a delete of one hour "
            "(a real gap; the end of a range is exclusive) and an import of a null over a "
            "stored point (kept) and an off-grid value: bad start, end and interval on every "
            "form, a valid and an unknown key together, reversed bounds, every non-default "
            "processing parameter, deletes with one (an end inside the data), no and an "
            "invalid bound.",
            (
                Step(
                    "configure",
                    "PUT",
                    "/v1/config/pvforecast",
                    json={"provider": "PVForecastImport"},
                ),
                Step("import", "PUT", "/v1/prediction/import/PVForecastImport", json=prediction),
                Step(
                    "delete one hour",
                    "DELETE",
                    "/v1/prediction/range?key=pvforecast_ac_power&start_datetime=2026-09-16T12:00:00%2B02:00&end_datetime=2026-09-16T13:00:00%2B02:00",
                ),
                Step(
                    "import a null and an off-grid value",
                    "PUT",
                    "/v1/prediction/import/PVForecastImport",
                    json={
                        "data": {
                            "2026-09-16T13:00:00+02:00": {"pvforecast_ac_power": None},
                            "2026-09-16T13:20:00+02:00": {"pvforecast_ac_power": 333.0},
                        },
                        "dtypes": {"pvforecast_ac_power": "float64"},
                        "tz": "Europe/Berlin",
                    },
                ),
                _get("series raw around the gap", f"{p_series}&{day}"),
                _get("series with a bad start", f"{p_series}&start_datetime=soon"),
                _get("series with a bad end", f"{p_series}&end_datetime=later"),
                _get(
                    "series with a bad interval",
                    f"{p_series}&processing=resampled&interval=fortnight",
                ),
                _get("dataframe with a bad start", f"{p_frame}&start_datetime=soon"),
                _get("dataframe with a bad end", f"{p_frame}&end_datetime=later"),
                _get("dataframe with a bad interval", f"{p_frame}&interval=fortnight"),
                _get("list with a bad start", f"{p_listed}&start_datetime=soon"),
                _get("list with a bad end", f"{p_listed}&end_datetime=later"),
                _get("list with a bad interval", f"{p_listed}&interval=fortnight"),
                _get("dataframe with an unknown key", f"{p_frame}&keys=nope"),
                _get(
                    "list with reversed bounds",
                    "/v1/prediction/list?key=pvforecast_ac_power&start_datetime=2026-09-16T16:00:00%2B02:00&end_datetime=2026-09-16T12:00:00%2B02:00",
                ),
                _get("series raw with an interval", f"{p_series}&{day}&interval=2%20hours"),
                _get(
                    "series resampled, every parameter",
                    f"{p_series}&{day}&processing=resampled&interval=30%20minutes&fill_method=linear"
                    "&resample_method=interval_mean&dropna=false&boundary=strict&align_to_interval=true",
                ),
                _get(
                    "series resampled with time fill",
                    f"{p_series}&{day}&processing=resampled&interval=20%20minutes&fill_method=time",
                ),
                _get(
                    "dataframe from a start",
                    f"{p_frame}&start_datetime=2026-09-16T20:00:00%2B02:00&interval=2%20hours",
                ),
                _get(
                    "list with ffill and first",
                    f"{p_listed}&{day}&interval=30%20minutes&fill_method=ffill&resample_method=first&dropna=false",
                ),
                Step(
                    "delete from a start",
                    "DELETE",
                    "/v1/prediction/range?key=pvforecast_ac_power&start_datetime=2026-09-17T12:00:00%2B02:00",
                ),
                Step(
                    "delete to an end",
                    "DELETE",
                    "/v1/prediction/range?key=pvforecast_ac_power&end_datetime=2026-09-16T13:00:00%2B02:00",
                ),
                _get(
                    "series raw after the delete to an end",
                    f"{p_series}&start_datetime=2026-09-16T08:00:00%2B00:00&end_datetime=2026-09-16T14:00:00%2B00:00",
                ),
                Step(
                    "delete with a bad bound",
                    "DELETE",
                    "/v1/prediction/range?key=pvforecast_ac_power&start_datetime=soon",
                ),
                _get(
                    "list after the deletes",
                    "/v1/prediction/list?key=pvforecast_ac_power&start_datetime=2026-09-15T00:00:00%2B02:00&end_datetime=2026-09-19T00:00:00%2B02:00",
                ),
                Step(
                    "delete without bounds",
                    "DELETE",
                    "/v1/prediction/range?key=pvforecast_ac_power",
                ),
                _get("keys at the end", "/v1/prediction/keys"),
                _get(
                    "list at the end",
                    "/v1/prediction/list?key=pvforecast_ac_power&start_datetime=2026-09-15T00:00:00%2B02:00&end_datetime=2026-09-19T00:00:00%2B02:00",
                ),
            ),
        ),
    ]


BATTERY = {
    "profile_adjustment": {"nominal_capacity_wh": 8000, "max_charge_power_w": 5000},
    "charge_rates": [0.0, 0.25, 0.5, 0.75, 1.0],
    "min_soc_percentage": 10,
}
INVERTER = {"battery_id": "bat1", "profile_adjustment": {"nominal_power_w": 8000}}
# The devices of a configured run, from tests/test_planningrequestdevices.py (MANY_DEVICES).
DEVICES = {
    "batteries": {
        "bat1": {**BATTERY, "discharge_rates": [0.5, 1.0], "pv_charge_switchable": True},
        "bat2": {
            "profile_adjustment": {"nominal_capacity_wh": 5000, "max_charge_power_w": 3000},
            "charge_rates": [0.0, 0.5, 1.0],
            "levelized_cost_of_storage_amt_kwh": 0.05,
        },
    },
    "electric_vehicles": {
        "ev1": {
            "profile_adjustment": {"nominal_capacity_wh": 60000, "max_charge_power_w": 7000},
            "charge_rates": [0.0, 0.375, 0.5, 0.75, 1.0],
            "min_soc_percentage": 80,
        },
    },
    "inverters": {
        "inv1": INVERTER,
        "inv2": {"battery_id": "bat2", "profile_adjustment": {"nominal_power_w": 5000}},
    },
    "home_appliances": {"dishwasher": {"consumption_wh": 1500, "duration_h": 2}},
    "grid_connection": {
        "import_limit_w": 9000,
        "export_limit_w": 6000,
        "import_limit_penalty_eur_per_kwh": 20.0,
    },
}


def _forecasts() -> dict[str, list[float]]:
    """The four hourly forecast series of tests/testdata/genetic/optimize_input_1.json."""
    ems = testdata("genetic/optimize_input_1.json")["ems"]
    tariff = ems["einspeiseverguetung_euro_pro_wh"]
    pv = list(ems["pv_prognose_wh"])
    return {
        "pv_forecast_wh": pv,
        "total_load": list(ems["gesamtlast"]),
        "electricity_price_per_wh": list(ems["strompreis_euro_pro_wh"]),
        "feed_in_tariff_per_wh": list(tariff)
        if isinstance(tariff, list)
        else [float(tariff)] * len(pv),
    }


def _group_e() -> list[Scenario]:
    hourly = testdata("genetic0/optimize_input_1.json")
    settings = {
        "prediction": {"hours": 48},
        "optimization": {
            "horizon_hours": 24,
            "tail_horizon_hours": 0,
            "terminal_value_mode": "FIXED",
            "interval_sec": 3600,
        },
        "devices": {"batteries": {"bat1": BATTERY}, "inverters": {"inv1": INVERTER}},
    }
    forecasts = _forecasts()
    configured = {
        "prediction": {"hours": 48},
        "optimization": {
            "horizon_hours": 24,
            "tail_horizon_hours": 0,
            "terminal_value_mode": "FIXED",
            "interval_sec": 900,
        },
        "pvforecast": {"provider": "PVForecastImport"},
        "load": {"provider": "LoadImport"},
        "elecprice": {"provider": "ElecPriceImport"},
        "feedintariff": {"provider": "FeedInTariffImport"},
        "devices": DEVICES,
    }
    imports = (
        ("PVForecastImport", {"pvforecast_ac_power": forecasts["pv_forecast_wh"]}),
        ("LoadImport", {"loadforecast_power_w": forecasts["total_load"]}),
        ("ElecPriceImport", {"elecprice_marketprice_wh": forecasts["electricity_price_per_wh"]}),
        ("FeedInTariffImport", {"feed_in_tariff_wh": forecasts["feed_in_tariff_per_wh"]}),
    )
    compat = {
        "soc": {"bat1": 55.0},
        "forecasts": {
            "pv_prognose_wh": forecasts["pv_forecast_wh"],
            "gesamtlast": forecasts["total_load"],
            "strompreis_euro_pro_wh": forecasts["electricity_price_per_wh"],
            "einspeiseverguetung_euro_pro_wh": forecasts["feed_in_tariff_per_wh"],
        },
    }
    restricted = {
        "prediction": {"hours": 48},
        "optimization": {
            "horizon_hours": 12,
            "tail_horizon_hours": 12,
            "terminal_value_mode": "AUTO",
            "interval_sec": 3600,
        },
        "devices": {
            "batteries": {
                "bat1": {
                    **BATTERY,
                    "adapter_supports_discharge_limit": True,
                    "discharge_rates": [0.25],
                }
            },
            "inverters": {"inv1": INVERTER},
        },
    }
    # From midnight. The expensive peak at 22:00 is the first hour after the control horizon.
    peak = {
        "pv_forecast_wh": [0.0] * 48,
        "total_load": [450.0] * 22 + [4500.0] + [450.0] * 25,
        "electricity_price_per_wh": [0.00018] * 22 + [0.00045] + [0.00005] * 25,
        "feed_in_tariff_per_wh": [0.0] * 48,
    }
    results = (
        _get("plan", "/v1/energy-management/plan"),
        _get("solution", "/v1/energy-management/optimization/solution"),
        _get("ohmrakel42", "/v1/energy-management/optimization/solution/OHMRAKEL42"),
        _get("genetic", "/v1/energy-management/optimization/solution/GENETIC"),
        _get("genetic0", "/v1/energy-management/optimization/solution/GENETIC0"),
        _get("genetic pdf", "/v1/energy-management/optimization/solution/GENETIC/pdf"),
        _get("thermal plan", "/v1/energy-management/thermal-plan"),
        _get("health", "/v1/health", exclude=(PID,)),
    )
    return [
        Scenario(
            "e/run",
            "An optimization run end to end on one battery with one inverter, hourly over 24 "
            "hours, with the forecasts of tests/testdata/genetic/optimize_input_1.json in the "
            "run request: the plan, the solution in every format, the report, the status of "
            "the resources, a second run starting from the first plan.",
            (
                Step("configure", "PUT", "/v1/config", json=settings),
                Step(
                    "run",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"bat1": 55.0}, "forecasts": forecasts},
                ),
                *(step for step in results),
                _get("battery status", "/v1/resource/status?resource_id=bat1"),
                Step(
                    "run with a changed device",
                    "POST",
                    "/v1/energy-management/run",
                    json={
                        "soc": {"bat1": 30.0},
                        "forecasts": forecasts,
                        "changed_devices": ["bat1"],
                    },
                ),
                Step("plan after the second run", "GET", "/v1/energy-management/plan"),
            ),
        ),
        Scenario(
            "e/compatibility",
            "The configured compatibility run (POST /v1/optimize) on the same configuration "
            "with the German forecast names, then the solutions it publishes; a failing run "
            "(too short forecasts) and every result after it; a run without a body; a "
            "configured run after it and GENETIC0.",
            (
                Step("configure", "PUT", "/v1/config", json=settings),
                Step("optimize", "POST", "/v1/optimize", json=compat),
                *(
                    Step(
                        f"after optimize: {step.label}",
                        step.method,
                        step.target,
                        exclude=step.exclude,
                    )
                    for step in results
                ),
                Step(
                    "optimize with too short forecasts",
                    "POST",
                    "/v1/optimize",
                    json={"soc": {"bat1": 55.0}, "forecasts": {"pv_prognose_wh": [0.0]}},
                ),
                *(
                    Step(
                        f"after the failed optimize: {step.label}",
                        step.method,
                        step.target,
                        exclude=step.exclude,
                    )
                    for step in results
                ),
                Step("optimize without a body", "POST", "/v1/optimize"),
                Step(
                    "configured run after optimize",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"bat1": 40.0}, "forecasts": forecasts},
                ),
                _get(
                    "genetic0 after the run", "/v1/energy-management/optimization/solution/GENETIC0"
                ),
            ),
        ),
        Scenario(
            "e/restricted_discharge",
            "The compatibility run (POST /v1/optimize) with a battery that discharges with at "
            "most 25 % of its power: the search only permits or forbids the discharge, the "
            "energy left at the end is valued with the 25 % of the settings. A native run on "
            "the same inputs plans with the 25 %.",
            (
                Step("configure", "PUT", "/v1/config", json=restricted),
                Step("optimize", "POST", "/v1/optimize", json={"forecasts": peak}),
                _get("solution", "/v1/energy-management/optimization/solution"),
                Step("run", "POST", "/v1/energy-management/run", json={"forecasts": peak}),
                _get("solution of the run", "/v1/energy-management/optimization/solution"),
            ),
        ),
        Scenario(
            "e/configured",
            "A configured run from stored data: the four forecasts imported (hourly, 48 "
            "hours), the state of charge of bat1 measured, of the vehicle in the request; two "
            "batteries, a vehicle, two inverters, a dishwasher and a grid import limit, planned "
            "on 15-minute slots. Every result (the historical formats cannot show 15-minute "
            "plans); the status of two resources; a run with the vehicle changed; failing "
            "runs (a state of charge of an unknown device, an unknown changed device) and the "
            "plan after them.",
            (
                Step("configure", "PUT", "/v1/config", json=configured),
                *(
                    Step(
                        f"import {provider}", "PUT", f"/v1/prediction/import/{provider}", json=data
                    )
                    for provider, data in imports
                ),
                Step(
                    "measured soc",
                    "PUT",
                    "/v1/measurement/value?datetime=2026-09-16T08:15:00Z&key=bat1-soc-factor&value=0.6",
                ),
                Step("run", "POST", "/v1/energy-management/run", json={"soc": {"ev1": 10.0}}),
                *(step for step in results),
                _get("battery status", "/v1/resource/status?resource_id=bat1"),
                _get("vehicle status", "/v1/resource/status?resource_id=ev1"),
                Step(
                    "run with the vehicle changed",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"ev1": 30.0}, "changed_devices": ["ev1"]},
                ),
                _get("plan after the vehicle", "/v1/energy-management/plan"),
                Step(
                    "run with an unknown device",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"ev9": 30.0}},
                ),
                Step(
                    "run with an unknown changed device",
                    "POST",
                    "/v1/energy-management/run",
                    json={"changed_devices": ["ev9"]},
                ),
                _get("plan after the failures", "/v1/energy-management/plan"),
            ),
        ),
        Scenario(
            "e/sequence",
            "Planning over time, the clock moved by the control between the runs: health; "
            "a run an hour later; every result; a failing run (an unknown changed device) "
            "and one with too short forecasts an hour later, every result after them; a "
            "second successful run an hour later and every result; an hourly run "
            "(POST /optimize) and both reports, then a configured run and GENETIC0 again. "
            "Generation times, the last run, the instruction ids and the report show which "
            "run each answer comes from.",
            (
                Step("configure", "PUT", "/v1/config", json=settings),
                _get("health at the start", "/v1/health", exclude=(PID,)),
                _clock("one hour later", "2026-09-16T09:20:30.500000+00:00"),
                Step(
                    "run",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"bat1": 55.0}, "forecasts": forecasts},
                ),
                *(
                    Step(f"first: {s.label}", s.method, s.target, exclude=s.exclude)
                    for s in results
                ),
                _get("first: report", "/visualization_results.pdf"),
                _clock("two hours later", "2026-09-16T10:20:30.500000+00:00"),
                Step(
                    "run with an unknown changed device",
                    "POST",
                    "/v1/energy-management/run",
                    json={
                        "soc": {"bat1": 50.0},
                        "forecasts": forecasts,
                        "changed_devices": ["nope"],
                    },
                ),
                Step(
                    "run with too short forecasts",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"bat1": 50.0}, "forecasts": {"pv_forecast_wh": [0.0]}},
                ),
                *(
                    Step(f"after the failures: {s.label}", s.method, s.target, exclude=s.exclude)
                    for s in results
                ),
                _clock("three hours later", "2026-09-16T11:20:30.500000+00:00"),
                Step(
                    "second run",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"bat1": 30.0}, "forecasts": forecasts},
                ),
                *(
                    Step(f"second: {s.label}", s.method, s.target, exclude=s.exclude)
                    for s in results
                ),
                Step("hourly", "POST", "/optimize?start_hour=13", json=hourly),
                _get(
                    "genetic0 after hourly", "/v1/energy-management/optimization/solution/GENETIC0"
                ),
                _get(
                    "genetic pdf after hourly",
                    "/v1/energy-management/optimization/solution/GENETIC/pdf",
                ),
                _get("report after hourly", "/visualization_results.pdf"),
                Step(
                    "run after hourly",
                    "POST",
                    "/v1/energy-management/run",
                    json={"soc": {"bat1": 35.0}, "forecasts": forecasts},
                ),
                _get(
                    "genetic0 after the run", "/v1/energy-management/optimization/solution/GENETIC0"
                ),
                _get("report after the run", "/visualization_results.pdf"),
            ),
            environment=CONTROL,
        ),
    ]


def _group_f() -> list[Scenario]:
    prices = json.dumps(testdata("elecpriceforecast_akkudoktor_1.json")).encode("utf-8")
    pv = json.dumps(testdata("pv_forecast_input_1.json")).encode("utf-8")
    measured = [
        {"time": f"2024-12-09T{hour:02d}:00:00+01:00", "Last": 0.25 + 0.125 * (hour % 5)}
        for hour in range(24)
    ]
    # Local times of the location; the hour given twice counts with its last value.
    local = [
        {"time": f"2024-12-09T{hour:02d}:00:00", "Last": energy}
        for hour, energy in ((22, 0.5), (23, 1.5), (23, 1.0))
    ]
    hourly = testdata("genetic0/optimize_input_1.json")
    hourly2 = testdata("genetic0/optimize_input_2.json")
    plane = {
        "peakpower": 5.0,
        "surface_azimuth": 180.0,
        "surface_tilt": 30.0,
        "inverter_paco": 5000,
    }
    fees = {
        "provider": "ElecFeeFixed",
        "elecfeefixed": {
            "consumption_amt_kwh": {
                "windows": [
                    {"start_time": "00:00", "duration": "6 hours", "value": 0.1},
                    {"start_time": "06:00", "duration": "90 minutes", "value": 0.25},
                    {"start_time": "07:30", "duration": "4 hours", "value": None},
                ]
            },
            "consumption_percent_amt": {
                "windows": [{"start_time": "00:00", "duration": "24 hours", "value": 19.0}]
            },
        },
    }
    return [
        Scenario(
            "f/strompreis",
            "GET /strompreis with the Akkudoktor price answer of "
            "tests/testdata/elecpriceforecast_akkudoktor_1.json, at its date, then with fixed "
            "fees that change within an hour and have a window without a value.",
            (
                _get("strompreis", "/strompreis"),
                _get("config after", "/v1/config/elecprice"),
                _get("strompreis again", "/strompreis"),
                Step("fixed fees", "PUT", "/v1/config/elecfee", json=fees),
                _get("strompreis with fees", "/strompreis"),
            ),
            now="2024-12-10T08:20:30.123456+00:00",
            fixtures=(Fixture("GET", AKKUDOKTOR_PRICES, body=prices),),
        ),
        Scenario(
            "f/pvforecast",
            "GET /pvforecast with one configured plane, of the local backend with generated "
            "weather, then of the remote service with the answer of "
            "tests/testdata/pv_forecast_input_1.json, at its date.",
            (
                Step("configure", "PUT", "/v1/config/pvforecast", json={"planes": [plane]}),
                _get("pvforecast", "/pvforecast"),
                Step(
                    "remote backend",
                    "PUT",
                    "/v1/config/pvforecast/akkudoktor/backend",
                    json="remote",
                ),
                _get("remote pvforecast", "/pvforecast"),
            ),
            now="2024-10-08T08:20:30.123456+00:00",
            fixtures=(
                Fixture("GET", AKKUDOKTOR_FORECAST, body=pv),
                _open_meteo("2024-10-08"),
            ),
        ),
        Scenario(
            "f/load",
            "The legacy load predictions: POST /gesamtlast with a day of measured hourly "
            "energy and GET /gesamtlast_simple, then POST /gesamtlast with its measurement key "
            "in the configuration.",
            (
                Step(
                    "gesamtlast",
                    "POST",
                    "/gesamtlast",
                    json={"year_energy": 4000.0, "measured_data": measured, "hours": 48},
                ),
                _get("measurement after", "/v1/measurement/series?key=gesamtlast_emr"),
                _get("gesamtlast simple", "/gesamtlast_simple?year_energy=3500000"),
                Step(
                    "gesamtlast with a bad time",
                    "POST",
                    "/gesamtlast",
                    json={
                        "year_energy": 4000.0,
                        "measured_data": [{"time": "later", "Last": 1.0}],
                        "hours": 48,
                    },
                ),
                Step(
                    "gesamtlast without Last",
                    "POST",
                    "/gesamtlast",
                    json={
                        "year_energy": 4000.0,
                        "measured_data": [{"time": "2024-12-09T00:00:00+01:00"}],
                        "hours": 48,
                    },
                ),
                Step(
                    "measurement key",
                    "PUT",
                    "/v1/config/measurement/load_emr_keys",
                    json=["gesamtlast_emr"],
                ),
                Step(
                    "gesamtlast with the key",
                    "POST",
                    "/gesamtlast",
                    json={"year_energy": 4000.0, "measured_data": local, "hours": 48},
                ),
                _get("stored measurement", "/v1/measurement/series?key=gesamtlast_emr"),
                Step(
                    "gesamtlast that is not finite",
                    "POST",
                    "/gesamtlast",
                    json={
                        "year_energy": 4000.0,
                        "measured_data": [{"time": "2024-12-09T00:00:00", "Last": "inf"}],
                        "hours": 48,
                    },
                ),
                _get("measurement kept", "/v1/measurement/series?key=gesamtlast_emr"),
            ),
            now="2024-12-10T08:20:30.123456+00:00",
            fixtures=(Fixture("GET", AKKUDOKTOR_PRICES, body=prices),),
        ),
        Scenario(
            "f/optimize",
            "The hourly legacy optimization POST /optimize with the requests of "
            "tests/testdata/genetic0, with and without start hour, its report "
            "/visualization_results.pdf and the GENETIC0 solution.",
            (
                Step("optimize", "POST", "/optimize?start_hour=10&ngen=10", json=hourly),
                _get("report", "/visualization_results.pdf"),
                _get("genetic0", "/v1/energy-management/optimization/solution/GENETIC0"),
                Step("optimize second input", "POST", "/optimize", json=hourly2),
                _get("report of the second", "/visualization_results.pdf"),
                _get(
                    "genetic0 of the second", "/v1/energy-management/optimization/solution/GENETIC0"
                ),
                Step("optimize at hour 0", "POST", "/optimize?start_hour=0", json=hourly),
            ),
        ),
    ]


@functools.cache
def scenarios() -> tuple[Scenario, ...]:
    """All scenarios, in the order of their groups."""
    found = [
        *_group_a(),
        *_group_b(),
        *_group_c(),
        newendpoints.readiness(),
        newendpoints.reports(),
        newendpoints.no_reports(),
        *newendpoints.location(),
        *newendpoints.overview(),
        *_group_d(),
        *_naive_time_cases(),
        *_group_e(),
        *_group_f(),
    ]
    names = [scenario.name for scenario in found]
    if len(set(names)) != len(names):
        raise ValueError("a case name is used twice")
    return tuple(found)
