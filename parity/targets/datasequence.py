"""Golden cases of ``DataSequence`` and ``DataRecord`` of ``akkudoktoreos/core/dataabc.py``.

Every call runs a script: a fresh ``ParitySequence`` (``parity/datastandin.py``) gets the
operations of ``ops`` in order, and the call returns one outcome per operation (its
result in the plain form of ``datastandin.encode``, or the exception) and at the end the
records of the sequence (``to_dict``) and the log messages (``parity/logcapture.py``). The
configuration, the energy management and the database are the stand-ins of
``datastandin.stand_ins`` for ``setup``; ``ctx`` is the process of ``parity/targets/datetimeutil.py`` (local zone and frozen clock).

Operations (lists, the name first; dates are ``{"dt": [iso, zone]}`` or ``None``,
durations ``{"duration": value}``):

- ``insert fields``: ``insert_by_datetime(ParityRecord(**fields))``;
- ``update date values``: ``update_value(date, values)``;
- ``get date window`` / ``nearest date window``: ``get_by_datetime`` /
  ``get_nearest_by_datetime``;
- ``dict|lists|raw key start end dropna``: ``key_to_dict``, ``key_to_lists``,
  ``key_to_raw_series``;
- ``value key date window``: ``key_to_value``;
- ``from_lists key dates values``, ``from_series key dates values``;
- ``series|array key kwargs``: ``key_to_series`` / ``key_to_array(key, **kwargs)``;
- ``delete start end``, ``key_delete key start end``;
- ``to_json``, ``from_json text``, ``from_dict data``;
- ``min``, ``max``, ``range``, ``prev date``, ``next date``, ``len``, ``keys``,
  ``writable``, ``count``, ``stats``;
- ``vacuum keep_hours``;
- ``describe text threshold``: ``ParityRecord.key_from_description``.
"""

import asyncio
import contextlib
import copy
import json
from typing import Any, Iterator, Optional, Sequence

import pandas as pd

from akkudoktoreos.core.databaseabc import DatabaseTimestamp
from parity.case import Case
from parity.datastandin import ParityRecord, ParitySequence, decode, encode, error, stand_ins
import numpy as np
from loguru import logger

from parity.logcapture import messages
from parity.targets.datetimeutil import _bundled_zone_data, _context, _frozen_clock

BERLIN = "Europe/Berlin"
# 2024-10-26 22:00 UTC: the evening before the end of daylight saving time in Berlin.
FALL = "2024-10-26T22:00:00+00:00"
# 2024-03-30 22:00 UTC: the evening before its start.
SPRING = "2024-03-30T22:00:00+00:00"
NOW_US = 1_729_980_000_000_000  # 2024-10-26T22:00:00Z
SEED = 20261213


def _ctx(local: Optional[str] = BERLIN, now: int = NOW_US) -> dict[str, Any]:
    return {"local": local, "now": now}


async def _apply(sequence: ParitySequence, op: list[Any]) -> Any:  # noqa: PLR0911, PLR0912
    name, args = op[0], [decode(arg) for arg in op[1:]]
    if name == "insert":
        return await sequence.insert_by_datetime(ParityRecord(**args[0]))
    if name == "update":
        return await sequence.update_value(args[0], args[1])
    if name == "get":
        return await sequence.get_by_datetime(args[0], time_window=args[1])
    if name == "nearest":
        return await sequence.get_nearest_by_datetime(args[0], args[1])
    if name == "dict":
        return await sequence.key_to_dict(args[0], args[1], args[2], dropna=args[3])
    if name == "lists":
        return await sequence.key_to_lists(args[0], args[1], args[2], dropna=args[3])
    if name == "raw":
        return await sequence.key_to_raw_series(args[0], args[1], args[2], dropna=args[3])
    if name == "value":
        return await sequence.key_to_value(args[0], args[1], args[2])
    if name == "from_lists":
        return await sequence.key_from_lists(args[0], args[1], args[2])
    if name == "from_series":
        index = pd.to_datetime(args[1], utc=True)
        return await sequence.key_from_series(args[0], pd.Series(args[2], index=index))
    if name == "series":
        return await sequence.key_to_series(args[0], **args[1])
    if name == "array":
        return await sequence.key_to_array(args[0], **args[1])
    if name == "delete":
        return await sequence.delete_by_datetime(args[0], args[1])
    if name == "key_delete":
        return await sequence.key_delete_by_datetime(args[0], args[1], args[2])
    if name == "to_json":
        return await sequence.to_json_async()
    if name == "from_json":
        other = await ParitySequence.from_json_async(args[0])
        return await other.to_dict_async()
    if name == "from_dict":
        other = await ParitySequence.from_dict_async(args[0])
        return await other.to_dict_async()
    if name == "min":
        return await sequence.min_datetime()
    if name == "max":
        return await sequence.max_datetime()
    if name == "range":
        return await sequence.db_timestamp_range()
    if name == "prev":
        return await sequence.db_previous_timestamp(DatabaseTimestamp.from_datetime(args[0]))
    if name == "next":
        return await sequence.db_next_timestamp(DatabaseTimestamp.from_datetime(args[0]))
    if name == "len":
        return len(sequence)
    if name == "keys":
        return sequence.record_keys
    if name == "writable":
        return sequence.record_keys_writable
    if name == "count":
        return await sequence.db_count_records()
    if name == "stats":
        return await sequence.db_get_stats()
    if name == "compact":
        return await sequence.db_compact([(args[0], args[1])])
    if name == "vacuum":
        return await sequence.db_vacuum(keep_hours=args[0])
    if name == "describe":
        return ParityRecord.key_from_description(args[0], args[1])
    raise ValueError(f"unknown operation {name}")


async def _run(ops: list[list[Any]]) -> list[Any]:
    sequence = ParitySequence()
    outcomes: list[Any] = []
    for op in ops:
        try:
            outcomes.append({"ok": encode(await _apply(sequence, op))})
        except Exception as exception:  # noqa: BLE001 - every exception is an outcome
            outcomes.append(error(exception))
    outcomes.append({"state": encode(await sequence.to_dict_async())})
    return outcomes


def run(ctx: dict[str, Any], setup: dict[str, Any], ops: list[list[Any]]) -> list[Any]:
    """Run the operations on a fresh sequence; the outcomes, the final records and the log."""
    ops = copy.deepcopy(ops)
    with _context(ctx), stand_ins(setup), messages() as logged:
        return [*asyncio.run(_run(ops)), logged]


# --------------------------------------------------------------------------------------
# Scripts
# --------------------------------------------------------------------------------------


Rng = np.random.Generator


def pick(rng: Rng, items: Sequence[Any]) -> Any:
    """One of the items."""
    return items[int(rng.integers(len(items)))]


def fresh(value: Any) -> Any:
    """A copy without shared objects (the recorder notes every shared object)."""
    return json.loads(json.dumps(value))


def dt(iso: str, zone: str = BERLIN) -> dict[str, Any]:
    """A date input."""
    return {"dt": [iso, zone]}


def dur(value: Any) -> dict[str, Any]:
    """A duration input."""
    return {"duration": value}


def _utc(base: str, seconds: float) -> str:
    stamp = pd.Timestamp(base) + pd.Timedelta(seconds=seconds)
    return stamp.isoformat()


def _records(  # noqa: PLR0913
    rng: Rng,
    base: str,
    count: int,
    step: float,
    *,
    jitter: float = 0.0,
    none_share: float = 0.0,
    configured: bool = False,
    shuffle: bool = False,
    duplicates: int = 0,
) -> list[list[Any]]:
    """``insert`` operations of a series of records."""
    ops: list[list[Any]] = []
    for i in range(count):
        offset = i * step + (float(rng.uniform(0, jitter)) if jitter else 0.0)
        offset = round(offset, 6)
        fields: dict[str, Any] = {"date_time": dt(_utc(base, offset), "UTC")}
        if rng.random() >= none_share:
            fields["power_w"] = round(float(rng.uniform(-500, 2500)), 3)
        if rng.random() < 0.7:
            fields["price_wh"] = round(float(rng.uniform(0.0001, 0.0004)), 7)
        if configured and rng.random() >= none_share:
            fields["load0_mr"] = pick(
                rng, [round(float(rng.uniform(0, 1e5)), 2), int(rng.integers(0, 100000))]
            )
        ops.append(["insert", fields])
    for _ in range(duplicates):
        source = pick(rng, ops)[1]
        twin = {"date_time": source["date_time"], "power_w": round(float(rng.uniform(0, 100)), 3)}
        ops.append(["insert", twin])
    if shuffle:
        ops = [ops[int(i)] for i in rng.permutation(len(ops))]
    return ops


KEYS = ("power_w", "price_wh", "price_kwh", "label", "load0_mr")


def _queries(rng: Rng, base: str, span: float) -> list[list[Any]]:
    """Lookups at random dates around the data."""
    ops: list[list[Any]] = []
    windows: list[Any] = [None, dur("30 minutes"), dur("2 hours"), dur(0), dur("1 day"), dur(-60)]
    for _ in range(12):
        at = dt(
            _utc(base, round(float(rng.uniform(-3600, span + 3600)), 3)), pick(rng, [BERLIN, "UTC"])
        )
        window = pick(rng, windows)
        ops.append(["get", at, window])
        ops.append(["nearest", at, window])
        ops.append(["value", pick(rng, KEYS), at, window])
        ops.append(["prev", at])
        ops.append(["next", at])
    for _ in range(6):
        a = round(float(rng.uniform(-3600, span)), 3)
        b = round(a + float(rng.uniform(0, span / 2)), 3)
        start = pick(rng, [None, dt(_utc(base, a))])
        end = pick(rng, [None, dt(_utc(base, b), "UTC")])
        key = pick(rng, KEYS)
        dropna = pick(rng, [True, False])
        ops.append(["dict", key, start, end, dropna])
        ops.append(["lists", key, start, end, dropna])
        ops.append(["raw", key, start, end, dropna])
    ops += [["min"], ["max"], ["range"], ["len"], ["count"], ["keys"], ["writable"], ["stats"]]
    return ops


def _basic_case() -> Case:
    case = Case(
        "data/sequence/run_scripts",
        run,
        "Records hourly, quarter-hourly and jittered, unsorted, with duplicate seconds, gaps, "
        "None values and configured keys, over both changes of daylight saving time in "
        "Berlin; then lookups, key access, updates, deletions and JSON forms.",
    )
    rng = np.random.default_rng(SEED)
    cases: list[tuple[str, str, int, float, dict[str, Any]]] = [
        ("hourly over the fall change", FALL, 30, 3600.0, {}),
        ("quarter-hourly over the spring change", SPRING, 40, 900.0, {}),
        (
            "jittered, unsorted, duplicates",
            FALL,
            25,
            1800.0,
            {"jitter": 1700.0, "shuffle": True, "duplicates": 5},
        ),
        ("sparse with None", SPRING, 20, 5400.0, {"none_share": 0.4}),
        ("configured keys", FALL, 20, 3600.0, {"configured": True, "none_share": 0.2}),
    ]
    for label, base, count, step, extra in cases:
        configured = ["load0_mr", "grid_import_mr"] if extra.get("configured") else None
        setup = {"timezone": pick(rng, [BERLIN, "UTC", None]), "configured": configured}
        ops = _records(rng, base, count, step, **extra) + _queries(rng, base, count * step)
        case.call(label, _ctx(), setup, fresh(ops))
    return case


def _edit_ops(base: str) -> list[list[Any]]:
    at = [dt(_utc(base, 3600 * i)) for i in range(6)]
    return [
        ["insert", {"date_time": at[0], "power_w": 1.0}],
        ["insert", {"date_time": at[0], "price_wh": 0.0002}],
        ["insert", {"date_time": at[0], "power_w": None}],
        ["insert", {"date_time": dt(_utc(base, 0.5)), "label": "same second"}],
        ["update", at[1], {"power_w": 5.0, "label": "new"}],
        ["update", at[1], {"power_w": "7.5"}],
        ["update", at[1], {"power_w": "x"}],
        ["update", at[1], {"price_kwh": 1.0}],
        ["update", at[1], {"nokey": 1.0}],
        ["update", at[2], {"date_time": at[3]}],
        ["update", at[2], {"load0_mr": 12}],
        ["update", at[2], {"load0_mr": "text"}],
        ["insert", {"date_time": None, "power_w": 3.0}],
        ["insert", {"date_time": "2024-10-27T01:30:00+01:00", "power_w": 4.0}],
        ["insert", {"date_time": "not a date"}],
        ["insert", {"date_time": at[4], "power_w": [1.0]}],
        ["from_lists", "power_w", [at[3], at[4], at[5]], [10.0, 20.0, None]],
        ["from_lists", "label", [at[3], at[5]], ["a"]],
        ["from_lists", "price_kwh", [at[3]], [1.0]],
        ["from_series", "power_w", [_utc(base, 3600 * 7), _utc(base, 3600 * 8)], [1.5, 2.5]],
        ["from_series", "load0_mr", [_utc(base, 3600 * 8), _utc(base, 3600 * 9)], [1.5, None]],
        ["key_delete", "power_w", at[3], at[5]],
        ["insert", {"date_time": at[3], "power_w": None, "load0_mr": 5.0}],
        ["insert", {"date_time": at[3], "price_wh": 0.0002, "grid_import_mr": 7.0}],
        ["insert", {"date_time": at[3], "configured_data": {"load0_mr": None}, "label": None}],
        ["dict", "load0_mr", None, None, False],
        ["key_delete", "date_time", None, None],
        ["from_lists", "date_time", [at[3]], [at[4]]],
        ["key_delete", "load0_mr", None, None],
        ["key_delete", "price_kwh", None, None],
        ["dict", "power_w", None, None, False],
        ["dict", "nokey", None, None, True],
        ["lists", "label", None, None, True],
        ["delete", at[4], None],
        ["delete", None, at[1]],
        ["to_json"],
        ["describe", "Power (W)", 0.8],
        ["describe", "price per wh", 0.6],
        ["describe", "DateTime", 0.8],
        ["describe", "nothing like it", 0.8],
        ["describe", "Power", 1.5],
        ["vacuum", 3],
        ["vacuum", 0],
        ["len"],
    ]


def _edit_case() -> Case:
    case = Case(
        "data/sequence/run_edits",
        run,
        "Merging inserts, update_value of fields, computed and configured keys, invalid "
        "values and dates, key_from_lists/series, key and range deletion, descriptions and "
        "vacuum.",
    )
    for configured in (None, ["load0_mr"]):
        for base in (FALL, SPRING):
            label = f"{'configured' if configured else 'plain'}, {base[:10]}"
            case.call(
                label,
                _ctx(),
                {
                    "configured": configured and [*configured, "grid_import_mr"],
                    "timezone": BERLIN,
                },
                fresh(_edit_ops(base)),
            )
    case.call("UTC process", _ctx("UTC"), {"configured": ["load0_mr"]}, fresh(_edit_ops(FALL)))
    return case


def _json_case() -> Case:
    case = Case(
        "data/sequence/run_json",
        run,
        "from_dict/from_json of record lists with dates as text, configured values, wrong "
        "shapes and invalid fields.",
    )
    good = {
        "records": [
            {"date_time": "2024-10-27T01:00:00+02:00", "power_w": 1.0, "load0_mr": 5},
            {
                "date_time": "2024-10-27T02:00:00+01:00",
                "price_wh": 0.0003,
                "configured_data": {"load0_mr": 7},
            },
            {"date_time": "2024-10-27T02:00:00+01:00", "label": "merged"},
            {"date_time": "2024-10-27T03:00:00Z", "price_kwh": 99.0},
        ]
    }
    texts = [
        json.dumps(good),
        '{"records": []}',
        "{}",
        '{"records": {}}',
        '{"records": [1]}',
        "[]",
        '{"records": [{"date_time": "2024-13-01", "power_w": 1}]}',
        '{"records": [{"date_time": "2024-01-01T00:00:00Z", "power_w": "abc", "label": 5}]}',
        "not json",
    ]
    ops: list[list[Any]] = [["from_json", text] for text in texts]
    ops += [["from_dict", good], ["from_dict", []], ["from_dict", {"records": "x"}]]
    for configured in (None, ["load0_mr"]):
        case.call(f"configured {configured}", _ctx(), {"configured": configured}, fresh(ops))
    return case


def _series_kwargs(rng: Rng, base: str, span: float) -> list[dict[str, Any]]:
    """``key_to_series`` arguments: every method combination over a few windows."""
    out: list[dict[str, Any]] = []
    intervals = [None, dur("15 minutes"), dur("1 hour"), dur("2 hours"), dur(5400), dur("1 day")]
    windows = [
        (None, None),
        (dt(_utc(base, 0)), dt(_utc(base, span))),
        (dt(_utc(base, -7200)), dt(_utc(base, span + 7200))),
        (dt(_utc(base, 1234.5)), None),
        (None, dt(_utc(base, span / 2), "UTC")),
        (dt(_utc(base, span + 3600)), dt(_utc(base, span + 4 * 3600))),
    ]
    for fill in (None, "ffill", "bfill", "linear", "time", "none"):
        for method in ("first", "mean", "interval_mean"):
            for boundary in ("context", "strict"):
                for align in (False, True):
                    start, end = pick(rng, windows)
                    kwargs: dict[str, Any] = {
                        "start_datetime": start,
                        "end_datetime": end,
                        "interval": pick(rng, intervals),
                        "fill_method": fill,
                        "resample_method": method,
                        "boundary": boundary,
                        "align_to_interval": align,
                    }
                    if rng.random() < 0.3:
                        kwargs["dropna"] = False
                    out.append(kwargs)
    return out


def _category_ops(rng: Rng) -> list[list[Any]]:
    """Text, text with numbers and numbers as text, among records of other keys."""
    ops: list[list[Any]] = [
        ["update", dt(_utc(FALL, seconds)), values]
        for seconds, values in (
            (0, {"label": "rain", "load0_mr": "on", "power_w": 50.0, "grid_import_mr": "1.5"}),
            (3000, {"power_w": 70.0}),
            (7140, {"price_wh": 0.0003}),
            (9000, {"label": "snow", "load0_mr": 4, "grid_import_mr": 2}),
            (9600, {"label": "rain", "load0_mr": True}),
            (18000, {"label": None, "power_w": 90.0, "load0_mr": None}),
            (18060, {"price_wh": 0.0003}),
            (25200, {"label": "sun", "load0_mr": 2.5, "grid_import_mr": "7"}),
        )
    ]
    windows = [(None, None), (7200, 18000), (7200, 14400), (3600, 32400), (28800, 36000)]
    for key in ("label", "load0_mr", "grid_import_mr", "power_w"):
        for fill in (None, "ffill", "bfill", "linear", "none"):
            start, end = pick(rng, windows)
            kwargs = {
                "start_datetime": None if start is None else dt(_utc(FALL, start)),
                "end_datetime": None if end is None else dt(_utc(FALL, end)),
                "fill_method": fill,
                "resample_method": pick(rng, ["first", "mean", "interval_mean"]),
                "boundary": pick(rng, ["context", "context", "strict"]),
                "dropna": pick(rng, [True, True, False]),
                "align_to_interval": pick(rng, [False, True]),
            }
            ops += [["series", key, kwargs], ["array", key, kwargs]]
    turned = {"start_datetime": dt(_utc(FALL, 18000)), "end_datetime": dt(_utc(FALL, 3600))}
    ops += [["series", "label", turned], ["array", "load0_mr", turned]]
    return ops


def _series_case() -> Case:
    case = Case(
        "data/sequence/run_series",
        run,
        "key_to_series and key_to_array with every fill method, resample method, boundary "
        "mode and alignment, intervals finer and coarser than the data, windows before, "
        "inside and after the data, reversed bounds, data ending before the end, no data and one record.",
    )
    rng = np.random.default_rng(SEED + 1)
    cases: list[tuple[str, str, int, float, dict[str, Any]]] = [
        ("hourly over the fall change", FALL, 30, 3600.0, {"none_share": 0.1}),
        ("quarter-hourly over the spring change", SPRING, 60, 900.0, {}),
        ("jittered with gaps", FALL, 20, 4000.0, {"jitter": 3000.0, "none_share": 0.3}),
        ("configured ints and floats", FALL, 24, 3600.0, {"configured": True}),
        ("one record", FALL, 1, 3600.0, {}),
        ("no data", FALL, 0, 3600.0, {}),
    ]
    for label, base, count, step, extra in cases:
        span = max(count, 1) * step
        ops = _records(rng, base, count, step, **extra)
        keys = ["power_w", "price_wh", "price_kwh"] + (
            ["load0_mr"] if extra.get("configured") else []
        )
        for kwargs in _series_kwargs(rng, base, span):
            ops.append([pick(rng, ["series", "array"]), pick(rng, keys), kwargs])
        # Seconds: an interval of 1.5 s resamples at "1s" over a short window.
        short = {"start_datetime": dt(_utc(base, 1800)), "end_datetime": dt(_utc(base, 1830))}
        for method in ("first", "mean", "interval_mean"):
            ops.append(
                ["array", keys[0], {**short, "interval": dur(1.5), "resample_method": method}]
            )
        # Reversed bounds: the sample after the end precedes the one before the start.
        turned = {
            "start_datetime": dt(_utc(base, span * 0.6)),
            "end_datetime": dt(_utc(base, span * 0.3)),
        }
        for method in ("first", "mean", "interval_mean"):
            ops.append(["series", keys[0], {**turned, "resample_method": method}])
        configured = ["load0_mr"] if extra.get("configured") else None
        case.call(label, _ctx(), {"configured": configured}, fresh(ops))
    errors: list[list[Any]] = [
        ["series", "power_w", {"fill_method": "cubic"}],
        ["series", "power_w", {"resample_method": "max"}],
        ["series", "power_w", {"boundary": "loose"}],
        ["series", "nokey", {}],
        ["series", "label", {}],
        ["array", "power_w", {"interval": dur(0)}],
        ["array", "power_w", {"interval": dur(-3600)}],
        ["array", "power_w", {"interval": dur("1 month")}],
        ["array", "power_w", {}],
    ]
    ops = (
        _records(rng, FALL, 6, 3600.0) + [["update", dt(_utc(FALL, 600)), {"label": "a"}]] + errors
    )
    case.call("errors and text values", _ctx(), {}, fresh(ops))
    case.call(
        "categories and context",
        _ctx(),
        {"configured": ["load0_mr", "grid_import_mr"]},
        fresh(_category_ops(rng)),
    )
    return case


@contextlib.contextmanager
def _quiet() -> Iterator[None]:
    """Without the log messages of the data layer (logging is not ported)."""
    logger.disable("akkudoktoreos")
    try:
        yield
    finally:
        logger.enable("akkudoktoreos")


def _compact_case() -> Case:
    case = Case(
        "data/sequence/run_compact",
        run,
        "Default hourly mean, sparse floor snapping and retained cutoff.",
    )
    # All but the final record are in the first compaction window. The second call
    # sees the same high-water mark and never counts the store again.
    for name, offsets in (
        ("aligned", [0, 3600]),
        ("sparse", [90, 600, 7370]),
        ("dense", list(range(0, 10800, 900))),
        ("dense text", list(range(0, 10800, 900))),
    ):
        ops: list[list[Any]] = [
            [
                "update",
                dt(_utc(FALL, i)),
                {"power_w": i / 10.0, "price_wh": None if i == 90 else 0.3},
            ]
            for i in [*offsets, 14400]
        ]
        if name == "dense text":
            ops[4][2]["label"] = "rain"
            ops[9][2]["label"] = "snow"
        ops.extend([["compact", dur(3600), dur(3600)], ["compact", dur(3600), dur(3600)], ["len"]])
        # The age counts from now, the time of the last record.
        now = _ctx(now=NOW_US + 14_400_000_000)
        case.call(name, now, {"compact_count": len(offsets)}, fresh(ops))
    return case


def record() -> list[Case]:
    """The cases."""
    with _bundled_zone_data(), _frozen_clock(), _quiet():
        return [_basic_case(), _edit_case(), _json_case(), _series_case(), _compact_case()]
