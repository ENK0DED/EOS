"""Golden cases of ``akkudoktoreos.devices.appliancemasks``.

The wrappers take the descriptors of ``parity.targets.datetimeutil`` (date-times) and of
``parity.targets.timewindow`` (a window as the dict of its fields) and run in the context
of ``datetimeutil`` (frozen clock, bundled zone data, pendulum's local zone of the call).

``OrderMasks`` keeps the openings of each local day from one call to the next, so
``order_masks`` builds one and runs a list of calls on it in their order: ``["of_run",
start]``, ``["of_samples", midnight, now, step]``, ``["of_past", midnight, now]``,
``["whole", start]``, ``["stretches", first, step, count, run]`` and ``["days"]`` (the
moments of the midnights it keeps). A set of masks is recorded as its sorted list. An int
beyond 64 bits (a mask of more than 63 cycles, a run, a count) is passed and recorded as
``{"kind": "bigint", "text": ...}`` (``appliancehistory.py_int``).
"""

from typing import Any, Optional

import numpy as np

from akkudoktoreos.config import configabc
from akkudoktoreos.devices import appliancemasks as am
from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets.appliancehistory import int_of, py_int
from parity.targets import timewindow as tw_target
from parity.targets.datetimeutil import _ctx, _dt, _tz, decode, encode
from parity.targets.timewindow import _date, _dur, _time

SEED = 20270211
NAN = float("nan")
INF = float("inf")


def constants() -> dict[str, Any]:
    """Return the module constants of ``appliancemasks``."""
    return {"SECOND": am.SECOND, "MINUTE": am.MINUTE}


# ---------------------------------------------------------------- wrappers


def _windows(windows: list[dict[str, Any]]) -> list[configabc.TimeWindow]:
    return [tw_target._window(desc) for desc in windows]


def us(ctx: dict[str, Any], moment: Any) -> Any:
    """``_us(moment)``."""
    return dtu_target._call(ctx, lambda: am._us(decode(moment)))


def allows(intervals: list[list[Any]], start: Any, run: Any, merge: bool) -> bool:
    """``_allows(intervals, start, run, merge)`` of the openings as tuples."""
    return am._allows(
        [(int_of(opening), int_of(closing)) for opening, closing in intervals],
        int_of(start),
        int_of(run),
        merge,
    )


def openings(ctx: dict[str, Any], windows: list[dict[str, Any]], day: Any) -> Any:
    """``OrderMasks._openings(windows, day)``: the openings as pairs."""
    return dtu_target._call(
        ctx,
        lambda: [list(pair) for pair in am.OrderMasks._openings(_windows(windows), decode(day))],
    )


def _ints(values: Any) -> list[Any]:
    return [py_int(value) for value in sorted(values)]


def _run(masks: am.OrderMasks, call: list[Any]) -> Any:
    name, *args = call
    if name == "of_run":
        return _ints(masks.of_run(decode(args[0])))
    if name == "of_samples":
        return _ints(masks.of_samples(decode(args[0]), decode(args[1]), int_of(args[2])))
    if name == "of_past":
        return _ints(masks.of_past(decode(args[0]), decode(args[1])))
    if name == "whole":
        return py_int(masks._whole(decode(args[0])))
    if name == "stretches":
        step, count, run = (int_of(arg) for arg in args[1:])
        starts, points = masks._stretches(decode(args[0]), step, count, run)
        return [[py_int(start) for start in starts], [py_int(point) for point in points]]
    if name == "days":
        return _ints(masks._days)
    raise ValueError(f"unknown call {name}")


def order_masks(
    ctx: dict[str, Any],
    shared: Optional[list[dict[str, Any]]],
    cycles: list[list[dict[str, Any]]],
    run_seconds: float,
    calls: list[list[Any]],
) -> Any:
    """``OrderMasks(shared, cycles, run_seconds)`` and the result of each call in order."""

    def run() -> Any:
        masks = am.OrderMasks(
            None if shared is None else _windows(shared),
            [_windows(windows) for windows in cycles],
            run_seconds,
        )
        return [_run(masks, call) for call in calls]

    return dtu_target._call(ctx, run)


def order_masks_fields(ctx: dict[str, Any], run_seconds: float) -> Any:
    """``OrderMasks(None, [], run_seconds)``: ``run``, ``duration`` and ``samples``."""

    def run() -> Any:
        masks = am.OrderMasks(None, [], run_seconds)
        return {
            "run": py_int(masks.run),
            "duration": encode(masks.duration),
            "samples": py_int(masks.samples),
        }

    return dtu_target._call(ctx, run)


# ---------------------------------------------------------------- inputs

BERLIN = _tz("Europe/Berlin")
LAGOS = _tz("Africa/Lagos")
NEW_YORK = _tz("America/New_York")
SANTIAGO = _tz("America/Santiago")
LORD_HOWE = _tz("Australia/Lord_Howe")
UTC = _tz("UTC")


def _window(
    start: tuple[int, int], hours: float = 0, end: Optional[tuple[int, int]] = None, **extra: Any
) -> dict[str, Any]:
    window: dict[str, Any] = {"start_time": _time(start)}
    if hours:
        window["duration"] = _dur(minutes=round(hours * 60))
    if end is not None:
        window["end_time"] = _time(end)
    window.update(extra)
    return window


# Households: the windows of all cycles (None without) and those of each cycle.
HOUSEHOLDS: dict[str, tuple[Optional[list[dict[str, Any]]], list[list[dict[str, Any]]]]] = {
    "dishwasher, two cycles": (
        None,
        [[_window((6, 0), 6)], [_window((17, 0), end=(23, 0))]],
    ),
    "washing machine, daytime": ([_window((8, 0), 12)], [[]]),
    "dryer, night and weekend": (
        [
            _window((22, 0), 8),
            _window((9, 0), 10, day_of_week=5),
            _window((9, 0), 10, day_of_week=6),
        ],
        [[], []],
    ),
    "overlapping cycle windows": (
        None,
        [
            [_window((6, 0), 3), _window((8, 30), 3)],
            [_window((10, 0), 2), _window((11, 0), 4)],
            [_window((1, 0), 2, date=_date((2024, 3, 31))), _window((14, 0), 1, month=10)],
        ],
    ),
    "across midnight and multi day": (
        [_window((20, 0), 30)],
        [[_window((23, 30), 2)], [_window((0, 15), end=(0, 10))]],
    ),
    "nonexistent and repeated hours": (
        None,
        [[_window((2, 30), 1)], [_window((2, 0), end=(3, 0))]],
    ),
    "no restriction": (None, [[], [], []]),
    "shared only, no cycle": ([_window((7, 0), 2)], []),
    "weekday names": (None, [[_window((6, 0), 6, day_of_week="Monday")]]),
}


def _days(tz: dict[str, Any], dates: list[tuple[int, int, int]]) -> dict[str, dict[str, Any]]:
    return {f"{y}-{m:02}-{d:02}": _dt((y, m, d, 0, 0, 0), tz) for y, m, d in dates}


DAYS = {
    "berlin": (BERLIN, [(2024, 3, 31), (2024, 10, 27), (2024, 6, 15), (2024, 3, 30)]),
    "new york": (NEW_YORK, [(2024, 3, 10), (2024, 11, 3)]),
    "santiago": (SANTIAGO, [(2024, 9, 8), (2024, 4, 6)]),
    "lord howe": (LORD_HOWE, [(2024, 4, 7), (2024, 10, 6)]),
    "utc": (UTC, [(2024, 6, 15)]),
}


def _at(tz: Optional[dict[str, Any]], fields: tuple[int, ...], **extra: Any) -> dict[str, Any]:
    return _dt(fields, tz, **extra)


def _scenario_calls(tz: dict[str, Any], date: tuple[int, int, int]) -> list[list[Any]]:
    y, m, d = date
    midnight = _at(tz, (y, m, d, 0, 0, 0))
    return [
        ["of_run", _at(tz, (y, m, d, 6, 10, 0))],
        ["of_run", _at(tz, (y, m, d, 1, 59, 30, 250000))],
        ["of_run", _at(tz, (y, m, d, 22, 45, 0))],
        ["whole", _at(tz, (y, m, d, 16, 30, 0))],
        ["of_samples", midnight, _at(tz, (y, m, d, 23, 50, 0)), 15],
        ["of_samples", midnight, _at(tz, (y, m, d, 12, 0, 0)), 60],
        ["of_past", midnight, _at(tz, (y, m, d, 13, 7, 0))],
        ["stretches", _at(tz, (y, m, d, 5, 0, 0)), am.MINUTE, 120, am.SECOND],
        ["days"],
    ]


def _households_case() -> Case:
    case = dtu_target._case(
        "appliance/masks/order_masks",
        order_masks,
        "Households (a dishwasher with a morning and an evening cycle, a washing machine in "
        "daytime, a dryer at night and on the weekend, overlapping, cross-midnight, multi-day "
        "and DST-hour windows) on DST days of 23 and 25 hours in Berlin, New York, Santiago "
        "(midnight skipped) and Lord Howe (30 minutes), runs of 15 minutes to over a day, "
        "and each call kind on one OrderMasks in order.",
    )
    runs = [5400.0, 7200.0, 900.0, 61.5, 9000.0, 90000.0]
    index = 0
    for household, (shared, cycles) in HOUSEHOLDS.items():
        for place, (tz, dates) in DAYS.items():
            for date in dates:
                run_seconds = runs[index % len(runs)]
                index += 1
                label = f"{household}, {place} {date[0]}-{date[1]:02}-{date[2]:02}, {run_seconds} s"
                case.call(
                    label,
                    _ctx("Europe/Berlin"),
                    shared,
                    cycles,
                    run_seconds,
                    _scenario_calls(tz, date),
                )
    return case


def _edge_case() -> Case:
    case = dtu_target._case(
        "appliance/masks/order_masks_edges",
        order_masks,
        "Edges of OrderMasks: the openings kept by the moment of midnight across zones, "
        "steps of 0 and negative steps (one from before midnight over three hourly cycles), "
        "counts of 0 and less, a start before the midnight of "
        "its day, now before midnight, runs of 0 and below a minute, naive, pydantic, folded "
        "and stdlib date-times, and every error of the constructor.",
    )
    shared, cycles = HOUSEHOLDS["dishwasher, two cycles"]
    berlin_day = _at(BERLIN, (2024, 3, 31, 0, 0, 0))
    lagos_day = _at(LAGOS, (2024, 3, 31, 0, 0, 0))
    lagos_run = _at(LAGOS, (2024, 3, 31, 5, 30, 0))
    berlin_run = _at(BERLIN, (2024, 3, 31, 5, 30, 0))
    ctx = _ctx("Europe/Berlin")
    case.call(
        "a day of Lagos kept for Berlin",
        ctx,
        shared,
        cycles,
        5400.0,
        [["of_run", lagos_run], ["of_run", berlin_run], ["days"]],
    )
    case.call(
        "a day of Berlin kept for Lagos",
        ctx,
        shared,
        cycles,
        5400.0,
        [["of_run", berlin_run], ["of_run", lagos_run], ["days"]],
    )
    case.call(
        "each on its own, Berlin",
        ctx,
        shared,
        cycles,
        5400.0,
        [["of_samples", berlin_day, _at(BERLIN, (2024, 3, 31, 12, 0, 0)), 15]],
    )
    case.call(
        "each on its own, Lagos",
        ctx,
        shared,
        cycles,
        5400.0,
        [["of_samples", lagos_day, _at(LAGOS, (2024, 3, 31, 12, 0, 0)), 15]],
    )
    noon = _at(BERLIN, (2024, 6, 15, 12, 0, 0))
    june = _at(BERLIN, (2024, 6, 15, 0, 0, 0))
    for step in (0, -15, -1, 7, 1440, 10**6):
        case.call(
            f"of_samples, step {step}",
            ctx,
            shared,
            cycles,
            3600.0,
            [["of_samples", june, noon, step]],
        )
    case.call(
        "of_samples, step 0, no windows", ctx, None, [[]], 3600.0, [["of_samples", june, noon, 0]]
    )
    # A negative step from 15 minutes before midnight: the second sample lies before the
    # first start, and its slice `points[-1:last]` begins at the last point, the window of
    # 02:00 (mask 4), which `points[0:last]` would join to the others (7).
    hourly = [[_window((0, 0), 1)], [_window((1, 0), 1)], [_window((2, 0), 1)]]
    case.call(
        "of_samples, step -15 from before midnight, three hourly cycles",
        _ctx("UTC"),
        None,
        hourly,
        10800.0,
        [["of_samples", _at(UTC, (2024, 1, 1, 0, 0, 0)), _at(UTC, (2023, 12, 31, 23, 45, 0)), -15]],
    )
    case.call(
        "now before midnight",
        ctx,
        shared,
        cycles,
        3600.0,
        [
            ["of_samples", june, _at(BERLIN, (2024, 6, 14, 23, 0, 0)), 15],
            ["of_past", june, _at(BERLIN, (2024, 6, 14, 23, 0, 0))],
            ["of_past", june, june],
            ["of_samples", june, june, 15],
        ],
    )
    for step, count in ((am.MINUTE, 0), (am.MINUTE, -3), (0, 5), (-am.MINUTE, 30), (1, 1)):
        case.call(
            f"stretches, step {step}, count {count}",
            ctx,
            shared,
            cycles,
            3600.0,
            [["stretches", _at(BERLIN, (2024, 6, 15, 5, 59, 0)), step, count, am.SECOND]],
        )
    case.call(
        "stretches without thresholds, step 0",
        ctx,
        None,
        [[]],
        3600.0,
        [["stretches", june, 0, 10, am.SECOND]],
    )
    # In Santiago 2024-09-08 begins at 01:00: 00:30 is moved to 01:30.
    case.call(
        "a start before its midnight",
        ctx,
        shared,
        cycles,
        3600.0,
        [["of_run", _at(SANTIAGO, (2024, 9, 8, 0, 30, 0))], ["days"]],
    )
    # The raw 00:30 with fold 1 lies before the normalized midnight 01:00 of its day; a
    # positive step needs the last day too: the opening of 2024-09-07 22:00 for 2 h covers
    # the first stretch only from there.
    case.call(
        "stretches from 00:30 fold 1 in Santiago, an opening of the day before",
        ctx,
        None,
        [[_window((22, 0), 2, date=_date((2024, 9, 7)))]],
        3600.0,
        [
            [
                "stretches",
                _dt((2024, 9, 8, 0, 30, 0), SANTIAGO, fold=1),
                60 * am.MINUTE,
                80,
                am.SECOND,
            ]
        ],
    )
    for run_seconds in (0.0, -0.0, 30.0, 59.999, 60.0, 60.000001, 86399.5, 86400.0, 172800.25):
        case.call(
            f"run of {run_seconds} s",
            ctx,
            shared,
            cycles,
            run_seconds,
            [
                ["of_run", _at(BERLIN, (2024, 10, 27, 5, 59, 59, 500000))],
                [
                    "of_past",
                    _at(BERLIN, (2024, 10, 27, 0, 0, 0)),
                    _at(BERLIN, (2024, 10, 27, 6, 0, 0)),
                ],
            ],
        )
    for run_seconds in (-120.0, NAN, INF, -INF, 1e30, 8.64e13, 8.64e13 * 1.0000001):
        case.call(f"constructor, {run_seconds} s", ctx, shared, cycles, run_seconds, [])
    for label, start in (
        ("naive", _at(None, (2024, 6, 15, 6, 0, 0))),
        ("pydantic", _dt((2024, 10, 27, 1, 30, 0), BERLIN, "pydantic")),
        ("fold", _dt((2024, 10, 27, 2, 30, 0), BERLIN, fold=1)),
        ("no fold", _dt((2024, 10, 27, 2, 30, 0), BERLIN)),
        ("nonexistent", _dt((2024, 3, 31, 2, 30, 0), BERLIN)),
        ("stdlib", _dt((2024, 6, 15, 6, 0, 0), BERLIN, "stdlib")),
    ):
        for local in ("Europe/Berlin", "America/New_York"):
            case.call(
                f"{label} start, local {local}",
                _ctx(local),
                shared,
                cycles,
                5400.0,
                [["of_run", start], ["whole", start], ["days"]],
            )
    for zone in ("Europe/Berlin", "America/New_York"):
        case.call(
            f"naive start, process zone {zone}",
            _ctx("Europe/Berlin", tz=zone),
            shared,
            cycles,
            5400.0,
            [["of_run", _at(None, (2024, 6, 15, 6, 0, 0))], ["days"]],
        )
    case.call(
        "stdlib without windows",
        ctx,
        None,
        [[], []],
        5400.0,
        [["of_run", _dt((2024, 6, 15, 6, 0, 0), BERLIN, "stdlib")]],
    )
    case.call(
        "stdlib whole without windows",
        ctx,
        None,
        [[], []],
        90000.0,
        [["whole", _dt((2024, 10, 26, 6, 0, 0), BERLIN, "stdlib")]],
    )
    case.call(
        "a weekday name, validated to its number",
        ctx,
        *HOUSEHOLDS["weekday names"],
        3600.0,
        [["of_run", _at(BERLIN, (2024, 6, 17, 7, 0, 0))]],
    )
    # 90000 s is 1 day 1 hour: pendulum adds the day on the wall clock (25 hours here).
    fall = _at(BERLIN, (2024, 10, 26, 6, 0, 0))
    case.call(
        "a run over the fall DST change",
        ctx,
        None,
        [[_window((5, 0), 25)]],
        90000.0,
        [["whole", fall], ["of_run", fall]],
    )
    case.call(
        "of_samples back from midnight",
        ctx,
        None,
        [[_window((0, 30), 3)]],
        7200.0,
        [["of_samples", june, _at(BERLIN, (2024, 6, 14, 23, 0, 0)), -15]],
    )
    case.call(
        "a sample at the next midnight",
        ctx,
        None,
        [[_window((0, 0), 1, day_of_week=6)]],
        3600.0,
        [["stretches", _at(BERLIN, (2024, 6, 15, 23, 0, 0)), am.MINUTE, 61, am.SECOND], ["days"]],
    )
    case.call(
        "one start, a window opens at the end of its run",
        ctx,
        None,
        [[_window((6, 0), 2)]],
        5400.0,
        [
            [
                "of_samples",
                _at(BERLIN, (2024, 6, 15, 4, 30, 0)),
                _at(BERLIN, (2024, 6, 15, 4, 30, 0)),
                15,
            ]
        ],
    )
    # The run from 04:15 ends at 05:45, when the second window opens: it is not touched.
    case.call(
        "two starts, a window opens at the end of the first run",
        ctx,
        None,
        [[_window((4, 0), end=(4, 20))], [_window((5, 45), 2)]],
        5400.0,
        [
            [
                "of_samples",
                _at(BERLIN, (2024, 6, 15, 4, 15, 0)),
                _at(BERLIN, (2024, 6, 15, 4, 30, 0)),
                15,
            ]
        ],
    )
    seventy = [[_window((hour % 24, 0), 2)] for hour in range(70)]
    case.call(
        "70 cycles",
        ctx,
        None,
        seventy,
        5400.0,
        [
            ["of_run", _at(BERLIN, (2024, 6, 15, 6, 30, 0))],
            ["whole", _at(BERLIN, (2024, 6, 15, 23, 30, 0))],
            ["of_samples", june, noon, 15],
            ["of_past", june, noon],
            ["stretches", _at(BERLIN, (2024, 6, 15, 5, 59, 0)), am.MINUTE, 300, am.SECOND],
        ],
    )
    case.call(
        "70 cycles, one window for all",
        ctx,
        [_window((0, 0), 24)],
        [[_window((0, 0), 24)] for _ in range(70)],
        3600.0,
        [["of_run", noon], ["whole", noon]],
    )
    for label, step, count, run in (
        ("step 2**64", 2**64, 1, am.SECOND),
        ("step -2**62, count 2", -(2**62), 2, am.SECOND),
        ("step -2**62, count 2**70", -(2**62), 2**70, am.SECOND),
        ("step -2**64, count 3", -(2**64), 3, am.SECOND),
        ("run 2**70", am.MINUTE, 30, 2**70),
        ("run -2**70", am.MINUTE, 30, -(2**70)),
    ):
        case.call(
            f"stretches, {label}",
            ctx,
            shared,
            cycles,
            3600.0,
            [
                [
                    "stretches",
                    _at(BERLIN, (2024, 6, 15, 5, 59, 0)),
                    py_int(step),
                    py_int(count),
                    py_int(run),
                ]
            ],
        )
    for step in (2**62, -(2**62), 2**64, -(2**64)):
        case.call(
            f"of_samples, step {step}",
            ctx,
            shared,
            cycles,
            3600.0,
            [["of_samples", june, noon, py_int(step)]],
        )
    case.call(
        "shared windows that meet",
        ctx,
        [_window((6, 0), 3), _window((8, 30), 3)],
        [[]],
        14400.0,
        [
            ["of_run", _at(BERLIN, (2024, 6, 15, 6, 30, 0))],
            ["whole", _at(BERLIN, (2024, 6, 15, 6, 30, 0))],
        ],
    )
    return case


def _random_window(rng: np.random.Generator) -> dict[str, Any]:
    start = (int(rng.integers(0, 24)), int(rng.choice([0, 15, 30, 45])))
    kind = int(rng.integers(0, 4))
    if kind == 0:
        window = _window(start, hours=float(rng.choice([0.5, 1.0, 2.5, 6.0, 13.0, 26.0])))
    elif kind == 1:
        window = _window(start, end=(int(rng.integers(0, 24)), int(rng.choice([0, 20, 40]))))
    elif kind == 2:
        window = _window(
            start, hours=float(rng.choice([1.0, 4.0])), day_of_week=int(rng.integers(0, 7))
        )
    else:
        window = _window(start, hours=3.0, month=int(rng.integers(1, 13)))
    return window


def _sweep_case(rng: np.random.Generator) -> Case:
    case = dtu_target._case(
        "appliance/masks/order_masks_sweep",
        order_masks,
        "A seeded sweep of random households (shared windows or none, one to four cycles of "
        "random windows) and random starts around the DST changes of Berlin and New York.",
    )
    zones = [
        (BERLIN, [(2024, 3, 31), (2024, 10, 27), (2024, 7, 4)]),
        (NEW_YORK, [(2024, 3, 10), (2024, 11, 3)]),
    ]
    for index in range(40):
        shared = (
            None
            if rng.random() < 0.5
            else [_random_window(rng) for _ in range(int(rng.integers(1, 3)))]
        )
        cycles = [
            []
            if rng.random() < 0.2
            else [_random_window(rng) for _ in range(int(rng.integers(1, 3)))]
            for _ in range(int(rng.integers(1, 5)))
        ]
        tz, dates = zones[int(rng.integers(0, len(zones)))]
        y, m, d = dates[int(rng.integers(0, len(dates)))]
        run_seconds = float(rng.choice([900.0, 3600.0, 5400.0, 6300.0, 7260.5, 10800.0]))
        calls: list[list[Any]] = []
        for _ in range(3):
            hour, minute, second = (
                int(rng.integers(0, 24)),
                int(rng.integers(0, 60)),
                int(rng.integers(0, 60)),
            )
            calls.append(["of_run", _at(tz, (y, m, d, hour, minute, second))])
        midnight = _at(tz, (y, m, d, 0, 0, 0))
        now = _at(tz, (y, m, d, int(rng.integers(0, 24)), int(rng.integers(0, 60)), 0))
        calls.append(["of_samples", midnight, now, int(rng.choice([15, 30, 60]))])
        calls.append(["of_past", midnight, now])
        case.call(f"random {index}", _ctx("Europe/Berlin"), shared, cycles, run_seconds, calls)
    return case


def _part_cases() -> list[Case]:
    usc = dtu_target._case(
        "appliance/masks/us",
        us,
        "_us of date-times: whole microseconds of the float time stamp, rounded half to even.",
    )
    for label, moment in (
        ("berlin", _at(BERLIN, (2024, 3, 31, 3, 0, 0, 1))),
        ("far future", _at(UTC, (9999, 12, 31, 23, 59, 59, 999999))),
        ("far past", _at(UTC, (1, 1, 1, 0, 0, 0, 1))),
        ("naive", _at(None, (2024, 6, 15, 12, 0, 0, 500001))),
        ("stdlib", _dt((2024, 6, 15, 12, 0, 0, 7), BERLIN, "stdlib")),
        ("epoch", _at(UTC, (1970, 1, 1, 0, 0, 0))),
        ("before epoch", _at(UTC, (1969, 12, 31, 23, 59, 59, 999999))),
    ):
        usc.call(label, _ctx("Europe/Berlin"), moment)
    # A naive date-time is read in the zone of the process (TZ).
    for zone in ("Europe/Berlin", "America/New_York", "Australia/Lord_Howe"):
        usc.call(
            f"naive, process zone {zone}",
            _ctx("Europe/Berlin", tz=zone),
            _at(None, (2024, 1, 1, 0, 0, 0)),
        )
    allowsc = Case(
        "appliance/masks/allows",
        allows,
        "_allows of openings: one opening covers the run, or with merge openings that meet "
        "or overlap; unsorted, touching at an end, empty, of zero length and a run of 0.",
    )
    intervals = [[10, 20], [30, 40], [18, 31], [50, 60], [60, 70], [45, 45]]
    for start, run in (
        (10, 10),
        (10, 25),
        (12, 28),
        (41, 4),
        (50, 20),
        (49, 2),
        (45, 0),
        (70, 0),
        (0, 0),
        (35, -5),
    ):
        for merge in (False, True):
            allowsc.call(f"{start}+{run}, merge {merge}", intervals, start, run, merge)
    allowsc.call("empty", [], 0, 0, True)
    allowsc.call("gap", [[0, 10], [11, 20]], 0, 20, True)
    for label, intervals, start, run in (
        ("start 2**127 - 1", [[0, 1]], 2**127 - 1, 1),
        ("start 2**127 - 1, wide opening", [[0, 2**128]], 2**127 - 1, 1),
        ("run 2**64", [[-(2**200), 2**200]], 2**127, 2**64),
        ("start -2**127", [[-(2**127), 0]], -(2**127), 2**126),
        ("merged beyond 64 bits", [[0, 2**64], [2**64, 2**65]], 1, 2**65 - 1),
        ("merged, a gap beyond 64 bits", [[0, 2**64], [2**64 + 1, 2**65]], 1, 2**65 - 1),
    ):
        for merge in (False, True):
            allowsc.call(
                f"{label}, merge {merge}",
                [[py_int(opening), py_int(closing)] for opening, closing in intervals],
                py_int(start),
                py_int(run),
                merge,
            )
    openingsc = dtu_target._case(
        "appliance/masks/openings",
        openings,
        "OrderMasks._openings: windows from the days before that reach into the day, date, "
        "weekday and month restrictions, windows over the DST changes, and stdlib days.",
    )
    for household, (shared, cycles) in HOUSEHOLDS.items():
        windows = (shared or []) + [w for c in cycles for w in c]
        for place, (tz, dates) in DAYS.items():
            for y, m, d in dates[:2]:
                openingsc.call(
                    f"{household}, {place} {y}-{m:02}-{d:02}",
                    _ctx("Europe/Berlin"),
                    windows,
                    _at(tz, (y, m, d, 0, 0, 0)),
                )
    openingsc.call(
        "stdlib",
        _ctx("Europe/Berlin"),
        [_window((6, 0), 1)],
        _dt((2024, 6, 15, 0, 0, 0), BERLIN, "stdlib"),
    )
    openingsc.call(
        "stdlib, no window",
        _ctx("Europe/Berlin"),
        [],
        _dt((2024, 6, 15, 0, 0, 0), BERLIN, "stdlib"),
    )
    openingsc.call(
        "a long window",
        _ctx("Europe/Berlin"),
        [_window((12, 0), 24 * 9 + 0.5)],
        _at(BERLIN, (2024, 3, 31, 0, 0, 0)),
    )
    fields = dtu_target._case(
        "appliance/masks/order_masks_fields",
        order_masks_fields,
        "The fields run, duration and samples of OrderMasks for runs of odd lengths.",
    )
    for run_seconds in (5400.0, 61.5, 0.1, 1e-7, 3.5e-7, 59.9999999, 0.0, -90.0, 1e9, 123456.789):
        fields.call(f"{run_seconds} s", _ctx("Europe/Berlin"), run_seconds)
    known = Case("appliance/masks/constants", constants, "The module constants.")
    known.call("constants")
    return [known, usc, allowsc, openingsc, fields]


def record() -> list[Case]:
    """Return the cases of ``appliancemasks``."""
    dtu_target._check_versions()
    rng = np.random.default_rng(SEED)
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        return [*_part_cases(), _households_case(), _edge_case(), _sweep_case(rng)]
