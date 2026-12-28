"""Golden cases of ``akkudoktoreos.optimization.reserve`` and ``fullcharge``.

``reserve_targets`` and ``ReserveTargets`` take plain values. The time windows of the
reserve (``default_reserve_time_windows``, ``reserve_window_mask``,
``reserve_window_percent``, ``reserve_load_margin_wh``) and the functions of ``fullcharge`` take date-times and windows:
their wrappers take the descriptors of ``parity.targets.datetimeutil`` (date-times) and of
``parity.targets.timewindow`` (a window as the dict of its fields, a ``ValueTimeWindow``
with ``value``), and run in the context of ``datetimeutil`` (frozen clock, bundled zone
data, pendulum's local zone of the call). A sample of ``fullcharge`` is a list of the
descriptor of its time and its value as it is.
"""

from typing import Any, Optional

import numpy as np

from akkudoktoreos.config import configabc
from akkudoktoreos.optimization import fullcharge as fc
from akkudoktoreos.optimization import reserve as rs
from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets import timewindow as tw_target
from parity.targets.appliancehistory import int_of, py_int
from parity.targets.datetimeutil import _ctx, _dt, _tz, decode
from parity.targets.timewindow import _date, _dur, _time

SEED = 20270103
NAN = float("nan")
INF = float("inf")


def constants() -> dict[str, Any]:
    """Return the module constants of ``reserve`` and ``fullcharge`` the port has."""
    return {
        "DEFAULT_RESERVE_WINDOW_START": rs.DEFAULT_RESERVE_WINDOW_START,
        "DEFAULT_RESERVE_WINDOW_DURATION": rs.DEFAULT_RESERVE_WINDOW_DURATION,
        "FULL_CHARGE_MIN_LEAD_HOURS": fc.FULL_CHARGE_MIN_LEAD_HOURS,
    }


# ---------------------------------------------------------------- wrappers with dates


def _sequence(windows: list[dict[str, Any]]) -> configabc.TimeWindowSequence:
    return configabc.TimeWindowSequence(windows=[tw_target._window(desc) for desc in windows])


def default_reserve_time_windows(ctx: dict[str, Any]) -> Any:
    """``default_reserve_time_windows()``: the fields of each window."""

    def run() -> Any:
        sequence = rs.default_reserve_time_windows()
        return [tw_target._encode_window(window) for window in sequence.windows]

    return dtu_target._call(ctx, run)


def reserve_window_mask(
    ctx: dict[str, Any],
    windows: list[dict[str, Any]],
    slot0_datetime: Any,
    start_slot: int,
    end_slot: int,
    slot_seconds: Any,
) -> Any:
    """``reserve_window_mask`` of a ``TimeWindowSequence`` of the windows."""
    return dtu_target._call(
        ctx,
        lambda: rs.reserve_window_mask(
            _sequence(windows), decode(slot0_datetime), start_slot, end_slot, slot_seconds
        ),
    )


def reserve_window_percent(
    ctx: dict[str, Any],
    windows: list[dict[str, Any]],
    reserve_percent: Optional[float],
    slot0_datetime: Any,
    start_slot: int,
    end_slot: int,
    slot_seconds: Any,
) -> Any:
    """``reserve_window_percent`` of a ``TimeWindowSequence`` of the windows."""
    return dtu_target._call(
        ctx,
        lambda: rs.reserve_window_percent(
            _sequence(windows),
            reserve_percent,
            decode(slot0_datetime),
            start_slot,
            end_slot,
            slot_seconds,
        ),
    )


def reserve_load_margin_wh(
    ctx: dict[str, Any],
    windows: list[dict[str, Any]],
    reserve_percent: Optional[float],
    min_soc_percent: float,
    max_soc_percent: float,
    capacity_wh: float,
    slot0_datetime: Any,
    start_slot: int,
    end_slot: int,
    slot_seconds: Any,
    first_slot_fraction: float = 1.0,
) -> Any:
    """``reserve_load_margin_wh`` of a ``TimeWindowSequence`` of the windows."""
    return dtu_target._call(
        ctx,
        lambda: rs.reserve_load_margin_wh(
            _sequence(windows),
            reserve_percent,
            min_soc_percent,
            max_soc_percent,
            capacity_wh,
            decode(slot0_datetime),
            start_slot,
            end_slot,
            slot_seconds,
            first_slot_fraction,
        ),
    )


def reserve_import_threshold_w_each(planned_import_w: np.ndarray) -> np.ndarray:
    """Call ``reserve_import_threshold_w`` once per planned import."""
    return np.array([rs.reserve_import_threshold_w(float(v)) for v in planned_import_w])


def _samples(samples: list[list[Any]]) -> list[tuple[Any, Any]]:
    """The samples; an int beyond 64 bits is a bigint descriptor (``py_int``)."""
    return [(decode(date), decode(int_of(value))) for date, value in samples]


def full_charge_deadline(
    ctx: dict[str, Any], samples: list[list[Any]], now: Any, interval_days: Any, detect: Any
) -> Any:
    """``full_charge_deadline(samples, now, interval_days, detect_percentage)``."""
    return dtu_target._call(
        ctx,
        lambda: fc.full_charge_deadline(_samples(samples), decode(now), interval_days, detect),
    )


def valid_samples(ctx: dict[str, Any], samples: list[list[Any]], now: Any) -> Any:
    """``_valid_samples(samples, now)``."""
    return dtu_target._call(ctx, lambda: fc._valid_samples(_samples(samples), decode(now)))


def completion_counter_deadline(
    ctx: dict[str, Any], samples: list[list[Any]], now: Any, interval_days: Any
) -> Any:
    """``completion_counter_deadline(samples, now, interval_days)``."""
    return dtu_target._call(
        ctx,
        lambda: fc.completion_counter_deadline(_samples(samples), decode(now), interval_days),
    )


def full_charge_hold_start(
    ctx: dict[str, Any], samples: list[list[Any]], now: Any, detect: Any
) -> Any:
    """``full_charge_hold_start(samples, now, detect_percentage)``."""
    return dtu_target._call(
        ctx, lambda: fc.full_charge_hold_start(_samples(samples), decode(now), detect)
    )


def enforced_full_charge_deadline(ctx: dict[str, Any], deadline: Any, now: Any) -> Any:
    """``enforced_full_charge_deadline(deadline, now)``."""
    return dtu_target._call(
        ctx, lambda: fc.enforced_full_charge_deadline(decode(deadline), decode(now))
    )


# ---------------------------------------------------------------- inputs with dates

BERLIN = _tz("Europe/Berlin")
NEW_YORK = _tz("America/New_York")
LORD_HOWE = _tz("Australia/Lord_Howe")
UTC = _tz("UTC")

DEFAULT_WINDOW = {"start_time": _time((6, 0)), "duration": _dur(hours=16)}
RESERVE_WINDOWS: dict[str, list[dict[str, Any]]] = {
    "default": [DEFAULT_WINDOW],
    "evening and night": [
        {"start_time": _time((17, 0)), "duration": _dur(hours=4)},
        {"start_time": _time((22, 0)), "end_time": _time((2, 30))},
    ],
    "restricted": [
        {"start_time": _time((7, 0)), "duration": _dur(hours=3), "day_of_week": 6},
        {"start_time": _time((1, 30)), "duration": _dur(hours=2), "date": _date((2024, 3, 31))},
        {"start_time": _time((12, 0)), "duration": _dur(hours=6), "month": 10},
    ],
    "nonexistent start": [{"start_time": _time((2, 30)), "duration": _dur(minutes=45)}],
    "multi day": [{"start_time": _time((20, 0)), "duration": "30 hours"}],
    "none": [],
}
VALUE_WINDOWS: dict[str, list[dict[str, Any]]] = {
    "values": [
        {"start_time": _time((6, 0)), "duration": _dur(hours=4), "value": 35.5},
        {"start_time": _time((8, 0)), "duration": _dur(hours=6), "value": 12.25},
        {"start_time": _time((17, 0)), "duration": _dur(hours=5)},
    ],
    "zeros and infinity": [
        {"start_time": _time((0, 0)), "duration": _dur(hours=6), "value": -0.0},
        {"start_time": _time((6, 0)), "duration": _dur(hours=6), "value": 0.0},
        {"start_time": _time((12, 0)), "duration": _dur(hours=6), "value": float("inf")},
        {"start_time": _time((18, 0)), "duration": _dur(hours=6), "value": None},
    ],
}
SLOT0 = {
    "berlin spring": _dt((2024, 3, 30, 0, 0, 0), BERLIN),
    "berlin fall": _dt((2024, 10, 26, 0, 0, 0), BERLIN),
    "berlin summer, 10:20": _dt((2024, 6, 15, 10, 20, 30, 123456), BERLIN),
    "new york spring": _dt((2024, 3, 9, 12, 0, 0), NEW_YORK),
    "lord howe": _dt((2024, 4, 6, 0, 0, 0), LORD_HOWE),
    "utc": _dt((2024, 6, 15, 0, 0, 0), UTC),
    "pydantic": _dt((2024, 10, 27, 1, 0, 0), BERLIN, "pydantic"),
    "naive": _dt((2024, 6, 15, 4, 0, 0)),
    "fold": _dt((2024, 10, 27, 2, 30, 0), BERLIN, fold=1),
}


def _reserve_window_cases(rng: np.random.Generator) -> list[Case]:
    defaults = dtu_target._case(
        "objective/reserve/default_reserve_time_windows",
        default_reserve_time_windows,
        "The default window 06:00 for 16 hours, validated from its strings, with pendulum's "
        "local zone UTC, Europe/Berlin and America/New_York.",
    )
    for local in ("UTC", "Europe/Berlin", "America/New_York"):
        defaults.call(local, _ctx(local))
    mask = dtu_target._case(
        "objective/reserve/reserve_window_mask",
        reserve_window_mask,
        "reserve_window_mask: windows that cross midnight, restricted to a weekday, date or "
        "month, starting in a gap, of several days and none; slots of 3600, 900 and 600 s "
        "(ints) and of odd float lengths, from slot 0 and later slots, an empty and a "
        "reversed range, negative slots, over DST days of Berlin, New York and Lord Howe, "
        "naive, pydantic and stdlib slot origins, a product beyond 64 bits, random float "
        "slot lengths.",
    )
    percent = dtu_target._case(
        "objective/reserve/reserve_window_percent",
        reserve_window_percent,
        "reserve_window_percent: the value of the first window that contains a slot, the "
        "reserve for windows without a value or plain windows, None outside, values -0.0, "
        "0.0 and infinity, no reserve, the slot origins and lengths of reserve_window_mask.",
    )
    ctx = _ctx("Europe/Berlin")
    for name, windows in RESERVE_WINDOWS.items():
        for origin in ("berlin spring", "berlin fall"):
            for seconds in (3600, 900):
                mask.call(
                    f"{name}, {origin}, {seconds}",
                    ctx,
                    windows,
                    SLOT0[origin],
                    0,
                    48 * 3600 // seconds,
                    seconds,
                )
    for origin, slot0 in SLOT0.items():
        mask.call(f"origin {origin}, 3600", ctx, RESERVE_WINDOWS["default"], slot0, 0, 30, 3600)
        mask.call(
            f"origin {origin}, 1234.5",
            ctx,
            RESERVE_WINDOWS["evening and night"],
            slot0,
            3,
            70,
            1234.5,
        )
    windows = RESERVE_WINDOWS["evening and night"]
    slot0 = SLOT0["berlin spring"]
    mask.call("later slots", ctx, windows, slot0, 20, 40, 600)
    mask.call("empty range", ctx, windows, slot0, 5, 5, 3600)
    mask.call("reversed range", ctx, windows, slot0, 9, 2, 3600)
    mask.call("negative slots", ctx, windows, slot0, -30, -2, 3600)
    mask.call("float slot of an int value", ctx, windows, slot0, 0, 30, 3600.0)
    mask.call(
        "stdlib origin", ctx, windows, _dt((2024, 6, 15, 0, 0, 0), BERLIN, "stdlib"), 0, 2, 3600
    )
    mask.call(
        "stdlib origin, no slot",
        ctx,
        windows,
        _dt((2024, 6, 15, 0, 0, 0), BERLIN, "stdlib"),
        0,
        0,
        3600,
    )
    mask.call("product beyond 64 bits", ctx, windows, slot0, 2**62, 2**62 + 1, 4)
    # The lookup of `add` raises before the product is converted for `add(seconds=...)`.
    mask.call(
        "stdlib origin, product beyond 64 bits",
        ctx,
        windows,
        _dt((2024, 1, 1, 0, 0, 0), _tz("UTC"), "stdlib"),
        2,
        3,
        2**62,
    )
    mask.call("negative product beyond 64 bits", ctx, windows, slot0, -(2**62), -(2**62) + 1, 4)
    mask.call("product of 2**63 - 1", ctx, windows, slot0, 2**63 - 1, 2**63 - 1, 1)
    mask.call("product far out", ctx, windows, slot0, 2**40, 2**40 + 1, 3600)
    mask.call("float product far out", ctx, windows, slot0, 2**40, 2**40 + 1, 3600.0)
    mask.call(
        "new york zone", _ctx("America/New_York"), windows, SLOT0["new york spring"], 0, 40, 1800
    )
    for index in range(12):
        random_seconds = float(rng.uniform(300.0, 5400.0))
        name = list(RESERVE_WINDOWS)[index % 5]
        origin = list(SLOT0)[index % 6]
        mask.call(
            f"random {index}",
            ctx,
            RESERVE_WINDOWS[name],
            SLOT0[origin],
            int(rng.integers(0, 5)),
            int(rng.integers(20, 60)),
            random_seconds,
        )
    for name, windows in VALUE_WINDOWS.items():
        for reserve in (None, 20.0, 37.123456789):
            percent.call(
                f"{name}, reserve {reserve}",
                ctx,
                windows,
                reserve,
                SLOT0["berlin fall"],
                0,
                96,
                900,
            )
    percent.call(
        "plain windows",
        ctx,
        RESERVE_WINDOWS["evening and night"],
        15.5,
        SLOT0["berlin spring"],
        0,
        48,
        3600,
    )
    percent.call(
        "plain windows, no reserve",
        ctx,
        RESERVE_WINDOWS["default"],
        None,
        SLOT0["berlin spring"],
        0,
        48,
        3600,
    )
    percent.call(
        "mixed",
        ctx,
        VALUE_WINDOWS["values"] + RESERVE_WINDOWS["restricted"],
        8.0,
        SLOT0["berlin spring"],
        2,
        60,
        2700.5,
    )
    percent.call(
        "stdlib origin",
        ctx,
        VALUE_WINDOWS["values"],
        8.0,
        _dt((2024, 6, 15, 0, 0, 0), BERLIN, "stdlib"),
        0,
        2,
        3600,
    )
    percent.call(
        "stdlib origin, product beyond 64 bits",
        ctx,
        VALUE_WINDOWS["values"],
        8.0,
        _dt((2024, 1, 1, 0, 0, 0), _tz("UTC"), "stdlib"),
        2,
        3,
        2**62,
    )
    percent.call(
        "product beyond 64 bits",
        ctx,
        VALUE_WINDOWS["values"],
        8.0,
        SLOT0["berlin spring"],
        2**62,
        2**62 + 1,
        4,
    )
    for index in range(8):
        values = [
            {**window, "value": float(rng.uniform(0.0, 80.0))} if "value" in window else window
            for window in VALUE_WINDOWS["values"]
        ]
        origin = list(SLOT0)[index % 7]
        percent.call(
            f"random {index}",
            ctx,
            values,
            float(rng.uniform(0.0, 50.0)),
            SLOT0[origin],
            0,
            int(rng.integers(10, 80)),
            float(rng.uniform(600.0, 3600.0)),
        )
    return [defaults, mask, percent]


def _margin_cases() -> list[Case]:
    """Return the cases of the reserve as a margin on the load."""
    rng = np.random.default_rng(SEED + 1)
    case = dtu_target._case(
        "objective/reserve/reserve_load_margin_wh",
        reserve_load_margin_wh,
        "reserve_load_margin_wh: the windows and slot origins of reserve_window_mask over two "
        "days; windows with values that overlap (the first applies for the shared time), "
        "windows off the slot boundaries, of several days, of no duration and none; a run "
        "that starts inside a window, exactly at its start and one and two microseconds "
        "before it; a reserve below the minimum SoC and above the maximum; later, no and "
        "reversed slots; float slot lengths; stdlib, naive and pydantic origins; random runs.",
    )
    ctx = _ctx("Europe/Berlin")
    battery = (10.0, 95.0, 8000.0)
    for name, windows in RESERVE_WINDOWS.items():
        for origin in ("berlin spring", "berlin fall"):
            for seconds in (3600, 900):
                case.call(
                    f"{name}, {origin}, {seconds}",
                    ctx,
                    windows,
                    40.0,
                    *battery,
                    SLOT0[origin],
                    0,
                    48 * 3600 // seconds,
                    seconds,
                )
    for name, windows in VALUE_WINDOWS.items():
        for reserve in (None, 20.0, 37.123456789):
            case.call(
                f"{name}, reserve {reserve}",
                ctx,
                windows,
                reserve,
                *battery,
                SLOT0["berlin fall"],
                0,
                96,
                900,
            )
    # A later window that an earlier one covers in part, in whole, and in its middle.
    covered = [
        {"start_time": _time((8, 0)), "duration": _dur(hours=2), "value": 30.0},
        {"start_time": _time((7, 0)), "duration": _dur(hours=6), "value": 50.0},
        {"start_time": _time((8, 30)), "duration": _dur(minutes=45), "value": 90.0},
        {"start_time": _time((12, 0)), "duration": _dur(hours=3), "value": 20.0},
    ]
    case.call(
        "covered windows", ctx, covered, None, *battery, SLOT0["berlin summer, 10:20"], 0, 60, 1800
    )
    off = [
        {"start_time": _time((17, 10)), "duration": _dur(minutes=95)},
        {"start_time": _time((23, 50, 30)), "duration": _dur(minutes=7), "value": 60.0},
        {"start_time": _time((3, 0)), "duration": _dur(seconds=1), "value": 70.0},
        {"start_time": _time((4, 0)), "value": 80.0},
    ]
    for origin, slot0 in SLOT0.items():
        case.call(f"off the slots, origin {origin}", ctx, off, 33.3, *battery, slot0, 0, 110, 900)
        case.call(
            f"off the slots, origin {origin}, 1234.5",
            ctx,
            off,
            33.3,
            *battery,
            slot0,
            3,
            70,
            1234.5,
        )
    # The time of the run: slot 0 starts at 05:30, half of it is ahead, the run is at 06:00.
    half = _dt((2024, 6, 15, 5, 30, 0), BERLIN)
    for label, start in (
        ("at the start of the window", (6, 0)),
        ("a microsecond before the window", (6, 0, 0, 1)),
        ("two microseconds before the window", (6, 0, 0, 2)),
        ("inside the window", (5, 45)),
        ("inside the window that began before slot 0", (5, 0)),
    ):
        windows = [{"start_time": _time(start), "duration": _dur(hours=3)}]
        case.call(
            f"half a slot ahead, {label}", ctx, windows, 40.0, *battery, half, 0, 30, 3600, 0.5
        )
    windows = RESERVE_WINDOWS["default"]
    slot0 = SLOT0["berlin spring"]
    for fraction in (1.0, 0.999999, 0.25, 1e-9, 0.0, 1.5, -1.0, NAN):
        case.call(
            f"a first slot fraction of {fraction!r}",
            ctx,
            windows,
            40.0,
            *battery,
            _dt((2024, 6, 15, 5, 0, 0), BERLIN),
            0,
            30,
            3600,
            fraction,
        )
    for label, reserve, low, high, capacity in (
        ("a reserve below the minimum SoC", 5.0, 10.0, 95.0, 8000.0),
        ("a reserve above the maximum SoC", 99.0, 10.0, 95.0, 8000.0),
        ("a minimum SoC above the maximum", 50.0, 60.0, 40.0, 8000.0),
        ("no capacity", 50.0, 10.0, 95.0, 0.0),
        ("a NaN reserve", NAN, 10.0, 95.0, 8000.0),
        ("a NaN capacity", 50.0, 10.0, 95.0, NAN),
        ("an infinite capacity", 50.0, 10.0, 95.0, INF),
        ("no reserve", None, 10.0, 95.0, 8000.0),
    ):
        case.call(label, ctx, windows, reserve, low, high, capacity, slot0, 0, 30, 3600)
    case.call("later slots", ctx, windows, 40.0, *battery, slot0, 20, 60, 600)
    case.call("no slot", ctx, windows, 40.0, *battery, slot0, 5, 5, 3600)
    case.call("reversed range", ctx, windows, 40.0, *battery, slot0, 9, 2, 3600)
    case.call("negative slots", ctx, windows, 40.0, *battery, slot0, -30, -2, 3600)
    case.call("float slot of an int value", ctx, windows, 40.0, *battery, slot0, 0, 30, 3600.0)
    case.call("slots of no duration", ctx, windows, 40.0, *battery, slot0, 0, 4, 0)
    case.call("slots of a negative duration", ctx, windows, 40.0, *battery, slot0, 0, 4, -3600)
    case.call("slots of a NaN duration", ctx, windows, 40.0, *battery, slot0, 0, 4, NAN)
    case.call(
        "slots of a microsecond",
        ctx,
        windows,
        40.0,
        *battery,
        _dt((2024, 6, 15, 5, 59, 59, 999990), BERLIN),
        0,
        30,
        1e-6,
    )
    stdlib = _dt((2024, 6, 15, 0, 0, 0), BERLIN, "stdlib")
    case.call("stdlib origin", ctx, windows, 40.0, *battery, stdlib, 0, 2, 3600)
    case.call("stdlib origin, no slot", ctx, windows, 40.0, *battery, stdlib, 0, 0, 3600)
    case.call("product beyond 64 bits", ctx, windows, 40.0, *battery, slot0, 2**62, 2**62 + 1, 4)
    case.call(
        "new york zone",
        _ctx("America/New_York"),
        RESERVE_WINDOWS["evening and night"],
        40.0,
        *battery,
        SLOT0["new york spring"],
        0,
        80,
        1800,
    )
    for index in range(16):
        name = list(RESERVE_WINDOWS)[index % 5]
        origin = list(SLOT0)[index % 7]
        valued = [
            {**window, "value": float(rng.uniform(0.0, 100.0))} if index % 3 == 0 else window
            for window in RESERVE_WINDOWS[name]
        ]
        low = float(rng.uniform(0.0, 20.0))
        case.call(
            f"random {index}",
            ctx,
            valued,
            float(rng.uniform(0.0, 100.0)),
            low,
            float(rng.uniform(low, 100.0)),
            float(rng.uniform(2000.0, 15000.0)),
            SLOT0[origin],
            int(rng.integers(0, 5)),
            int(rng.integers(20, 120)),
            float(rng.uniform(300.0, 5400.0)),
            float(rng.uniform(0.01, 1.0)),
        )
    return [case]


def _threshold_cases() -> list[Case]:
    """Return the cases of the import threshold of a reserve window."""
    rng = np.random.default_rng(SEED + 2)
    labelled = Case(
        "objective/reserve/reserve_import_threshold_w",
        rs.reserve_import_threshold_w,
        "reserve_import_threshold_w: whole watts and values within and beyond 1e-9 above them, "
        "negative imports, zeros, values beyond 2^53, NaN and the infinities.",
    )
    for value in (
        0.0,
        -0.0,
        5e-324,
        1e-10,
        1e-9,
        2e-9,
        0.5,
        1.0,
        1.0 + 5e-10,
        1.0 + 1e-9,
        1.0 + 2e-9,
        1.0 - 1e-12,
        123.4,
        4500.000000001,
        4500.000000002,
        -5.0,
        -1e-12,
        2.0**53 + 2.0,
        1e300,
        NAN,
        INF,
        -INF,
    ):
        labelled.call(repr(value), value)
    each = Case(
        "objective/reserve/reserve_import_threshold_w_each",
        reserve_import_threshold_w_each,
        "reserve_import_threshold_w over random imports, and over whole watts with an offset "
        "around 1e-9.",
    )
    each.sweep("random imports", ("planned_import_w",), rng.uniform(-500.0, 12000.0, 400))
    whole = np.floor(rng.uniform(0.0, 12000.0, 400))
    each.sweep("around whole watts", ("planned_import_w",), whole + rng.uniform(-3e-9, 3e-9, 400))
    return [labelled, each]


def _full_charge_cases(rng: np.random.Generator) -> list[Case]:
    ctx = _ctx("Europe/Berlin")
    now = _dt((2024, 6, 15, 10, 20, 30, 123456), BERLIN)

    def at(hours: float) -> dict[str, Any]:
        """A date-time ``hours`` after 2024-06-13 00:00 Berlin, whole microseconds."""
        us = round(hours * 3_600_000_000)
        day, rest = divmod(us, 86_400_000_000)
        hour, rest = divmod(rest, 3_600_000_000)
        minute, rest = divmod(rest, 60_000_000)
        second, micro = divmod(rest, 1_000_000)
        return _dt((2024, 6, 13 + day, hour, minute, second, micro), BERLIN)

    mixed = [
        [at(1.0), 0.97],
        [at(2.0), None],
        [at(3.0), True],
        [at(4.0), 1],
        [at(5.0), float("nan")],
        [at(6.0), float("inf")],
        [at(7.0), "0.99"],
        [at(8.0), [1.0]],
        [at(9.0), 0.5],
        [at(80.0), 1.0],
    ]
    equal_times = [[at(5.0), 0.99], [at(5.0), 0.995], [at(3.0), 0.2], [at(3.0), 0.3]]
    # The same instants in another zone: equal timestamps, other values of the result.
    same_instants = [
        [_dt((2024, 6, 13, 5, 0, 0), BERLIN), 0.99],
        [_dt((2024, 6, 13, 3, 0, 0), UTC), 0.995],
        [_dt((2024, 6, 13, 3, 0, 0), BERLIN), 0.2],
        [_dt((2024, 6, 13, 1, 0, 0), UTC), 0.3],
    ]
    deadline = dtu_target._case(
        "objective/reserve/full_charge_deadline",
        full_charge_deadline,
        "full_charge_deadline: samples of every type (None, bool, int, float, NaN, "
        "infinity, a string, a list), samples after now, no valid sample, equal times (the "
        "first of the latest full, the first of the oldest), an int sample at the "
        "threshold, int and float intervals, a NaN and an infinite interval, naive, "
        "pydantic and stdlib dates, random histories over two days.",
    )
    for detect in (95.0, 100, 101, 97.0):
        deadline.call(f"mixed, detect {detect}", ctx, mixed, now, 14.0, detect)
    deadline.call("no sample", ctx, [], now, 14.0, 95.0)
    # math.isfinite converts an int to a float: from 2**1024 on it raises, before the date.
    for label, value, sample_hours in (
        ("int 2**70", 2**70, 1.0),
        ("int -2**70", -(2**70), 1.0),
        ("int 2**63", 2**63, 1.0),
        ("int 2**1100", 2**1100, 1.0),
        ("int 2**1100 after now", 2**1100, 70.0),
        ("int -2**1100 after now", -(2**1100), 70.0),
    ):
        deadline.call(label, ctx, [[at(0.5), 0.5], [at(sample_hours), py_int(value)]], now, 1, 95.0)
    deadline.call("same instants, full", ctx, same_instants, now, 7, 98.5)
    deadline.call("same instants, none full", ctx, same_instants, now, 7, 99.9)
    deadline.call(
        "large int below a huge threshold",
        ctx,
        [[at(1.0), 0.5], [at(2.0), 90071992547409930]],
        now,
        1,
        9.007199254740993e18,
    )
    deadline.call(
        "stdlib over the fall DST change",
        ctx,
        [
            [
                _dt(
                    (2024, 10, 26, 12, 0, 0), {"type": "ZoneInfo", "key": "Europe/Berlin"}, "stdlib"
                ),
                1.0,
            ]
        ],
        _dt((2024, 10, 27, 12, 0, 0), BERLIN),
        1,
        95.0,
    )
    deadline.call("no valid sample", ctx, [[at(1.0), None], [at(2.0), "1"]], now, 14.0, 95.0)
    deadline.call("only after now", ctx, [[at(80.0), 1.0]], now, 14.0, 95.0)
    deadline.call("equal times, full", ctx, equal_times, now, 7, 98.5)
    deadline.call("equal times, none full", ctx, equal_times, now, 7, 99.9)
    deadline.call(
        "int at the threshold", ctx, [[at(1.0), 1], [at(2.0), 0]], now, 1.5, 100.000000001
    )
    deadline.call(
        "int above the threshold", ctx, [[at(1.0), 1], [at(2.0), 0]], now, 1.5, 100.0000000009
    )
    deadline.call("float at the threshold", ctx, [[at(1.0), 0.95], [at(2.0), 0.9]], now, 2, 95.0)
    deadline.call("bool false", ctx, [[at(1.0), False], [at(2.0), True]], now, 2, 50.0)
    deadline.call("large int", ctx, [[at(1.0), 2**62], [at(2.0), -(2**62)]], now, 2, 1e20)
    deadline.call("nan interval", ctx, mixed, now, float("nan"), 95.0)
    deadline.call("infinite interval", ctx, mixed, now, float("inf"), 95.0)
    deadline.call("huge interval", ctx, mixed, now, 1e9, 95.0)
    deadline.call("fractional interval", ctx, mixed, now, 13.999999999999, 95.0)
    deadline.call("negative interval", ctx, mixed, now, -2.5, 95.0)
    deadline.call("nan detect", ctx, mixed, now, 14.0, float("nan"))
    deadline.call(
        "naive", ctx, [[_dt((2024, 6, 14, 1, 0, 0)), 1.0]], _dt((2024, 6, 15, 1, 0, 0)), 3.25, 95.0
    )
    deadline.call(
        "naive sample, aware now", ctx, [[_dt((2024, 6, 14, 1, 0, 0)), 1.0]], now, 3.25, 95.0
    )
    deadline.call(
        "pydantic",
        ctx,
        [[_dt((2024, 10, 26, 2, 30, 0), BERLIN, "pydantic"), 1.0]],
        _dt((2024, 10, 28, 0, 0, 0), BERLIN, "pydantic"),
        0.5,
        95.0,
    )
    deadline.call(
        "stdlib",
        ctx,
        [[_dt((2024, 6, 14, 1, 0, 0), BERLIN, "stdlib"), 1.0]],
        _dt((2024, 6, 15, 1, 0, 0), BERLIN, "stdlib"),
        3.25,
        95.0,
    )
    deadline.call(
        "over the fall DST change",
        ctx,
        [[_dt((2024, 10, 13, 2, 30, 0), BERLIN), 1.0]],
        now,
        14,
        95.0,
    )
    histories = []
    for index in range(10):
        count = int(rng.integers(1, 40))
        hours = np.sort(rng.uniform(0.0, 60.0, count))
        values = rng.uniform(0.85, 1.0, count)
        samples = [[at(float(h)), float(v)] for h, v in zip(hours, values)]
        histories.append(samples)
        deadline.call(
            f"random {index}",
            ctx,
            samples,
            now,
            float(rng.uniform(1.0, 30.0)),
            float(rng.uniform(95.0, 100.0)),
        )

    valid = dtu_target._case(
        "objective/reserve/valid_samples",
        valid_samples,
        "_valid_samples: bools left out, ints as floats, samples after now left out, the "
        "stable sort by time (equal times keep their order), naive and aware times.",
    )
    valid.call("mixed", ctx, mixed, now)
    valid.call("equal times", ctx, equal_times, now)
    valid.call("unsorted", ctx, [[at(9.0), 0.1], [at(1.0), 2**53 + 1], [at(4.5), -0.0]], now)
    valid.call("none", ctx, [], now)
    valid.call("naive and aware", ctx, [[_dt((2024, 6, 14, 1, 0, 0)), 1.0], [at(1.0), 0.5]], now)
    # A naive time is read in the zone of the process (TZ), not in pendulum's local zone.
    for label, value, sample_hours in (
        ("int 2**70", 2**70, 1.0),
        ("int 2**63 + 1", 2**63 + 1, 1.0),
        ("int 2**1100 after now", 2**1100, 70.0),
        ("int -2**1100", -(2**1100), 1.0),
    ):
        valid.call(label, ctx, [[at(0.5), 0.5], [at(sample_hours), py_int(value)]], now)
    for zone in ("Europe/Berlin", "America/New_York"):
        valid.call(
            f"naive, process zone {zone}",
            _ctx("Europe/Berlin", tz=zone),
            [[_dt((2024, 1, 1, 0, 0, 0)), 1.0]],
            _dt((2023, 12, 31, 23, 30, 0), UTC),
        )
    counter = dtu_target._case(
        "objective/reserve/completion_counter_deadline",
        completion_counter_deadline,
        "completion_counter_deadline: increases, a reset, no increase (the oldest reading), "
        "no valid reading, equal times, a NaN and an infinite interval, random counters.",
    )
    counter.call(
        "increases",
        ctx,
        [[at(1.0), 3], [at(2.0), 3], [at(3.0), 4.0], [at(4.0), 4], [at(5.0), 5]],
        now,
        14.0,
    )
    counter.call("reset", ctx, [[at(1.0), 3], [at(2.0), 0], [at(3.0), 0]], now, 14)
    counter.call(
        "ints beyond 64 bits",
        ctx,
        [[at(1.0), py_int(2**70)], [at(2.0), py_int(2**70 + 1)], [at(3.0), py_int(2**71)]],
        now,
        14,
    )
    counter.call("an int of 2**1100", ctx, [[at(1.0), 3], [at(2.0), py_int(2**1100)]], now, 14)
    counter.call("no increase", ctx, [[at(4.0), 3], [at(1.0), 3]], now, 2.5)
    counter.call("no reading", ctx, [[at(4.0), None], [at(1.0), True]], now, 2.5)
    counter.call(
        "same instants",
        ctx,
        [[_dt((2024, 6, 13, 5, 0, 0), BERLIN), 3], [_dt((2024, 6, 13, 3, 0, 0), UTC), 4]],
        now,
        2,
    )
    counter.call("unsorted", ctx, [[at(4.0), 5], [at(1.0), 3], [at(2.0), 4]], now, 2.5)
    counter.call("nan interval", ctx, [[at(1.0), 3]], now, float("nan"))
    counter.call("infinite interval", ctx, [[at(1.0), 3]], now, float("inf"))
    counter.call("no reading, nan interval", ctx, [], now, float("nan"))
    for index in range(6):
        count = int(rng.integers(1, 30))
        hours = rng.uniform(0.0, 60.0, count)
        values = np.cumsum(rng.integers(-1, 2, count))
        counter.call(
            f"random {index}",
            ctx,
            [[at(float(h)), int(v)] for h, v in zip(hours, values)],
            now,
            float(rng.uniform(1.0, 30.0)),
        )
    hold = dtu_target._case(
        "objective/reserve/full_charge_hold_start",
        full_charge_hold_start,
        "full_charge_hold_start: a run of full samples at the end, the latest sample not "
        "full, all full, no sample, a value at the threshold, random histories.",
    )
    hold.call(
        "run at the end",
        ctx,
        [[at(1.0), 1.0], [at(2.0), 0.9], [at(3.0), 0.99], [at(4.0), 1.0]],
        now,
        98.0,
    )
    hold.call("latest not full", ctx, [[at(1.0), 1.0], [at(2.0), 0.9]], now, 98.0)
    hold.call("all full", ctx, [[at(2.0), 1.0], [at(1.0), 0.995]], now, 99)
    hold.call("none", ctx, [], now, 98.0)
    hold.call("an int of 2**70", ctx, [[at(1.0), 1.0], [at(2.0), py_int(2**70)]], now, 98.0)
    hold.call("an int of -2**70", ctx, [[at(1.0), 1.0], [at(2.0), py_int(-(2**70))]], now, 98.0)
    hold.call("an int of 2**1100", ctx, [[at(1.0), 1.0], [at(2.0), py_int(2**1100)]], now, 98.0)
    hold.call("at the threshold", ctx, [[at(1.0), 0.95], [at(2.0), 0.9500000000001]], now, 95.0)
    hold.call("exactly at the threshold", ctx, [[at(1.0), 0.95]], now, 95.000000001)
    hold.call("nan detect", ctx, [[at(1.0), 1.0]], now, float("nan"))
    for index, samples in enumerate(histories[:6]):
        hold.call(f"random {index}", ctx, samples, now, float(rng.uniform(88.0, 99.0)))
    enforced = dtu_target._case(
        "objective/reserve/enforced_full_charge_deadline",
        enforced_full_charge_deadline,
        "enforced_full_charge_deadline: a deadline later than, earlier than and equal to "
        "24 h after now, across the DST change of Berlin, naive and stdlib values.",
    )
    enforced.call("later", ctx, _dt((2024, 6, 20, 0, 0, 0), BERLIN), now)
    enforced.call("earlier", ctx, _dt((2024, 6, 15, 12, 0, 0), BERLIN), now)
    enforced.call("overdue", ctx, _dt((2024, 6, 1, 12, 0, 0), BERLIN), now)
    enforced.call("equal", ctx, _dt((2024, 6, 16, 10, 20, 30, 123456), BERLIN), now)
    enforced.call(
        "dst", ctx, _dt((2024, 10, 27, 12, 0, 0), BERLIN), _dt((2024, 10, 26, 12, 30, 0), BERLIN)
    )
    enforced.call("other zone", ctx, _dt((2024, 6, 16, 4, 20, 30), NEW_YORK), now)
    enforced.call("naive", ctx, _dt((2024, 6, 16, 9, 0, 0)), _dt((2024, 6, 15, 9, 0, 0)))
    enforced.call(
        "stdlib now",
        ctx,
        _dt((2024, 6, 16, 9, 0, 0), BERLIN),
        _dt((2024, 6, 15, 9, 0, 0), BERLIN, "stdlib"),
    )
    enforced.call("stdlib deadline", ctx, _dt((2024, 6, 16, 9, 0, 0), BERLIN, "stdlib"), now)
    return [deadline, valid, counter, hold, enforced]


def record() -> list[Case]:
    """Record the cases of the reserve and the full charge."""
    rng = np.random.default_rng(SEED)
    known = Case(
        "objective/reserve/constants",
        constants,
        "The default reserve window and the minimum lead of a full charge.",
    )
    known.call("constants")
    targets = Case(
        "objective/reserve/ReserveTargets",
        rs.ReserveTargets,
        "ReserveTargets from its fields (it has no defaults).",
    )
    targets.call("fields", (10.0, 0.0), (0.0, 10.0, 0.0), 1)
    case = Case(
        "objective/reserve/reserve_targets",
        rs.reserve_targets,
        "reserve_targets: one reserve for all slots and one per slot, too few values, no "
        "slot, a start outside and inside a window, above and below the reserve, prices "
        "that pay or do not pay the refill, NaN and infinite prices, too few prices, "
        "efficiencies outside (0, 1], windows at the start and end of the run, an int and a "
        "bool as reserve, random runs.",
    )
    window = [False, True, True, True, False, False, True, True]
    case.call("no slot", 20.0, [], 50.0)
    case.call("outside a window", 20.0, window, 10.0)
    case.call("inside, above", 20.0, [True, *window], 30.0)
    case.call("inside, below, no prices", 20.0, [True, *window], 10.0)
    case.call("inside, negative start", 20.0, [True, True, False], -5.0)
    prices = [0.30, 0.20, 0.25, 0.10, 0.40, 0.35, 0.30, 0.20, 0.25]
    case.call("inside, below, prices", 20.0, [True] * 4 + window[4:], 10.0, prices, 0.9)
    case.call(
        "inside, below, prices, efficiency 0", 20.0, [True] * 4 + window[4:], 10.0, prices, 0.0
    )
    case.call(
        "inside, below, prices, efficiency 1.5", 20.0, [True] * 4 + window[4:], 10.0, prices, 1.5
    )
    case.call(
        "inside, below, prices, efficiency NaN", 20.0, [True] * 4 + window[4:], 10.0, prices, NAN
    )
    case.call("inside, below, too few prices", 20.0, [True] * 4 + window[4:], 10.0, prices[:3])
    case.call(
        "inside, below, NaN and infinite prices",
        20.0,
        [True] * 5,
        10.0,
        [NAN, 0.1, INF, 0.3, -INF],
        0.8,
    )
    case.call("all slots inside", 20.0, [True] * 4, 10.0, [0.3, 0.1, 0.2, 0.4], 0.95)
    # A refill must be strictly cheaper than the later slot it would serve.
    case.call("inside, below, equal prices", 20.0, [True, True], 10.0, [0.2, 0.2], 1.0)
    per_slot = [10.0, 20.0, 30.0, 15.0, 25.0, 35.0, 5.0, 45.0, 50.0]
    case.call("per slot", per_slot, window, 50.0)
    case.call("per slot, below", per_slot, [True, *window], 12.0, prices, 0.9)
    case.call("per slot, too few", per_slot[:3], window, 50.0)
    case.call("an int", 20, window, 10.0)
    case.call("a bool", True, [True, True], 0.5)
    case.call("a NaN reserve", NAN, [True, False, True], 10.0)
    case.call("zeros of both signs", [-0.0, 0.0, -0.0], [True, True, True], 0.0, [0.1, 0.2, 0.1])
    for index in range(10):
        slots = int(rng.integers(1, 30))
        inside = [bool(v) for v in rng.random(slots) < 0.6]
        reserve = [float(v) for v in rng.uniform(0.0, 60.0, slots + int(rng.integers(0, 3)))]
        case.call(
            f"random {index}",
            reserve if index % 2 else float(rng.uniform(0.0, 60.0)),
            inside,
            float(rng.uniform(-5.0, 70.0)),
            [float(v) for v in rng.uniform(0.05, 0.5, slots)],
            float(rng.uniform(0.7, 1.0)),
        )
    # The cases with dates are recorded with the zone data and the clocks of datetimeutil.
    dtu_target._check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        dated = [*_reserve_window_cases(rng), *_full_charge_cases(rng), *_margin_cases()]
    return [known, targets, case, *dated, *_threshold_cases()]
