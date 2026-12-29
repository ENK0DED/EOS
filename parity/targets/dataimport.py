"""Golden cases of ``DataImportMixin`` of ``akkudoktoreos/core/dataabc.py``.

Every call runs a script on a fresh ``ParityImport`` (``parity/datastandin.py``): the
operations of ``ops`` in order, one outcome per operation, then the records of the
sequence (``to_dict``). ``setup`` and ``ctx`` are those of ``parity/targets/datasequence.py``;
with ``setup["prediction"]`` the sequence is a ``ParityPredictionImport``.

Operations (lists, the name first; dates ``{"dt": [iso, zone]}`` or ``None``, durations
``{"duration": value}``):

- ``dict data prefix start interval``: ``import_from_dict``;
- ``json text prefix start interval``: ``import_from_json``;
- ``file content prefix``: ``import_from_file`` of a file in a temporary folder that
  holds ``{"text": str}`` or ``{"bytes": [int, ...]}``; ``"missing"`` names no file and
  ``"folder"`` a folder; the folder's path in messages reads ``@DIR@``;
- ``frame text prefix start interval``: ``PydanticDateTimeDataFrame.model_validate_json``,
  ``to_dataframe`` and ``import_from_dataframe`` (the steps up to the first error);
- ``data text``: ``PydanticDateTimeData.model_validate_json``, ``to_dict`` and
  ``import_from_dict`` of the dict (as ``PUT /v1/measurement/data`` does).
"""

import asyncio
import copy
import json
import math
import tempfile
from pathlib import Path
from typing import Any

import numpy as np
import pandas as pd
from pandas.api.types import is_datetime64_any_dtype

from akkudoktoreos.core.pydantic import PydanticDateTimeData, PydanticDateTimeDataFrame
from parity.case import Case
from parity.datastandin import (
    ParityImport,
    ParityPredictionImport,
    decode,
    encode,
    error,
    stand_ins,
)
from parity.logcapture import messages
from parity.targets.datasequence import (
    BERLIN,
    FALL,
    SPRING,
    Rng,
    _ctx,
    _quiet,
    _utc,
    dt,
    dur,
    fresh,
    pick,
)
from parity.targets.datetimeutil import _bundled_zone_data, _context, _frozen_clock

SEED = 20261214


def _plain(value: Any) -> Any:
    """``encode`` with NaN floats as ``{"nan": True}`` (JSON has no NaN)."""
    if isinstance(value, float) and math.isnan(value):
        return {"nan": True}
    if isinstance(value, list):
        return [_plain(item) for item in value]
    return encode(value)


def _frame(df: pd.DataFrame) -> dict[str, Any]:
    """The index and the columns of a data frame (``datetime`` for a ``datetime64`` dtype)."""
    index = None
    if isinstance(df.index, pd.DatetimeIndex):
        index = [encode(stamp) for stamp in df.index]
    columns = []
    for name in df.columns:
        column = df[name]
        kind = "datetime" if is_datetime64_any_dtype(column) else str(column.dtype)
        columns.append([name, kind, _plain(column.tolist())])
    return {"index": index, "columns": columns}


def _folder_text(text: str, folder: str) -> str:
    return text.replace(folder, "@DIR@")


async def _file(sequence: ParityImport, content: Any, prefix: str) -> dict[str, Any]:
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "import.json"
        if content == "folder":
            path.mkdir()
        elif isinstance(content, dict) and "text" in content:
            path.write_bytes(content["text"].encode("utf-8"))
        elif isinstance(content, dict) and "bytes" in content:
            path.write_bytes(bytes(content["bytes"]))
        try:
            await sequence.import_from_file(path, key_prefix=prefix)
            return {"ok": None}
        except Exception as exception:  # noqa: BLE001 - every exception is an outcome
            name, message = error(exception)["error"]
            return {"error": [name, _folder_text(message, folder)]}


async def _steps(sequence: ParityImport, args: list[Any]) -> list[Any]:
    text, prefix, start, interval = args
    steps: list[Any] = []
    try:
        model = PydanticDateTimeDataFrame.model_validate_json(text)
        steps.append({"ok": encode(model.model_dump())})
        df = model.to_dataframe()
        steps.append({"ok": _frame(df)})
        await sequence.import_from_dataframe(
            df, key_prefix=prefix, start_datetime=start, interval=interval
        )
        steps.append({"ok": None})
    except Exception as exception:  # noqa: BLE001 - every exception is an outcome
        steps.append(error(exception))
    return steps


async def _data(sequence: ParityImport, text: str) -> list[Any]:
    steps: list[Any] = []
    try:
        model = PydanticDateTimeData.model_validate_json(text)
        data = model.to_dict()
        steps.append({"ok": encode(data)})
        await sequence.import_from_dict(data)
        steps.append({"ok": None})
    except Exception as exception:  # noqa: BLE001 - every exception is an outcome
        steps.append(error(exception))
    return steps


async def _apply(sequence: ParityImport, op: list[Any]) -> dict[str, Any]:
    name, args = op[0], [decode(arg) for arg in op[1:]]
    if name == "file":
        return await _file(sequence, op[1], args[1])
    if name == "frame":
        return {"steps": await _steps(sequence, args)}
    if name == "data":
        return {"steps": await _data(sequence, args[0])}
    try:
        if name == "dict":
            await sequence.import_from_dict(
                args[0], key_prefix=args[1], start_datetime=args[2], interval=args[3]
            )
        elif name == "json":
            await sequence.import_from_json(
                args[0], key_prefix=args[1], start_datetime=args[2], interval=args[3]
            )
        else:
            raise ValueError(f"unknown operation {name}")
    except Exception as exception:  # noqa: BLE001 - every exception is an outcome
        return error(exception)
    return {"ok": None}


async def _run(ops: list[list[Any]], prediction: bool) -> list[Any]:
    sequence = ParityPredictionImport() if prediction else ParityImport()
    outcomes = [await _apply(sequence, op) for op in ops]
    outcomes.append({"state": encode(await sequence.to_dict_async())})
    return outcomes


def run(ctx: dict[str, Any], setup: dict[str, Any], ops: list[list[Any]]) -> list[Any]:
    """Run the import operations on a fresh sequence; the outcomes, the final records, the log."""
    ops = copy.deepcopy(ops)
    with _context(ctx), stand_ins(setup), messages() as logged:
        return [*asyncio.run(_run(ops, setup.get("prediction", False))), logged]


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

STARTS: list[Any] = [
    FALL,
    SPRING,
    "2024-10-27T02:30:00+02:00",
    "2024-10-27 02:30",
    "2024-03-31T02:30:00",
    "2024-10-27",
    "yesterday-ish",
    5,
    None,
    [2024, 10, 27],
]
INTERVALS: list[Any] = [
    "1 hour",
    "15 minutes",
    "30 minutes",
    "7 minutes",
    "2 hours",
    "0 minutes",
    "PT15M",
    "PT1H",
    900,
    1800,
    3600,
    -900,
    0,
    2.5,
    "bad",
    None,
    [0, 1, 0, 0],
]
VALUE_KEYS = ("power_w", "price_wh", "label", "load0_mr", "unknown_w", "date_time")


def _value(rng: Rng, key: str) -> Any:
    """A value for a key: mostly fitting, sometimes not."""
    roll = float(rng.random())
    if roll < 0.12:
        return None
    if key == "label":
        return pick(rng, ["on", "off", "", 3, 2.5, True])
    if key == "date_time":
        return pick(rng, ["2024-10-27T03:00:00+01:00", "2024-03-31", 1, None])
    if roll < 0.78:
        return round(float(rng.uniform(-500, 2500)), 3)
    return pick(
        rng, [int(rng.integers(-5, 5000)), "1.5", "abc", True, [1.0], [[2]], [], [1, 2], {"a": 1}]
    )


def _dict_payload(rng: Rng, *, count: int, keys: list[str], extras: bool = True) -> dict[str, Any]:
    payload: dict[str, Any] = {}
    if extras and rng.random() < 0.7:
        payload["start_datetime"] = pick(rng, STARTS)
    if extras and rng.random() < 0.6:
        payload["interval"] = pick(rng, INTERVALS)
    for key in keys:
        length = count if rng.random() < 0.9 else max(0, count + int(rng.integers(-2, 3)))
        payload[key] = [_value(rng, key) for _ in range(length)]
    if rng.random() < 0.08:
        payload[pick(rng, keys) if keys else "power_w"] = pick(rng, [5, "x", {"a": [1]}, None])
    return payload


def _keys(rng: Rng) -> list[str]:
    count = int(rng.integers(0, 4))
    chosen = [str(k) for k in rng.choice(VALUE_KEYS, size=count, replace=False)]
    weights = {"date_time": 0.15}
    return [k for k in chosen if rng.random() >= weights.get(k, 0.0)]


def _row_key(rng: Rng, base: str, step: float, i: int) -> str:
    """An index key: ISO in UTC or Berlin, naive, or broken."""
    stamp = pd.Timestamp(_utc(base, step * i))
    roll = float(rng.random())
    if roll < 0.45:
        return stamp.isoformat()
    if roll < 0.75:
        return stamp.tz_convert(BERLIN).isoformat()
    if roll < 0.85:
        return stamp.strftime("%Y-%m-%dT%H:%M:%SZ")
    if roll < 0.95:
        return stamp.tz_convert(BERLIN).strftime("%Y-%m-%dT%H:%M:%S")
    return pick(rng, ["not a date", "2024-02-30T00:00:00Z", "2024-10-27T02:30:00"])


def _frame_payload(rng: Rng, *, base: str, rows: int, step: float) -> dict[str, Any]:
    columns = [c for c in _keys(rng) if c != "date_time"] or ["power_w"]
    has_date_time = rng.random() < 0.2
    data: dict[str, Any] = {}
    for i in range(rows):
        row = {c: _value(rng, c) for c in columns}
        if has_date_time:
            row["date_time"] = pd.Timestamp(_utc(base, step * i)).isoformat()
        data[_row_key(rng, base, step, i)] = row
    payload: dict[str, Any] = {"data": data}
    roll = float(rng.random())
    if roll < 0.5:
        payload["dtypes"] = {
            c: pick(rng, ["float64", "object", "int64", "string"]) for c in columns
        }
    elif roll < 0.6:
        payload["dtypes"] = {columns[0]: "bool"}
    elif roll < 0.68 and has_date_time:
        payload["dtypes"] = {"date_time": pick(rng, ["datetime64[us, UTC]", "datetime64[ns]"])}
    elif roll < 0.74:
        payload["dtypes"] = {columns[0]: "int32"}
    elif roll < 0.78:
        payload["dtypes"] = {"missing_column": "float64"}
    if rng.random() < 0.7:
        payload["tz"] = pick(rng, [BERLIN, "UTC", None, "America/New_York", "Mars/X", ""])
    if rng.random() < 0.2:
        # Not a column of a typed field: its validation error shows the `Timestamp` of pandas.
        payload["datetime_columns"] = pick(rng, [[], ["date_time"], ["load0_mr"]])
    return payload


def _broken_frame(rng: Rng) -> Any:
    return pick(
        rng,
        [
            {"data": {}},
            {"data": []},
            {"data": "x"},
            {"data": {"2024-10-27T00:00:00Z": 1}},
            {"data": {"2024-10-27T00:00:00Z": {"power_w": 1.0}, "2024-10-27T01:00:00Z": 5}},
            {
                "data": {
                    "2024-10-27T00:00:00Z": {"power_w": 1.0},
                    "2024-10-27T01:00:00Z": {"price_wh": 1.0},
                }
            },
            {"data": {"2024-10-27T00:00:00Z": {}, "2024-10-27T01:00:00+01:00": {}}},
            {"data": {"2024-10-27T00:00:00Z": {"power_w": 1.0}}, "dtypes": "float"},
            {"dtypes": {}},
            {"data": {"2024-10-27T00:00:00Z": {"power_w": 1.0}}, "extra": 1},
            {"data": {"2024-10-27T00:00:00Z": {"power_w": 1.0}}, "dtypes": {"power_w": 5}},
            {"data": {}, "dtypes": {"power_w": "bool"}},
            {"data": {}, "dtypes": {"power_w": "float64"}},
        ],
    )


def _bad_text(rng: Rng) -> str:
    return pick(
        rng,
        [
            "",
            "{",
            "[1, 2]",
            "5",
            "null",
            "true",
            '"abc"',
            "'{\"power_w\": [1.0]}'",
            '  "{\\"power_w\\": [1.0]}"  ',
            '["start_datetime"]',
            '"start_datetime"',
            '["interval", 1]',
            '{"start_datetime": "bad", "power_w": [1]}',
            '{"power_w": [1.0, NaN, 2.0]}',
            '{"power_w": [Infinity]}',
            '{"power_w": [1.0], "power_w": [2.0, 3.0]}',
            "'",
            "﻿{}",
            '{"a": 1} {"b": 2}',
        ],
    )


def _setup(rng: Rng) -> dict[str, Any]:
    configured = ["load0_mr", "grid_import_mr"] if rng.random() < 0.5 else None
    ems = pick(rng, [None, [FALL, BERLIN], [SPRING, "UTC"]])
    return {
        "timezone": pick(rng, [BERLIN, "UTC", None]),
        "configured": configured,
        "ems_start": ems,
    }


def _args(rng: Rng) -> list[Any]:
    """``prefix start interval``."""
    prefix = pick(rng, ["", "", "", "p", "power", "load", "x"])
    start = pick(rng, [None, None, dt(FALL), dt(SPRING, "UTC")])
    interval = pick(rng, [None, None, dur("15 minutes"), dur(1800), dur("7 minutes")])
    return [prefix, start, interval]


def _dict_case() -> Case:
    case = Case(
        "data/import/run_dicts",
        run,
        "import_from_dict and PydanticDateTimeData (PUT /v1/measurement/data): start "
        "date-times and intervals of every form, lists with None, wrong types and lengths, "
        "unknown keys and prefixes, over both changes of daylight saving time in Berlin.",
    )
    rng = np.random.default_rng(SEED)
    for i in range(240):
        ops: list[list[Any]] = []
        for _ in range(int(rng.integers(1, 4))):
            payload = _dict_payload(rng, count=int(rng.integers(0, 9)), keys=_keys(rng))
            if rng.random() < 0.45:
                ops.append(["data", json.dumps(payload)])
            else:
                start = payload.get("start_datetime")
                if start in (FALL, SPRING, "2024-10-27T02:30:00+02:00") and rng.random() < 0.3:
                    payload["start_datetime"] = dt(start, BERLIN)
                ops.append(["dict", payload, *_args(rng)])
        case.call(f"dict script {i}", _ctx(pick(rng, [BERLIN, "UTC"])), _setup(rng), fresh(ops))
    return case


def _json_case() -> Case:
    case = Case(
        "data/import/run_texts",
        run,
        "import_from_json (PUT /v1/prediction/import/...): data-frame, date-time data and "
        "plain dict texts, the model_dump_json of each model, quoted and padded texts, and "
        "texts that are no JSON or no dict.",
    )
    rng = np.random.default_rng(SEED + 1)
    for i in range(260):
        ops: list[list[Any]] = []
        for _ in range(int(rng.integers(1, 4))):
            roll = float(rng.random())
            if roll < 0.3:
                payload = _frame_payload(
                    rng,
                    base=pick(rng, [FALL, SPRING]),
                    rows=int(rng.integers(0, 6)),
                    step=pick(rng, [900.0, 3600.0, 1800.0]),
                )
                text = json.dumps(payload)
                if rng.random() < 0.4:
                    try:
                        text = PydanticDateTimeDataFrame.model_validate(payload).model_dump_json()
                    except ValueError:
                        pass
            elif roll < 0.6:
                payload = _dict_payload(rng, count=int(rng.integers(0, 7)), keys=_keys(rng))
                text = json.dumps(payload)
            elif roll < 0.7:
                text = json.dumps(_broken_frame(rng))
            else:
                text = _bad_text(rng)
            if rng.random() < 0.15:
                text = pick(rng, ["  ", "\n", "'", '"']) + text + pick(rng, ["  ", "\n", "'", '"'])
            ops.append(["json", text, *_args(rng)])
        case.call(f"json script {i}", _ctx(pick(rng, [BERLIN, "UTC"])), _setup(rng), fresh(ops))
    return case


def _frame_case() -> Case:
    case = Case(
        "data/import/run_frames",
        run,
        "PydanticDateTimeDataFrame validation, to_dataframe and import_from_dataframe (PUT "
        "/v1/measurement/dataframe): rows over both changes of daylight saving time, "
        "duplicate instants, dtypes, zones, date_time columns and broken frames.",
    )
    rng = np.random.default_rng(SEED + 2)
    for i in range(260):
        ops: list[list[Any]] = []
        for _ in range(int(rng.integers(1, 4))):
            if rng.random() < 0.8:
                payload = _frame_payload(
                    rng,
                    base=pick(rng, [FALL, SPRING]),
                    rows=int(rng.integers(0, 7)),
                    step=pick(rng, [900.0, 3600.0, 1800.0, 600.0]),
                )
            else:
                payload = _broken_frame(rng)
            ops.append(["frame", json.dumps(payload), *_args(rng)])
        case.call(f"frame script {i}", _ctx(pick(rng, [BERLIN, "UTC"])), _setup(rng), fresh(ops))
    return case


def _file_case() -> Case:
    case = Case(
        "data/import/run_files",
        run,
        "import_from_file (the import providers): JSON files with CRLF and CR line ends, a "
        "byte order mark, bytes that are no UTF-8, a missing file and a folder.",
    )
    rng = np.random.default_rng(SEED + 3)
    for i in range(60):
        ops: list[list[Any]] = []
        for _ in range(int(rng.integers(1, 3))):
            roll = float(rng.random())
            if roll < 0.5:
                payload = _dict_payload(rng, count=int(rng.integers(1, 6)), keys=_keys(rng))
                text = json.dumps(payload, indent=pick(rng, [None, 2]))
                text = text.replace("\n", pick(rng, ["\n", "\r\n", "\r"]))
                content: Any = {"text": text}
            elif roll < 0.65:
                payload = _frame_payload(rng, base=FALL, rows=3, step=3600.0)
                content = {"text": json.dumps(payload, indent=2).replace("\n", "\r\n")}
            elif roll < 0.75:
                content = {"text": "﻿" + json.dumps({"power_w": [1.0]})}
            elif roll < 0.85:
                content = {"bytes": [0xFF, 0x7B, 0x7D]}
            else:
                content = pick(rng, ["missing", "folder"])
            ops.append(["file", content, pick(rng, ["", "power", "price"])])
        case.call(f"file script {i}", _ctx(), _setup(rng), fresh(ops))
    return case


def _covered_ops(rng: Rng) -> list[list[Any]]:
    """Imports of one key on several time grids around the current hour."""
    key = pick(rng, ["power_w", "power_w", "power_w", "label"])
    ops: list[list[Any]] = []
    for number in range(int(rng.integers(2, 4))):
        step = pick(rng, [300, 600, 900, 900, 1800, 3600, 3600])
        start = 300 * int(rng.integers(-90, 60))
        count = int(rng.integers(1, 5 if number else 20))
        values = [
            None
            if rng.random() < 0.08
            else (f"n{number}" if key == "label" else number * 100.0 + i)
            for i in range(count)
        ]
        if rng.random() < 0.6:
            payload: dict[str, Any] = {
                "start_datetime": _utc(FALL, start),
                "interval": f"{step} seconds",
                key: values,
            }
            if number == 0 and count < 8:
                payload["price_wh"] = [0.0003] * count
            ops.append(["dict", payload, "", None, None])
        else:
            shift = pick(rng, [0.0, 0.0, 0.25])
            rows = {
                _utc(FALL, start + step * i + shift): {key: value}
                for i, value in enumerate(values)
                if i == 0 or rng.random() < 0.85
            }
            ops.append(["json", json.dumps({"data": rows}), "", None, None])
    return ops


def _covered_case() -> Case:
    case = Case(
        "data/import/run_covered",
        run,
        "Imports of a forecast on another time grid than the stored values (15 minutes and an "
        "hour, shifted, with gaps, None, text and fractions of a second), before and after the "
        "current hour, over the end of daylight saving time in Berlin.",
    )
    rng = np.random.default_rng(SEED + 4)
    for i in range(60):
        setup = {"timezone": BERLIN, "prediction": True}
        case.call(f"covered {i}", _ctx(), setup, fresh(_covered_ops(rng)))
    return case


def _location_case() -> Case:
    case = Case(
        "data/import/run_location",
        run,
        "Times without an offset are local times of the location, not of the host; data "
        "without an importable key; a rejected import keeps all stored values.",
    )
    start = "2024-07-01 00:00:00"
    rows = {start: {"power_w": 1.0}, "2024-07-01 01:00:00": {"power_w": 2.0}}
    texts = [
        {
            "start_datetime": start,
            "interval": "1 hour",
            "power_w": [1.0, 2.0],
            "price_wh": [None, None],
        },
        {"data": rows, "dtypes": {"power_w": "float64"}},
        {"data": rows, "tz": "America/New_York"},
        {"start_datetime": "2024-07-01T00:00:00Z", "power_w": [3.0]},
        # Autumn repeats this hour, spring skips it.
        {"start_datetime": "2024-10-27 02:30:00", "power_w": [4.0]},
        {"start_datetime": "2024-03-31 02:30:00", "power_w": [5.0]},
        {"interval": "1 hour", "powr_w": [1.0]},
        {"interval": "1 hour"},
        {"data": {start: {"powr_w": 1.0}}},
        {"start_datetime": start, "power_w": [7.0, 7.0], "price_wh": [0.1, "abc"]},
        {"data": {start: {"power_w": 8.0, "label": 5}}},
        {"start_datetime": start, "power_w": [None], "price_wh": [None]},
        {
            "data": {
                start: {"load0_mr": "2024-07-01 05:00"},
                "2024-07-01 01:00:00": {"load0_mr": None},
            },
            "datetime_columns": ["load0_mr"],
        },
    ]
    for local, timezone in ((None, BERLIN), ("America/New_York", BERLIN), (BERLIN, None)):
        ops: list[list[Any]] = [["json", json.dumps(text), "", None, None] for text in texts]
        ops += [["data", json.dumps(text)] for text in texts[:1] + texts[4:8]]
        ops += [["frame", json.dumps(text), "", None, None] for text in texts[1:3] + texts[-1:]]
        ops += [["dict", texts[4], "", None, None], ["json", '{"load": [1]}', "power", None, None]]
        setup = {"timezone": timezone, "configured": ["load0_mr"], "ems_start": [FALL, BERLIN]}
        case.call(f"host {local}, location {timezone}", _ctx(local), setup, fresh(ops))
    return case


def record() -> list[Case]:
    """The cases."""
    with _bundled_zone_data(), _frozen_clock(), _quiet():
        return [
            _dict_case(),
            _json_case(),
            _frame_case(),
            _file_case(),
            _covered_case(),
            _location_case(),
        ]
