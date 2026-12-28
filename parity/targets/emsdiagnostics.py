"""Record ``core/emsdiagnostics.py`` and the choice of the failed runs that get a report.

``snapshot`` is the configuration of a report by section, ``report_text`` the file of a
report, ``listing`` the list of a folder with good, damaged and foreign files. ``diagnose``
runs ``EnergyManagement._diagnose_run`` on a sequence of failed and good runs and tells
which of them were saved; ``save_report`` is a stand-in there.
"""

import asyncio
import json
import re
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Optional
from unittest import mock
from uuid import UUID

from akkudoktoreos.config.config import ConfigEOS
from akkudoktoreos.core import ems, emsdiagnostics
from akkudoktoreos.core.emsdiagnostics import DiagnosticEvent
from akkudoktoreos.core.emsettings import EnergyManagementStage
from akkudoktoreos.optimization.forecast import (
    ForecastCoverage,
    ForecastCoverageError,
    ForecastCoverageWindow,
)
from akkudoktoreos.server.rest import legacysolution  # noqa: F401 - defines a rejection
from parity.case import Case
from parity.targets.configeos import world


def _with_subclasses(error: type[Exception]) -> list[type[Exception]]:
    """Return a class and everything ``except`` catches with it."""
    return [error, *(sub for child in error.__subclasses__() for sub in _with_subclasses(child))]


_KINDS: list[type[Exception]] = [RuntimeError, KeyError, ValueError]
for _expected in (*ems.PLANNING_REJECTIONS, ems.PredictionUpdateError):
    _KINDS += _with_subclasses(_expected)
ERRORS = {error.__name__: error for error in _KINDS}
RESOLVED = [
    "Starting energy management run.",
    "Starting energy management prediction update.",
    "Starting energy management optimization.",
    "Planning task resolved.",
]

ENVIRON = [["EOS_DIR", "<root>"], ["EOS_CONFIG_DIR", "<root>"]]

IMPORTS = {"import_file_path": "<root>/private.json", "import_json": '{"password":"private"}'}
WINDOW = {
    "start_time": "15:00",
    "duration": "2 hours",
    "day_of_week": "Montag",
    "locale": "de_AT",
}
WINDOWS = {"windows": [{**WINDOW, "value": 0.25}]}
BATTERY = {
    "profile_adjustment": {"nominal_capacity_wh": 8000, "max_charge_power_w": 5000},
    "charge_start_datetime": "2037-03-11T09:00:00+12:45",
    "min_soc_deadline_datetime": "2037-03-11T10:00:00.5+12:45",
}

# Every private and secret setting has a value.
SETTINGS: dict[str, Any] = {
    "general": {
        "latitude": 52.520008,
        "longitude": 13.404954,
        "timezone_override": "Pacific/Chatham",
        "data_output_subpath": "private-output",
    },
    "cache": {"subpath": "private-cache"},
    "ems": {"notify_url": "https://private-hook.local", "mode": "OPTIMIZATION"},
    "server": {"host": "127.0.0.1", "port": 42501, "eosdash_port": 42502},
    "elecfee": {
        "provider": "ElecFeeFixed",
        "elecfeefixed": {"consumption_amt_kwh": WINDOWS, "feedin_percent_amt": WINDOWS},
        "elecfeeimport": IMPORTS,
    },
    "elecprice": {
        "elecpricefixed": {"elecprice_marketprice_amt_kwh": WINDOWS},
        "elecpriceimport": IMPORTS,
        "energycharts": {"bidding_zone": "SE4"},
        "smard": {"region": "AT"},
        "tibber": {"access_token": "private-token", "home_id": "private-home"},
    },
    "feedintariff": {
        "feedintariffimport": IMPORTS,
        "energycharts": {"bidding_zone": "NO2"},
        "dvhubonline": {"base_url": "https://private-tariff.local", "zone": "private-zone"},
        "feedintarifffixed": {"feed_in_tariff_amt_kwh": WINDOWS},
    },
    "eosdash": {
        "plan": {"alias": {"grid": "private"}, "device_alias": {"bat1": "private-battery"}}
    },
    "load": {"loadimport": IMPORTS, "vrm": {"site_id": 9152001, "token": "private-load-token"}},
    "presence": {
        "absences": [
            {
                "start": "2037-03-12T09:13:28+12:45",
                "end": "2037-03-19T12:36:25+12:45",
                "label": "private-travel",
            }
        ]
    },
    "pvforecast": {
        "pvforecastimport": IMPORTS,
        "homeassistant": {
            "base_url": "https://private-forecast.local",
            "token": "private-forecast-token",
            "entity_id": "sensor.private_forecast",
        },
        "planes": [{"name": "private-plane", "userhorizon": [22.765432], "peakpower": 5.0}],
        "pvnode": {"api_key": "private-pvnode-key", "site_id": "private-pvnode-site"},
        "solcast": {"api_key": "private-solcast-key", "site_id": "private-solcast-site"},
        "vrm": {"site_id": 9152002, "token": "private-pv-token"},
        "forecastsolar": {"api_key": "private-forecastsolar-key"},
    },
    "weather": {"weatherimport": IMPORTS},
    "devices": {
        "batteries": {"bat1": BATTERY},
        "electric_vehicles": {"ev1": BATTERY},
        "home_appliances": {
            "dishwasher": {
                "consumption_wh": 1000,
                "duration_h": 2,
                "earliest_start_datetime": "2037-03-11T13:00:00+12:45",
                "deadline_datetime": "2037-03-11T14:00:00+12:45",
                "time_windows": {"windows": [WINDOW]},
                "cycle_time_windows": {"windows": [{**WINDOW, "value": 0}]},
            }
        },
        "heat_sources": {
            "hp1": {
                "kind": "heat_pump",
                "max_electric_power_w": 3000,
                "heat_pump": {
                    "custom_profile": {
                        "profile_id": "test-profile",
                        "heat_pump_type": "air_to_water",
                        "thermal_max_points": [
                            {
                                "outdoor_temperature_c": 7,
                                "delivery_temperature_c": 35,
                                "thermal_power_w": 4000,
                            }
                        ],
                        "operating_points": [
                            {
                                "outdoor_temperature_c": 7,
                                "delivery_temperature_c": 35,
                                "thermal_power_w": 4000,
                                "electric_power_w": 1000,
                                "point_id": "test",
                                "source": "private-operating-source",
                            }
                        ],
                        "provenance": {
                            "source": "private-profile-source",
                            "quality": "user_supplied",
                            "source_sha256": "a1b2" * 16,
                            "assumptions": ["private-assumption"],
                        },
                    },
                },
            },
        },
    },
}
ADAPTERS: dict[str, Any] = {
    "adapter": {
        "homeassistant": {
            "base_url": "https://private-ha.local",
            "token": "private-ha-token",
            "config_entity_ids": {"private-setting": "sensor.private-config"},
            "load_emr_entity_ids": ["sensor.private-load"],
            "grid_export_emr_entity_ids": ["sensor.private-export"],
            "grid_import_emr_entity_ids": ["sensor.private-import"],
            "pv_production_emr_entity_ids": ["sensor.private-pv"],
            "device_measurement_entity_ids": {"private-device": "sensor.private-power"},
            "device_instruction_entity_ids": ["sensor.eos_private-instruction"],
            "solution_entity_ids": ["sensor.eos_private-solution"],
        },
        "mqtt": {
            "host": "private-broker.local",
            "port": 42503,
            "username": "private-user",
            "password": "private-mqtt-password",
            "base_topic": "private-topic",
            "discovery_prefix": "private-discovery",
        },
        "nodered": {"host": "127.0.0.1", "port": 42504},
    }
}
# Not in the snapshot whole, or without a private setting.
SECTIONS = (
    "general cache database ems logging utils measurement server optimization prediction "
    "elecfee elecprice feedintariff eosdash load presence pvforecast weather thermal devices"
)


def _config(settings: str, root: str) -> ConfigEOS:
    config = ConfigEOS()
    config.merge_settings_from_dict(json.loads(settings.replace("<root>", root)))
    return config


def snapshot(settings: str, section: str) -> Optional[str]:
    """Return a section of the settings in a report as JSON, None if it has no section."""
    with world(ENVIRON, {"private.json": "{}"}, []) as root:
        shown = emsdiagnostics._config_snapshot(_config(settings, root))
        return json.dumps(shown[section]) if section in shown else None


def _coverage(counts: Optional[list[int]]) -> Optional[ForecastCoverage]:
    if counts is None:
        return None
    return ForecastCoverage(
        control=ForecastCoverageWindow(*counts[:5]), tail=ForecastCoverageWindow(*counts[5:])
    )


def report_text(stage: str, error: str, events: list[str], coverage: Optional[list[int]]) -> str:
    """Return the file of a report with ``*`` for what differs by run and machine."""
    with world(ENVIRON, {}, []) as root:
        config = _config("{}", root)
        identifier = emsdiagnostics.save_report(
            ERRORS[error]("password=hunter2"),
            [DiagnosticEvent(event) for event in events],
            stage=EnergyManagementStage(stage),
            config=config,
            forecast_coverage=_coverage(coverage),
        )
        folder = Path(str(config.general.data_output_path)) / "ems-reports"
        text = (folder / f"{identifier}.json").read_text()
    text = re.sub(r'"(report_id|timestamp|eos|python|os|os_release)": "[^"]*"', r'"\1": "*"', text)
    return re.sub(r'  "config": \{\n.*?\n  \},\n', '  "config": *\n', text, flags=re.DOTALL)


def listing(files: dict[str, str]) -> list[list[str]]:
    """Return id and time of the reports of a folder with the files."""
    named = {f"output/ems-reports/{name}": text for name, text in files.items()}
    with world(ENVIRON, named, []) as root:
        reports = emsdiagnostics.list_reports(Path(root) / "output")
        return [list(report.model_dump(mode="json").values()) for report in reports]


def diagnose(runs: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Return which runs were saved, with their coverage, and whether the error has an id."""
    result: list[dict[str, Any]] = []
    config = SimpleNamespace()
    run = SimpleNamespace(
        stage=lambda: EnergyManagementStage.OPTIMIZATION,
        config=config,
    )

    async def attempt(step: dict[str, Any]) -> dict[str, Any]:
        saved: list[bool] = []

        def save(*args: Any, forecast_coverage: Any, **kwargs: Any) -> UUID:
            saved.append(forecast_coverage is not None)
            if step.get("unwritable"):
                raise OSError("no space")
            return UUID(int=1)

        error: Optional[Exception] = None
        if step["error"] == "ForecastCoverageError":
            coverage = _coverage(step["coverage"])
            error = ForecastCoverageError("gap", lambda: coverage)  # type: ignore[arg-type,return-value]
        elif step["error"] is not None:
            error = ERRORS[step["error"]]("text")
        with mock.patch.object(ems, "save_report", save):
            try:
                async with ems.EnergyManagement._diagnose_run(
                    run,  # type: ignore[arg-type]
                    periodic=step["scheduled"],
                ) as events:
                    events.extend(DiagnosticEvent(event) for event in step["events"])
                    if error is not None:
                        raise error
            except Exception as raised:
                if raised is not error:
                    raise
        named = error is not None and emsdiagnostics.report_id_of(error) is not None
        return {"saved": bool(saved), "coverage": saved == [True], "id": named}

    ems.EnergyManagement._reported_forecast_gap = None
    try:
        for step in runs:
            result.append(asyncio.run(attempt(step)))
    finally:
        ems.EnergyManagement._reported_forecast_gap = None
    return result


def _run(
    error: Optional[str],
    *,
    scheduled: bool = True,
    resolved: bool = False,
    coverage: Optional[list[int]] = None,
    unwritable: bool = False,
) -> dict[str, Any]:
    step: dict[str, Any] = {
        "error": error,
        "scheduled": scheduled,
        "events": RESOLVED if resolved else RESOLVED[:3],
    }
    if coverage is not None:
        step["coverage"] = coverage
    if unwritable:
        step["unwritable"] = True
    return step


TAIL = [2, 2, 0, 2, 2]


def _gap(pv: int = 4, load: int = 4, price: int = 4, tariff: int = 4, **kwargs: Any) -> Any:
    return _run("ForecastCoverageError", coverage=[4, pv, load, price, tariff, *TAIL], **kwargs)


def _runs() -> dict[str, list[dict[str, Any]]]:
    calls = {
        f"{name}, {'resolved' if resolved else 'not resolved'}, "
        f"{'scheduled' if scheduled else 'asked for'}": [
            _run(name, scheduled=scheduled, resolved=resolved)
        ]
        for name in ERRORS
        for resolved in (False, True)
        for scheduled in (False, True)
    }
    calls |= {
        "no failure": [_run(None)],
        "gap, asked for": [_gap(3, scheduled=False)],
        "gap, resolved": [_gap(3, resolved=True)],
        "same gap again, with other counts": [_gap(3), _gap(3), _gap(2)],
        "another series": [_gap(3), _gap(3, 2), _gap(4, 2), _gap(4, 4, 0, 0), _gap(4, 4, 0, 0)],
        "no series short": [_gap(), _gap(), _run(None), _gap()],
        "again after a good run": [_gap(3), _run(None), _gap(3)],
        "again after another failure": [_gap(3), _run("RuntimeError"), _gap(3)],
        "again after wrong input": [_gap(3), _run("ValueError"), _gap(3)],
        "again after a rejection": [_gap(3), _run("PlanningRejection"), _gap(3)],
        "a run asked for in between": [
            _gap(3),
            _run(None, scheduled=False),
            _run("RuntimeError", scheduled=False),
            _gap(3, scheduled=False),
            _gap(3),
        ],
        "not saved is tried again": [_gap(3, unwritable=True), _gap(3), _gap(3)],
        "not saved": [_run("RuntimeError", unwritable=True), _run("RuntimeError")],
    }
    return calls


def _listings() -> dict[str, dict[str, str]]:
    def name(number: int) -> str:
        return str(UUID(int=number))

    def report(number: int, timestamp: Any, **more: Any) -> str:
        return json.dumps({"report_id": name(number), "timestamp": timestamp, **more})

    times = {
        "UTC": "2026-12-24T12:00:00Z",
        "offset": "2026-12-24T12:00:00.123456+05:45",
        "date alone": "2026-12-24",
        "week date": "2026-W52-4T12:00:00+00:00",
        "time alone": "06:45",
        "no zone": "2026-12-24T12:00:00",
        "blank": "2026-12-24 12:00+01",
        "past the last year": "9999-12-31T23:59:59-01:00",
        "before the first year": "0001-01-01T00:00:00+01:00",
        "number": 1766577600,
        "null": None,
        "empty": "",
    }
    calls = {
        f"time: {label}": {f"{name(1)}.json": report(1, text)} for label, text in times.items()
    }
    good = "2026-12-24T12:00:00Z"
    calls |= {
        "no files": {},
        "newest first": {
            f"{name(1)}.json": report(1, "2026-12-23T12:00:00Z"),
            f"{name(2)}.json": report(2, "2026-12-24T13:30:00+01:00"),
            f"{name(3)}.json": report(3, good, config="anything"),
        },
        "other names": {
            "other.json": report(1, good),
            f"{name(1)}.txt": report(1, good),
            f"{name(1)}": report(1, good),
            f"{UUID(int=0xABC)}.json".upper(): report(0xABC, good),
            f"{UUID(int=2).hex}.json": report(2, good),
            f"{{{name(3)}}}.json": report(3, good),
        },
        "damaged": {
            f"{name(1)}.json": "broken",
            f"{name(2)}.json": "",
            f"{name(3)}.json": "[]",
            f"{name(4)}.json": json.dumps({"timestamp": good}),
            f"{name(5)}.json": json.dumps({"report_id": name(5)}),
            f"{name(6)}.json": json.dumps({"report_id": 6, "timestamp": good}),
            f"{name(7)}.json": report(8, good),
            f"{name(9)}.json": json.dumps({"report_id": UUID(int=9).hex, "timestamp": good}),
        },
    }
    return calls


def record() -> list[Case]:
    """Record the content, the list and the choice of the reports."""
    settings = Case(
        "emsdiagnostics/snapshot",
        snapshot,
        "Each section of the settings in a report, with a value for every private and secret "
        "setting and with the defaults.",
    )
    for name in SECTIONS.split():
        settings.call(f"{name}: every private setting", json.dumps(SETTINGS), name)
        settings.call(f"{name}: defaults", "{}", name)

    adapter = Case(
        "emsdiagnostics/snapshot_adapter",
        snapshot,
        "The settings of the adapters in a report, with every private and secret one and with "
        "the defaults.",
    )
    adapter.call("every private setting", json.dumps(ADAPTERS), "adapter")
    adapter.call("defaults", "{}", "adapter")

    text = Case(
        "emsdiagnostics/report_text",
        report_text,
        "The file of a report: keys, order, indentation, and what is left out.",
    )
    events = [event.value for event in DiagnosticEvent]
    text.call("before planning", "DATA_AQUISITION", "KeyError", events[:2], None)
    text.call("planning", "OPTIMIZATION", "ValueError", [*RESOLVED, events[6]], None)
    text.call(
        "gap", "OPTIMIZATION", "RuntimeError", [*RESOLVED[:3], events[6]], [4, 3, 3, 4, 4, *TAIL]
    )
    text.call("no events", "IDLE", "RuntimeError", [], None)
    text.call("all events", "CONTROL_DISPATCH", "RuntimeError", events, None)

    lists = Case(
        "emsdiagnostics/listing",
        listing,
        "The list of a folder: times in every form, other files, damaged reports.",
    )
    for label, files in _listings().items():
        lists.call(label, files)

    choice = Case(
        "emsdiagnostics/diagnose",
        diagnose,
        "Which failed runs of a sequence get a report, by error, progress and schedule.",
    )
    for label, runs in _runs().items():
        choice.call(label, runs)
    return [settings, adapter, text, lists, choice]
