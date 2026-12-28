"""Golden scripts for measurement history, quality, energy and file persistence."""

import asyncio
import json
from types import SimpleNamespace
from typing import Any

import numpy as np
import pandas as pd

from akkudoktoreos.measurement.energy import EnergyInterval
from akkudoktoreos.measurement.measurement import (
    Measurement,
    MeasurementCommonSettings,
    MeasurementDataRecord,
)
from akkudoktoreos.measurement.quality import MeasurementSample
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity.case import Case
from parity.datastandin import decode, encode, error, stand_ins
from parity.logcapture import messages
from parity.targets.datasequence import FALL, SPRING, _ctx, _quiet, _utc, dt, dur, fresh
from parity.targets.datetimeutil import _bundled_zone_data, _context, _frozen_clock


def _rows(rows: list[EnergyInterval]) -> list[Any]:
    return [
        [
            r.start.timestamp(),
            r.end.timestamp(),
            r.energy_wh,
            r.observed_energy_wh,
            r.coverage_seconds,
            r.coverage_status,
            list(r.methods),
            list(r.flags),
            [[a.timestamp(), b.timestamp()] for a, b in r.coverage_ranges],
        ]
        for r in rows
    ]


async def _apply(m: Measurement, op: list[Any]) -> Any:  # noqa: PLR0911, PLR0912, PLR0915
    name, a = op[0], decode(op[1:])
    if name == "samples":
        return await m.import_samples([MeasurementSample.model_validate(s) for s in a[0]])
    if name == "insert":
        return await m.insert_by_datetime(MeasurementDataRecord.model_validate(a[0]))
    if name == "get":
        return encode(await m.get_samples(*a[:3], max_samples=a[3]))
    if name == "period":
        period = await m.keys_common_period(a[0], "test")
        return None if period is None else encode([period.first, period.last, period.last_key])
    if name in ("keys_first_datetime", "keys_last_datetime", "keys_valid_datetimes"):
        return encode(dict(sorted((await getattr(m, name)(*a)).items())))
    if name == "energy":
        return _rows(await m.energy_intervals(*a))
    if name == "balance":
        return [[k, _rows(v)] for k, v in (await m.household_intervals(*a)).items()]
    if name == "load_total":
        return encode(await m.load_total_kwh(*a))
    if name == "meters":
        return encode(await m.meter_energy_kwh(*a))
    if name == "keys":
        return [m.record_keys, m.record_keys_writable]
    if name == "keep":
        return encode(m.db_keep_datetime())
    if name == "warnings":
        return sorted(m._reported_warnings)
    if name == "save":
        return await m.save()
    if name == "file":
        path = m._measurement_file_path()
        return path.read_text(encoding="utf-8") if path else None
    if name == "restore":
        path = m._measurement_file_path() if a else None
        if path:
            path.write_text(a[0], encoding="utf-8")
        return await m.load()
    if name == "clear":
        await m.delete_by_datetime()
        return None
    if name == "compact":
        return await m.db_compact()
    if name == "import":
        return await m.import_from_json(a[0])
    if name == "series":
        index = pd.DatetimeIndex([to_datetime(d, in_timezone="UTC") for d in a[1]])
        return await m.key_from_series(a[0], pd.Series(a[2], index=index))
    if name == "latest":
        return await m.latest_reading(*a)
    if name == "channel":
        return encode(m.measurement_channel(a[0]).model_dump())
    if name == "files":
        path = m._measurement_file_path()
        return sorted(f.name for f in path.parent.iterdir()) if path else None
    raise ValueError(name)


async def _exercise(ops: list[list[Any]]) -> list[Any]:
    Measurement.reset_instance()
    try:
        m = Measurement()
        results = []
        for op in ops:
            try:
                results.append({"ok": await _apply(m, op)})
            except Exception as exc:  # noqa: BLE001 - record each outcome
                results.append(error(exc))
        results.append({"state": encode(await m.to_dict_async())})
        return results
    finally:
        Measurement.reset_instance()


def _with_sensors(setup: dict[str, Any]) -> dict[str, Any]:
    """``config.thermal`` and ``config.devices.heat_sources`` of ``[key, quantity]`` lists."""
    zones, sources = (dict(setup["sensors"][name]) for name in ("thermal", "heat_sources"))
    return {
        **setup,
        "measurement_keys": [*setup.get("measurement_keys", []), *sources],
        "thermal": SimpleNamespace(measurement_quantities=zones, measurement_keys=list(zones)),
        "heat_sources": {"pump": SimpleNamespace(measurement_quantities=sources)},
    }


def run(ctx: dict[str, Any], setup: dict[str, Any], ops: list[list[Any]]) -> list[Any]:
    """Run a measurement script with actual validated settings. The last item is the log."""
    settings = MeasurementCommonSettings.model_validate(setup["measurement"])
    if "sensors" in setup:
        setup = _with_sensors(setup)
    with _context(ctx), stand_ins(setup, settings) as config, messages() as logged:
        results = asyncio.run(_exercise(ops))
        folder = str(config.general.data_folder_path)
    entries = [[*entry[:2], entry[2].replace(folder, "<folder>")] for entry in logged]
    return [*results, entries]


def _settings() -> dict[str, Any]:
    return {
        "timezone": "Europe/Berlin",
        "measurement_keys": ["battery_soc"],
        "data_folder": True,
        "measurement": {
            "load_emr_keys": ["meter", "aux"],
            "historic_hours": 168,
            "emr_max_gap_seconds": 5400,
            "channels": {
                "watts": {
                    "quantity": "power",
                    "unit": "W",
                    "integration_method": "linear",
                    "max_gap_seconds": 3600,
                },
                "presence": {"quantity": "presence", "unit": "1"},
                "heat": {"quantity": "temperature", "unit": "degC"},
                "ev": {
                    "quantity": "interval_energy",
                    "unit": "Wh",
                    "interval_seconds": 1800,
                    "timestamp_reference": "start",
                },
            },
            "household": {
                "topology": "direct",
                "inputs": [
                    {"key": "meter", "branch": "ac", "role": "site"},
                    {"key": "ev", "branch": "car", "role": "ev"},
                    {"key": "watts", "branch": "heater", "role": "device", "polarity": -1},
                ],
            },
        },
    }


def _script(base: str) -> list[list[Any]]:
    def at(sec: int) -> dict[str, Any]:
        return dt(_utc(base, sec))

    samples = []
    rng = np.random.default_rng(42)
    for i in range(13):
        for k, v in (
            ("meter", 10 + i * 0.25),
            ("aux", 20 + i * 0.5),
            ("watts", float(rng.uniform(-900, 1700))),
            ("ev", 300.0),
        ):
            if (i == 6 and k == "meter") or (i in (2, 3) and k == "aux"):
                continue
            quality: dict[str, Any] = {}
            if k == "meter" and i == 5:
                quality = {"reset": True}
            if i == 8 and k == "aux":
                quality = {"generation": "new"}
            if k == "watts" and i in (0, 1, 7):
                quality = {"status": {0: "invalid", 1: "estimated", 7: "unavailable"}[i]}
            samples.append(
                {
                    "date_time": at(i * 1800),
                    "key": k,
                    "value": None if i == 3 and k == "watts" else v,
                    "quality": quality,
                }
            )
    keys = ["meter", "aux", "watts"]
    start, end = at(0), at(21600)
    ops: list[list[Any]] = [
        ["keys"],
        ["keep"],
        ["restore"],
        ["load_total"],
        ["period", keys],
        ["warnings"],
        ["samples", list(reversed(samples))],
        ["samples", [{"date_time": at(45), "key": "presence", "value": 1}]],
        [
            "samples",
            [
                {"date_time": at(45), "key": "presence", "value": 0},
                {"date_time": at(90), "key": "presence", "value": 2},
            ],
        ],
        ["samples", [{"date_time": at(45), "key": "unknown", "value": 1}]],
        ["get", "presence", start, end, 100],
        ["get", "watts", start, end, 100],
        ["get", "meter", start, end, 2],
        ["get", "meter", start, end, 0],
        ["get", "meter", end, start, 10],
        ["keys_first_datetime", keys],
        ["keys_last_datetime", keys],
        ["keys_valid_datetimes", keys, start, end],
        ["period", keys],
        ["period", ["presence"]],
        ["period", []],
        ["warnings"],
        ["load_total"],
        ["load_total", start, at(20700), dur(900)],
        ["meters", keys, start, end, dur(3600)],
        ["meters", keys, start, end, dur(1.5)],
        ["meters", keys, start, start, dur(900)],
        ["load_total", end, start, dur(900)],
        ["load_total", start, end, dur(0)],
        ["balance", start, end, 3600],
        ["balance", at(720), at(11200), 1800],
        ["compact"],
        ["save"],
        ["file"],
        ["clear"],
        ["restore"],
        ["get", "watts", start, end, 15],
        [
            "restore",
            '{"records":[{"date_time":"2023-01-01T00:00Z","meter":5},{"date_time":"bad"}]}',
        ],
        ["insert", {"date_time": start, "sample_quality": {"meter": {"generation": "G"}}}],
        [
            "samples",
            [{"date_time": start, "key": "ev", "value": 12.5, "quality": {"status": "invalid"}}],
        ],
        ["get", "meter", start, at(60), 2],
        ["get", "watts", start, at(60), 2],
        [
            "import",
            json.dumps({"start_datetime": base, "meter": [4.5, 6.7], "sample_quality": [3, 4]}),
        ],
    ]
    for key in [*keys, "ev", "heat", "battery_soc", "bad"]:
        ops.extend([["energy", key, start, end, 900], ["energy", key, at(135), at(3888), 1200]])
    ops.extend(
        [
            ["energy", "meter", start, start, 900],
            ["energy", "meter", start, end, 0],
            ["energy", "meter", start, end, 1],
            ["energy", "meter", start, at(32 * 86400), 900],
            ["samples", [{"date_time": at(90), "key": "ev", "value": 10.0}]],
            ["energy", "ev", start, end, 900],
        ]
    )
    return ops


def _overlap_script(base: str) -> list[list[Any]]:
    """Interval readings that overlap, also with a reading outside the read context."""

    def at(sec: float) -> dict[str, Any]:
        return dt(_utc(base, sec))

    samples = [
        {"date_time": at(t), "key": key, "value": value}
        for key, shift in (("start", 0), ("end", 900))
        for t, value in (
            (0, 100.0), (900, 200.0), (1350, 300.0), (2250, 400.0), (3150, None), (3600, 90.0),
            (4500, 70.0), (9000, 50.0), (9450, 60.0),
        )
        for t in (t + shift,)
    ] + [
        {"date_time": at(t), "key": "watts", "value": 800.0 + t / 10} for t in range(0, 10801, 900)
    ]  # fmt: skip
    ops: list[list[Any]] = [["samples", samples]]
    for key in ("start", "end"):
        ops += [
            ["energy", key, at(0), at(5400), 900],
            ["energy", key, at(600), at(750), 150],
            ["energy", key, at(1500), at(1800), 300],
            ["energy", key, at(9200), at(9300), 100],
            ["energy", key, at(5400), at(9000), 1200],
            ["energy", key, at(5400), at(8100), 2700],
        ]
    ops += [
        ["meters", ["start", "end", "watts"], at(0), at(10800), dur(900)],
        ["meters", ["start"], at(600), at(1200), dur(300)],
        ["balance", at(0), at(3600), 900],
        ["balance", at(900), at(5400), 1500],
        ["warnings"],
    ]
    return ops


def _overlap_settings(context: int) -> dict[str, Any]:
    interval = {"quantity": "interval_energy", "unit": "Wh", "interval_seconds": 900}
    return {
        "timezone": "Europe/Berlin",
        "measurement": {
            "energy_context_seconds": context,
            "channels": {
                "start": {**interval, "timestamp_reference": "start"},
                "end": {**interval, "timestamp_reference": "end"},
                "watts": {
                    "quantity": "power",
                    "unit": "W",
                    "integration_method": "hold",
                    "max_gap_seconds": 900,
                },
            },
            "household": {
                "topology": "separate_ac",
                "inputs": [
                    {"key": "start", "branch": "grid", "role": "grid"},
                    {"key": "watts", "branch": "pv", "role": "pv"},
                ],
            },
        },
    }


def _sensor_script(base: str) -> list[list[Any]]:
    """Channels of sensors, latest readings, text as value and unreadable files."""

    def at(sec: float) -> dict[str, Any]:
        return dt(_utc(base, sec))

    keys = ("room", "presence", "power", "heat", "supply", "meter", "own", "soc")

    def imported(**values: list[Any]) -> list[Any]:
        data = {"start_datetime": base, "interval": "15 minutes", **values}
        return ["import", json.dumps(data)]

    invalid = {"quality": {"status": "invalid"}}
    ops: list[list[Any]] = [["keys"], ["keep"]]
    ops += [["channel", key] for key in (*keys, "missing")]
    ops += [
        ["samples", [{"date_time": at(0), "key": "presence", "value": 0.5}]],
        [
            "samples",
            [
                {"date_time": at(t), "key": key, "value": value, **quality}
                for t, key, value, quality in (
                    (0, "room", 20.5, {}), (600, "room", 21.5, {}), (900, "room", 99.0, invalid),
                    (1200, "room", None, {}), (0, "power", 500.0, {}), (600, "power", 600.0, {}),
                    (1201, "power", 700.0, {}), (0, "own", 0.5, {}), (600, "own", 0.7, {}),
                )
            ],
        ],
        ["energy", "power", at(0), at(1800), 300],
        ["energy", "own", at(0), at(1800), 300],
        ["energy", "room", at(0), at(1800), 300],
        ["latest", "room", at(1500), dur(900)],
        ["latest", "room", at(1500), dur(899)],
        ["latest", "room", at(1500.75), dur(900)],
        ["latest", "room", at(600), dur(0)],
        ["latest", "room", at(599), dur(3600)],
        ["latest", "power", at(-1), dur(3600)],
        ["latest", "soc", at(600), dur(3600)],
        ["latest", "missing", at(600), dur(3600)],
        # A number sent as text is a number, any other text is no value.
        imported(room=["19.5", 20, "warm", None, " 1e1 "], power=[1, "nan", "inf", "x", "1_0"]),
        ["warnings"],
        imported(room=["19.75", "20"], power=["1", "2"]),
        ["warnings"],
        imported(room=["off", None, "on"], power=[None, None, "unavailable" * 6]),
        imported(room=["off", None], power=[None, 7.0]),
        imported(room=[True, "off"], soc=[0.5, 1]),
        ["series", "soc", [at(7200), at(8100), at(9000), at(9900)], ["0.25", "low", None, 1]],
        ["warnings"],
        ["series", "soc", [at(7200), at(8100)], ["high", "low"]],
        ["series", "soc", [at(7200), at(8100)], [None, 0.75]],
        ["series", "missing", [at(7200)], ["high"]],
        ["save"],
        ["files"],
        ["clear"],
        ["restore"],
        ["restore", "{"],
        ["files"],
        ["save"],
        ["restore", '{"records": [{"date_time": "bad"}]}'],
        ["files"],
        ["restore"],
    ]  # fmt: skip
    return ops


def _sensor_settings() -> dict[str, Any]:
    own = {
        "quantity": "power",
        "unit": "kW",
        "integration_method": "linear",
        "max_gap_seconds": 1200,
    }
    return {
        "timezone": "Europe/Berlin",
        "data_folder": True,
        "measurement_keys": ["soc", "meter"],
        "sensors": {
            "thermal": [["room", "temperature"], ["presence", "presence"], ["heat", "presence"]],
            "heat_sources": [["power", "power"], ["heat", "power"], ["supply", "temperature"],
                             ["own", "power"], ["meter", "power"]],
        },
        "measurement": {
            "historic_hours": None,
            "load_emr_keys": ["meter"],
            "channels": {"own": own},
        },
    }  # fmt: skip


def _meter_script(base: str) -> list[list[Any]]:
    """Meters without readings, with one reading, without a common period, and recovered."""

    def at(sec: float) -> dict[str, Any]:
        return dt(_utc(base, sec))

    def read(key: str, *seconds: int) -> list[Any]:
        return [
            "samples",
            [{"date_time": at(t), "key": key, "value": 5.0 + t / 7200} for t in seconds],
        ]

    keys = ["meter", "aux", "meter"]
    period: list[Any] = ["period", keys]
    total = ["load_total", at(0), at(7200), dur(3600)]
    return [
        period, period, total, total,
        read("aux", 0), period, ["period", ["aux"]], ["period", ["aux"]],
        read("meter", 1800), period, period, ["warnings"],
        read("meter", 3600), read("aux", 5400), period, total, ["warnings"],
        read("meter", 0, 7200), read("aux", 7200), period, total, ["warnings"],
        ["clear"], period, total,
        read("meter", 0), read("aux", 0), period,
    ]  # fmt: skip


def record() -> list[Case]:
    """Exercise sample quality and the two DST changes, and empty storage."""
    case = Case(
        "data/measurement/run", run, "Measurement samples, meters, household support and files."
    )
    with _bundled_zone_data(), _frozen_clock(), _quiet():
        for base in (SPRING, FALL):
            case.call(base, _ctx(), _settings(), fresh(_script(base)))
        case.call(
            "empty",
            _ctx("UTC"),
            {"measurement": {}},
            fresh(
                [
                    ["load_total", dt(FALL), dt(_utc(FALL, 7200))],
                    ["keep"],
                    ["balance", dt(FALL), dt(FALL), 900],
                    ["save"],
                    ["restore"],
                ]
            ),
        )
        more = Case(
            "data/measurement/run_sensors",
            run,
            "Overlapping interval readings, channels of sensors, text as value, unreadable files.",
        )
        for context in (300, 7200):
            more.call(
                f"overlaps, context {context} s",
                _ctx(),
                _overlap_settings(context),
                fresh(_overlap_script(FALL)),
            )
        more.call("meter periods", _ctx(), _settings(), fresh(_meter_script(FALL)))
        more.call("sensors and text", _ctx(), _sensor_settings(), fresh(_sensor_script(SPRING)))
    return [case, more]
