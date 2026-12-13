"""Golden scripts for measurement history, quality, energy and file persistence."""

import asyncio
import json
from typing import Any

import numpy as np

from akkudoktoreos.measurement.energy import EnergyInterval
from akkudoktoreos.measurement.measurement import (
    Measurement,
    MeasurementCommonSettings,
    MeasurementDataRecord,
)
from akkudoktoreos.measurement.quality import MeasurementSample
from parity.case import Case
from parity.datastandin import decode, encode, error, stand_ins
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


async def _apply(m: Measurement, op: list[Any]) -> Any:  # noqa: PLR0911, PLR0912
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
        path = m._measurement_file_path()
        if path and a:
            path.write_text(a[0], encoding="utf-8")
        return await m.load()
    if name == "clear":
        await m.delete_by_datetime()
        return None
    if name == "compact":
        return await m.db_compact()
    if name == "import":
        return await m.import_from_json(a[0])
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


def run(ctx: dict[str, Any], setup: dict[str, Any], ops: list[list[Any]]) -> list[Any]:
    """Run a measurement script with actual validated settings."""
    settings = MeasurementCommonSettings.model_validate(setup["measurement"])
    with _context(ctx), stand_ins(setup, settings):
        return asyncio.run(_exercise(ops))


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
    return [case]
