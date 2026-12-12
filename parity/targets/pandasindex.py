"""Golden cases of ``DatetimeIndex`` and ``TimedeltaIndex`` as EOS uses them (pandas 3.1.1).

An index is built from its int64 values, its unit and its zone, as
``Timestamp._from_value_and_reso`` builds a scalar:

- ``{"kind": "DatetimeIndex", "values": int64 array, "unit": "ns", "tz": zone}``: the
  values (UTC when ``tz`` is given, the int64 minimum for ``NaT``) as ``M8[unit]``,
  localized to UTC and converted to ``tz`` where it is given;
- ``{"kind": "TimedeltaIndex", "values": int64 array, "unit": "s"}``.

Scalars, zones and offsets are the descriptors of the ``pandastime`` target. A result
index is recorded with its int64 values, unit, zone and ``str(dtype)``; any other
``pandas.Index`` with its dtype and values, a numpy array as itself.
"""

from typing import Any, Callable

import numpy as np
import pandas as pd

from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets import pandastime as pt_target

NPY_NAT = -(2**63)


# ---------------------------------------------------------------- descriptors


def _int64(values: Any) -> Any:
    if isinstance(values, np.ndarray):
        return values
    return np.array([NPY_NAT if v is None else v for v in values], dtype="i8")


def decode(desc: Any) -> Any:
    """Build the Python value of an input descriptor."""
    if isinstance(desc, list):
        return [decode(item) for item in desc]
    if isinstance(desc, dict) and desc.get("kind") == "DatetimeIndex":
        index = pd.DatetimeIndex(_int64(desc["values"]).view(f"M8[{desc['unit']}]"))
        if desc.get("tz") is not None:
            index = index.tz_localize("UTC").tz_convert(dtu_target._decode_tz(desc["tz"]))
        return index
    if isinstance(desc, dict) and desc.get("kind") == "TimedeltaIndex":
        return pd.TimedeltaIndex(_int64(desc["values"]).view(f"m8[{desc['unit']}]"))
    if isinstance(desc, dict) and "kind" not in desc:
        return {key: decode(value) for key, value in desc.items()}
    return pt_target.decode(desc)


def encode(value: Any) -> Any:
    """Return the descriptor of a result."""
    if isinstance(value, pd.DatetimeIndex):
        return {
            "kind": "DatetimeIndex",
            "values": np.asarray(value.asi8),  # type: ignore[attr-defined]
            "unit": value.unit,
            "tz": pt_target._encode_tz(value.tz),
            "dtype": str(value.dtype),
        }
    if isinstance(value, pd.TimedeltaIndex):
        return {
            "kind": "TimedeltaIndex",
            "values": np.asarray(value.asi8),  # type: ignore[attr-defined]
            "unit": value.unit,
            "dtype": str(value.dtype),
        }
    if isinstance(value, pd.Index):
        return {"kind": "Index", "dtype": str(value.dtype), "values": value.to_numpy()}
    if isinstance(value, np.ndarray):
        return value
    return pt_target.encode(value)


def _call(ctx: dict[str, Any], function: Callable[[], Any]) -> Any:
    with dtu_target._context(ctx):
        return encode(function())


# ---------------------------------------------------------------- wrappers


def index_method(ctx: dict[str, Any], index: Any, method: str, args: list[Any]) -> Any:
    """``index.<method>(*args)``, or the property ``index.<method>``.

    A dict as the last argument holds keyword arguments.
    """

    def run() -> Any:
        value = decode(index)
        arguments = decode(args)
        kwargs: dict[str, Any] = {}
        if arguments and isinstance(arguments[-1], dict):
            kwargs = arguments.pop()
        attribute = getattr(value, method)
        return attribute(*arguments, **kwargs) if callable(attribute) else attribute

    return _call(ctx, run)


_BINARY: dict[str, Callable[[Any, Any], Any]] = {
    "add": lambda a, b: a + b,
    "sub": lambda a, b: a - b,
    "mul": lambda a, b: a * b,
    "truediv": lambda a, b: a / b,
    "floordiv": lambda a, b: a // b,
    "eq": lambda a, b: a == b,
    "ne": lambda a, b: a != b,
    "lt": lambda a, b: a < b,
    "le": lambda a, b: a <= b,
    "gt": lambda a, b: a > b,
    "ge": lambda a, b: a >= b,
}


def index_binary(ctx: dict[str, Any], left: Any, op: str, right: Any) -> Any:
    """``left <op> right`` where one operand at least is an index."""
    return _call(ctx, lambda: _BINARY[op](decode(left), decode(right)))


_UNARY: dict[str, Callable[[Any], Any]] = {"neg": lambda a: -a, "abs": lambda a: abs(a)}


def index_unary(ctx: dict[str, Any], index: Any, op: str) -> Any:
    """``-index`` or ``abs(index)``."""
    return _call(ctx, lambda: _UNARY[op](decode(index)))


# ---------------------------------------------------------------- inputs

CTX = pt_target.CTX
NAT = pt_target.NAT
_ts = pt_target._ts
_td = pt_target._td
_zi = pt_target._zi
_fixed = pt_target._fixed
_raw_ts = pt_target._raw_ts
_raw_td = pt_target._raw_td


def _offset(freq: str) -> dict[str, Any]:
    return {"kind": "offset", "freq": freq}


def _date_offset(days: int, n: int = 1) -> dict[str, Any]:
    return {"kind": "DateOffset", "n": n, "days": days}


def _values(texts: list[Any], unit: str, tz: str | None = None) -> list[Any]:
    """The int64 values of wall times (``None``: ``NaT``) in ``unit``.

    Where ``tz`` is given, the wall times are localized to it and the values are UTC.
    """
    values: list[Any] = []
    for text in texts:
        if text is None:
            values.append(None)
            continue
        ts = pd.Timestamp(text)
        if tz is not None:
            ts = ts.tz_localize(tz)
        values.append(int(ts.as_unit(unit)._value))  # type: ignore[arg-type, attr-defined]
    return values


def _dti(values: list[Any], unit: str, tz: Any = None) -> dict[str, Any]:
    return {"kind": "DatetimeIndex", "values": _int64(values), "unit": unit, "tz": tz}


def _tdi(values: list[Any], unit: str) -> dict[str, Any]:
    return {"kind": "TimedeltaIndex", "values": _int64(values), "unit": unit}


def _hourly_utc(start: str, count: int, step_s: int, unit: str) -> list[int]:
    first = int(pd.Timestamp(start, tz="UTC").as_unit(unit)._value)  # type: ignore[arg-type, attr-defined]
    per_s = {"s": 1, "ms": 1000, "us": 10**6, "ns": 10**9}[unit]
    return [first + k * step_s * per_s for k in range(count)]


BERLIN = _zi("Europe/Berlin")
NEW_YORK = _zi("America/New_York")
LORD_HOWE = _zi("Australia/Lord_Howe")
UTC_ZI = _zi("UTC")
KOLKATA = _fixed(19800)

NAIVE_WALL = [
    "2024-03-31 00:00",
    "2024-03-31 01:30",
    None,
    "2024-03-31 02:30",
    "2024-10-27 02:30",
    "2024-10-27 01:59:59.999999999",
    "1970-01-01",
    "1969-12-31 23:59:59.5",
    "2024-02-29 23:45:15.123456789",
]
FALL_WALL = [
    "2024-10-27 01:30",
    "2024-10-27 02:00",
    "2024-10-27 02:30",
    "2024-10-27 02:00",
    "2024-10-27 02:30",
    "2024-10-27 03:00",
]
SPRING_WALL = ["2024-03-31 01:45", "2024-03-31 02:00", "2024-03-31 02:30", "2024-03-31 03:00"]

DATETIME_INDEXES: list[dict[str, Any]] = [
    # 0: naive wall times in ns, near both changes of the Berlin clock, with NaT.
    _dti(_values(NAIVE_WALL, "ns"), "ns"),
    # 1: the same in s (the sub-second parts floor), unsorted with a duplicate.
    _dti(
        _values(
            ["2024-01-02 03:04:05", "2024-01-01", None, "2024-01-01", "2023-12-31 23:59:59"], "s"
        ),
        "s",
    ),
    # 2: Berlin, hourly in ns across the spring change, with NaT.
    _dti(_hourly_utc("2024-03-30 23:00", 5, 3600, "ns") + [None], "ns", BERLIN),
    # 3: Berlin, every 15 minutes in us across the fall change.
    _dti(_hourly_utc("2024-10-26 23:30", 9, 900, "us"), "us", BERLIN),
    # 4: UTC (ZoneInfo) in ms, decreasing.
    _dti(list(reversed(_hourly_utc("2024-06-15 10:20:30.123", 4, 2700, "ms"))), "ms", UTC_ZI),
    # 5: New York in s, a value before 1970 and NaT.
    _dti(_hourly_utc("1969-12-31 22:00", 3, 5400, "s") + [None], "s", NEW_YORK),
    # 6: Lord Howe (30-minute change) in ns, every 20 minutes over the fall change.
    _dti(_hourly_utc("2024-04-06 14:00", 6, 1200, "ns"), "ns", LORD_HOWE),
    # 7: a fixed offset of +05:30 in ns.
    _dti(_hourly_utc("2024-01-01 18:00", 4, 3600 * 7, "ns"), "ns", KOLKATA),
    # 8, 9: empty.
    _dti([], "ns"),
    _dti([], "s", BERLIN),
    # 10: far values in s (they do not fit ns).
    _dti([253402300799, -62135596800, 10**15, None], "s"),
    # 11: the ends of int64 in ns.
    _dti([2**63 - 1, NPY_NAT + 1, 0], "ns"),
    # 12: increasing, unique, naive us; 13: all equal, naive ms.
    _dti(_values(["2024-01-01", "2024-01-01 00:00:00.000001", "2024-06-01"], "us"), "us"),
    _dti([5, 5, 5], "ms"),
    # 14: increasing with NaT last, aware Berlin s; 15: only NaT.
    _dti(_hourly_utc("2024-07-01", 3, 86400, "s") + [None], "s", BERLIN),
    _dti([None, None], "ns"),
    # 16: naive wall times of the fall change (for tz_localize).
    _dti(_values(FALL_WALL, "ns"), "ns"),
    # 17: naive wall times of the spring change, in s.
    _dti(_values(SPRING_WALL, "s"), "s"),
    # 18: aware UTC (datetime.timezone.utc) in us.
    _dti(
        _hourly_utc("2024-01-01 00:00:00.5", 3, 1, "us"),
        "us",
        {"type": "timezone", "offset_us": 0, "name": None},
    ),
    # 19: decreasing, then NaT (neither monotonic).
    _dti([3, 2, 1, None], "s"),
    # 20: years beyond int32, the negative one first.
    _dti([-(10**17), 10**17, 0], "s"),
]

TIMEDELTA_INDEXES: list[dict[str, Any]] = [
    # 0: ns, signs, NaT, sub-second parts.
    _tdi([0, 1, -1, 3_600_000_000_000, -90_061_000_000_001, None, 86_400 * 10**9 * 400], "ns"),
    # 1: s, unsorted with a duplicate.
    _tdi([3600, -7200, 3600, 0, None, 59], "s"),
    # 2: ms; 3: us; 4: empty; 5: the ends of int64; 6: only NaT.
    _tdi([1500, -1500, 86_400_000, 999], "ms"),
    _tdi([1, 2_000_000, -3_000_001, None], "us"),
    _tdi([], "ns"),
    _tdi([2**63 - 1, NPY_NAT + 1, 0], "ns"),
    _tdi([None, None, None], "s"),
    # 7: 15 minutes, increasing, s.
    _tdi([0, 900, 1800, 2700], "s"),
]


def _zone(tz: dict[str, Any]) -> dict[str, Any]:
    return {"kind": "zone", "tz": tz}


ZONE_ARGS: list[Any] = [
    "Europe/Berlin",
    "UTC",
    _zone(BERLIN),
    _zone(UTC_ZI),
    _zone(NEW_YORK),
    _zone(KOLKATA),
    None,
    "Asia/Kolkata",
    "Australia/Lord_Howe",
]

DATETIME_FIELDS = [
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "microsecond",
    "nanosecond",
    "day_of_week",
    "day_of_year",
]
TIMEDELTA_FIELDS = ["days", "seconds", "microseconds", "nanoseconds"]
# Frequencies of calendar length (``"ME"``) belong to the scalar target: ``to_offset``
# returns a typed error for them.
ROUND_FREQS = [
    "h",
    "15min",
    "s",
    "D",
    "1ms",
    "us",
    "ns",
    "2h",
    "7min",
    "1s",
    "3600s",
    "1h30min",
    "min",
]
UNITS = ["s", "ms", "us", "ns", "D", "m"]


def _has_ties(index: dict[str, Any]) -> bool:
    """Whether two values other than ``NaT`` are equal.

    numpy orders equal values by an unstable sort (introsort or the SIMD kernel of the
    CPU), so ``argsort`` of such an index has no case.
    """
    values = index["values"][index["values"] != NPY_NAT]
    return len(np.unique(values)) != len(values)


def _index_method_case() -> Case:
    case = dtu_target._case(
        "pandasindex/index_method",
        index_method,
        "Methods and properties of DatetimeIndex and TimedeltaIndex built from int64 "
        "values: fields, tz_convert, tz_localize (ambiguous, nonexistent), floor, ceil, "
        "round, normalize, as_unit, monotonic, unique, argsort and sort_values.",
    )
    common = [
        "unit",
        "is_monotonic_increasing",
        "is_monotonic_decreasing",
        "is_unique",
        "has_duplicates",
        "argsort",
        "sort_values",
    ]
    for i, index in enumerate(DATETIME_INDEXES):
        for name in common + DATETIME_FIELDS + ["normalize"]:
            if name == "argsort" and _has_ties(index):
                continue
            case.call(f"dti{i} {name}", CTX, index, name, [])
        case.call(
            f"dti{i} sort_values descending", CTX, index, "sort_values", [{"ascending": False}]
        )
        for unit in UNITS:
            case.call(f"dti{i} as_unit {unit}", CTX, index, "as_unit", [unit])
        for freq in ROUND_FREQS:
            for method in ["floor", "ceil", "round"]:
                case.call(f"dti{i} {method} {freq}", CTX, index, method, [freq])
        for k, zone in enumerate(ZONE_ARGS):
            case.call(f"dti{i} tz_convert {k}", CTX, index, "tz_convert", [zone])
            case.call(f"dti{i} tz_localize {k}", CTX, index, "tz_localize", [zone])
    # tz_localize with ambiguous and nonexistent.
    localize: list[tuple[int, Any, dict[str, Any]]] = []
    zones = ["Europe/Berlin", _zone(BERLIN), _zone(NEW_YORK), _zone(LORD_HOWE)]
    for zone in zones:
        for position in [0, 16, 17, 1, 3]:
            for ambiguous in ["raise", "NaT", "infer", True, False, "wrong"]:
                localize.append((position, zone, {"ambiguous": ambiguous}))
            for nonexistent in [
                "raise",
                "NaT",
                "shift_forward",
                "shift_backward",
                "wrong",
                _td(1, "h"),
                _td(-1, "h"),
                _td(90, "s"),
            ]:
                localize.append((position, zone, {"nonexistent": nonexistent}))
            localize.append((position, zone, {"ambiguous": "NaT", "nonexistent": "NaT"}))
            localize.append(
                (position, zone, {"ambiguous": "infer", "nonexistent": "shift_forward"})
            )
    flags16 = [True, True, True, False, False, True]
    localize += [
        (16, "Europe/Berlin", {"ambiguous": flags16}),
        (16, "Europe/Berlin", {"ambiguous": [not f for f in flags16]}),
        (16, "Europe/Berlin", {"ambiguous": [True, False]}),
        (0, "Europe/Berlin", {"ambiguous": [False] * 9, "nonexistent": "NaT"}),
        (0, "Europe/Berlin", {"ambiguous": [True] * 9, "nonexistent": "shift_forward"}),
        (17, "Europe/Berlin", {"ambiguous": [True] * 4, "nonexistent": "shift_backward"}),
        (2, None, {}),
        (3, None, {"ambiguous": "NaT"}),
    ]
    for position, zone, kwargs in localize:
        label = " ".join(f"{key}={value}" for key, value in kwargs.items())
        zone_name = (
            zone if zone is None or isinstance(zone, str) else "ZoneInfo " + zone["tz"]["key"]
        )
        case.call(
            f"dti{position} tz_localize {zone_name} {label}",
            CTX,
            DATETIME_INDEXES[position],
            "tz_localize",
            [zone, kwargs],
        )
    # Rounding of aware values with ambiguous and nonexistent.
    for position in [2, 3, 6]:
        for freq in ["h", "2h", "30min", "D"]:
            for method in ["floor", "ceil", "round"]:
                round_kwargs: list[dict[str, Any]] = [
                    {"ambiguous": "NaT"},
                    {"nonexistent": "NaT"},
                    {"ambiguous": True, "nonexistent": "shift_forward"},
                    {"ambiguous": False, "nonexistent": "shift_backward"},
                    {"nonexistent": _td(1, "h")},
                ]
                for kwargs in round_kwargs:
                    label = " ".join(f"{key}={value}" for key, value in kwargs.items())
                    case.call(
                        f"dti{position} {method} {freq} {label}",
                        CTX,
                        DATETIME_INDEXES[position],
                        method,
                        [freq, kwargs],
                    )
    for i, index in enumerate(TIMEDELTA_INDEXES):
        for name in common + TIMEDELTA_FIELDS + ["total_seconds"]:
            if name == "argsort" and _has_ties(index):
                continue
            case.call(f"tdi{i} {name}", CTX, index, name, [])
        case.call(
            f"tdi{i} sort_values descending", CTX, index, "sort_values", [{"ascending": False}]
        )
        for unit in UNITS:
            case.call(f"tdi{i} as_unit {unit}", CTX, index, "as_unit", [unit])
        for freq in ROUND_FREQS:
            for method in ["floor", "ceil", "round"]:
                case.call(f"tdi{i} {method} {freq}", CTX, index, method, [freq])
    return case


def _scalars() -> list[Any]:
    return [
        NAT,
        _ts("2024-03-31 01:30"),
        _ts("2024-03-31 01:30", as_unit="s"),
        _ts("2024-03-31 01:30", tz="Europe/Berlin"),
        _ts("2024-10-27 02:30:00.000000001", tz="UTC"),
        _raw_ts(10**15, "s"),
        _td(1, "h"),
        _td(1, "ns"),
        _td(-90, "s"),
        _raw_td(3, "s"),
        _raw_td(2**62, "ns"),
        _raw_td(1500, "ms"),
        _offset("h"),
        _offset("15min"),
        _offset("D"),
        _offset("2D"),
        _offset("1ns"),
        _date_offset(1),
        _date_offset(5, n=2),
        0,
        2,
        -3,
        1.5,
        0.0,
        float("nan"),
        0.25,
    ]


def _is_scalar(value: Any) -> bool:
    return not (
        isinstance(value, dict) and value.get("kind") in ("DatetimeIndex", "TimedeltaIndex")
    )


def _is_offset(value: Any) -> bool:
    return isinstance(value, dict) and value.get("kind") in ("offset", "DateOffset")


def _index_binary_case() -> Case:
    case = dtu_target._case(
        "pandasindex/index_binary",
        index_binary,
        "Arithmetic and comparisons of DatetimeIndex and TimedeltaIndex with Timestamp, "
        "Timedelta, NaT, offsets, numbers and indexes, in both orders.",
    )
    scalars = _scalars()
    datetimes = [DATETIME_INDEXES[i] for i in (0, 1, 2, 3, 4, 5, 10, 11, 15, 8)]
    timedeltas = [TIMEDELTA_INDEXES[i] for i in (0, 1, 2, 3, 5, 6, 4)]
    indexes = [("dti", k, v) for k, v in zip((0, 1, 2, 3, 4, 5, 10, 11, 15, 8), datetimes)]
    indexes += [("tdi", k, v) for k, v in zip((0, 1, 2, 3, 5, 6, 4), timedeltas)]
    ops = ["add", "sub", "mul", "truediv", "floordiv", "eq", "ne", "lt", "le", "gt", "ge"]
    for kind, k, index in indexes:
        for j, scalar in enumerate(scalars):
            for op in ops:
                if kind == "tdi" and op == "mul" and _is_offset(scalar):
                    # numpy multiplies element by element through the offset's __mul__:
                    # not ported.
                    continue
                case.call(f"{kind}{k} {op} s{j}", CTX, index, op, scalar)
                case.call(f"s{j} {op} {kind}{k}", CTX, scalar, op, index)
    # Index with index: same lengths where the inputs allow it, plus unequal lengths.
    pairs = [
        (DATETIME_INDEXES[2], "dti2", DATETIME_INDEXES[0], "dti0"),
        (DATETIME_INDEXES[0], "dti0", DATETIME_INDEXES[0], "dti0"),
        (DATETIME_INDEXES[2], "dti2", DATETIME_INDEXES[14], "dti14"),
        (DATETIME_INDEXES[3], "dti3", DATETIME_INDEXES[3], "dti3"),
        (DATETIME_INDEXES[11], "dti11", DATETIME_INDEXES[11], "dti11"),
        (DATETIME_INDEXES[4], "dti4", DATETIME_INDEXES[10], "dti10"),
        (DATETIME_INDEXES[4], "dti4", DATETIME_INDEXES[14], "dti14"),
        (DATETIME_INDEXES[12], "dti12", DATETIME_INDEXES[13], "dti13"),
        (DATETIME_INDEXES[1], "dti1", TIMEDELTA_INDEXES[2], "tdi2"),
        (DATETIME_INDEXES[10], "dti10", TIMEDELTA_INDEXES[3], "tdi3"),
        (DATETIME_INDEXES[11], "dti11", TIMEDELTA_INDEXES[5], "tdi5"),
        (DATETIME_INDEXES[4], "dti4", TIMEDELTA_INDEXES[2], "tdi2"),
        (DATETIME_INDEXES[2], "dti2", TIMEDELTA_INDEXES[0], "tdi0"),
        (DATETIME_INDEXES[0], "dti0", TIMEDELTA_INDEXES[0], "tdi0"),
        (DATETIME_INDEXES[12], "dti12", TIMEDELTA_INDEXES[6], "tdi6"),
        (TIMEDELTA_INDEXES[1], "tdi1", TIMEDELTA_INDEXES[1], "tdi1"),
        (TIMEDELTA_INDEXES[2], "tdi2", TIMEDELTA_INDEXES[3], "tdi3"),
        (TIMEDELTA_INDEXES[5], "tdi5", TIMEDELTA_INDEXES[5], "tdi5"),
        (TIMEDELTA_INDEXES[6], "tdi6", TIMEDELTA_INDEXES[5], "tdi5"),
        (TIMEDELTA_INDEXES[0], "tdi0", TIMEDELTA_INDEXES[1], "tdi1"),
        (TIMEDELTA_INDEXES[7], "tdi7", TIMEDELTA_INDEXES[2], "tdi2"),
        (TIMEDELTA_INDEXES[4], "tdi4", TIMEDELTA_INDEXES[4], "tdi4"),
        (DATETIME_INDEXES[8], "dti8", DATETIME_INDEXES[8], "dti8"),
    ]
    for left, left_name, right, right_name in pairs:
        if left is right:
            # One object as both operands shares its values in the case file: a copy.
            right = dict(right, values=right["values"].copy())
        for op in ops:
            case.call(f"{left_name} {op} {right_name}", CTX, left, op, right)
            if left_name != right_name:
                case.call(f"{right_name} {op} {left_name}", CTX, right, op, left)
    return case


def _index_unary_case() -> Case:
    case = dtu_target._case("pandasindex/index_unary", index_unary, "-index and abs(index).")
    for i, index in enumerate(TIMEDELTA_INDEXES):
        for op in ["neg", "abs"]:
            case.call(f"tdi{i} {op}", CTX, index, op)
    for i in (0, 2):
        for op in ["neg", "abs"]:
            case.call(f"dti{i} {op}", CTX, DATETIME_INDEXES[i], op)
    return case


SWEEP_SIZE = 600
BINARY_SWEEP_SIZE = 200
SEED = pt_target.SEED
_PER_SECOND = {"s": 1, "ms": 1000, "us": 10**6, "ns": 10**9}


def _random_values(rng: Any, unit: str, ties: bool = False, size: int = SWEEP_SIZE) -> list[Any]:
    """Random int64 values in ``unit``, a few of them ``NaT``.

    Most lie between 1900 and 2100, some anywhere a timestamp of the unit can be; with
    ``ties``, they are drawn from a few values.
    """
    per_s = _PER_SECOND[unit]
    near = rng.integers(-2_208_988_800 * per_s, 4_102_444_800 * per_s, size)
    if unit == "ns":
        far = rng.integers(NPY_NAT + 1, 2**63 - 1, size, dtype=np.int64)
    else:
        far = rng.integers(-(10**18), 10**18, size, dtype=np.int64)
    values = np.where(rng.random(size) < 0.8, near, far)
    if ties:
        values = rng.choice(values[:12], size)
    out: list[Any] = [int(v) for v in values]
    for i in np.flatnonzero(rng.random(size) < 0.05):
        out[int(i)] = None
    return out


def _random_wall(rng: Any, unit: str) -> list[Any]:
    """Random wall times in ``unit``.

    Most lie within an hour of a change of the Berlin, New York or Lord Howe clocks, the
    rest anywhere in 2024.
    """
    per_s = _PER_SECOND[unit]
    changes = [
        pd.Timestamp(t).value // 10**9
        for t in [
            "2024-03-31 02:00",
            "2024-10-27 02:00",
            "2024-03-10 02:00",
            "2024-11-03 01:00",
            "2024-04-07 01:30",
            "2024-10-06 02:00",
        ]
    ]
    base = rng.choice(changes, SWEEP_SIZE) + rng.integers(-3600, 3600, SWEEP_SIZE)
    anywhere = rng.integers(1_704_067_200, 1_735_689_600, SWEEP_SIZE)
    seconds = np.where(rng.random(SWEEP_SIZE) < 0.7, base, anywhere)
    values = seconds * per_s + rng.integers(0, per_s, SWEEP_SIZE)
    return [int(v) for v in values]


def _index_method_sweep_case() -> Case:
    case = dtu_target._case(
        "pandasindex/index_method_sweep",
        index_method,
        f"Seeded sweeps (seed {SEED}) over indexes of {SWEEP_SIZE} random values: fields, "
        "normalize, rounding, tz_localize of wall times near changes of the clock, "
        "monotonic, unique, argsort and sort_values with ties.",
    )
    zones = [None, BERLIN, NEW_YORK, LORD_HOWE, KOLKATA]
    for stream, unit in enumerate(["s", "ms", "us", "ns"]):
        rng = np.random.default_rng([SEED, 100 + stream])
        for z, zone in enumerate(zones):
            index = _dti(_random_values(rng, unit), unit, zone)
            for name in DATETIME_FIELDS + ["normalize", "is_unique", "argsort", "sort_values"]:
                case.call(f"{unit} z{z} {name}", CTX, index, name, [])
            for freq in ["h", "15min", "D", "s", "7min"]:
                for method in ["floor", "ceil", "round"]:
                    kwargs = {} if zone is None else {"ambiguous": "NaT", "nonexistent": "NaT"}
                    case.call(f"{unit} z{z} {method} {freq}", CTX, index, method, [freq, kwargs])
            ties = _dti(_random_values(rng, unit, ties=True), unit, zone)
            for name in ["is_unique", "has_duplicates", "sort_values"]:
                case.call(f"{unit} z{z} ties {name}", CTX, ties, name, [])
            case.call(
                f"{unit} z{z} ties sort_values descending",
                CTX,
                ties,
                "sort_values",
                [{"ascending": False}],
            )
        wall = _dti(_random_wall(rng, unit), unit)
        for key in ["Europe/Berlin", "America/New_York", "Australia/Lord_Howe"]:
            for nonexistent in ["NaT", "shift_forward", "shift_backward", _td(1, "h")]:
                for ambiguous in ["NaT", True, False]:
                    case.call(
                        f"{unit} wall tz_localize {key} {ambiguous} {nonexistent}",
                        CTX,
                        wall,
                        "tz_localize",
                        [key, {"ambiguous": ambiguous, "nonexistent": nonexistent}],
                    )
        deltas = _tdi(_random_values(rng, unit), unit)
        for name in TIMEDELTA_FIELDS + ["total_seconds", "argsort", "sort_values"]:
            case.call(f"{unit} tdi {name}", CTX, deltas, name, [])
        for freq in ["h", "15min", "D", "s", "7min"]:
            for method in ["floor", "ceil", "round"]:
                case.call(f"{unit} tdi {method} {freq}", CTX, deltas, method, [freq])
    return case


def _index_binary_sweep_case() -> Case:
    case = dtu_target._case(
        "pandasindex/index_binary_sweep",
        index_binary,
        f"Seeded sweeps (seed {SEED}): operators between indexes of {BINARY_SWEEP_SIZE} random "
        "values in every pair of units, and with random scalars.",
    )
    ops = ["add", "sub", "truediv", "floordiv", "eq", "ne", "lt", "le", "gt", "ge"]
    for stream, (left_unit, right_unit) in enumerate(
        [(a, b) for a in ["s", "ms", "us", "ns"] for b in ["s", "ms", "us", "ns"]]
    ):
        rng = np.random.default_rng([SEED, 200 + stream])
        for zone_name, zone in [("naive", None), ("Berlin", BERLIN)]:
            left = _dti(_random_values(rng, left_unit, size=BINARY_SWEEP_SIZE), left_unit, zone)
            right = _dti(_random_values(rng, right_unit, size=BINARY_SWEEP_SIZE), right_unit, zone)
            near = _dti(
                _random_values(rng, right_unit, ties=True, size=BINARY_SWEEP_SIZE), right_unit, zone
            )
            deltas = _tdi(_random_values(rng, right_unit, size=BINARY_SWEEP_SIZE), right_unit)
            small = _tdi(
                [
                    None if v is None else v // 1000
                    for v in _random_values(rng, right_unit, size=BINARY_SWEEP_SIZE)
                ],
                right_unit,
            )
            label = f"{left_unit} {right_unit} {zone_name}"
            for op in ops:
                if op not in ("truediv", "floordiv", "add"):
                    case.call(f"{label} dti {op} dti", CTX, left, op, right)
                    case.call(f"{label} dti {op} ties", CTX, left, op, near)
            for op in ["add", "sub"]:
                case.call(f"{label} dti {op} tdi", CTX, left, op, deltas)
                case.call(f"{label} dti {op} small", CTX, left, op, small)
            tdi_left = _tdi(_random_values(rng, left_unit, size=BINARY_SWEEP_SIZE), left_unit)
            for op in ops:
                case.call(f"{label} tdi {op} tdi", CTX, tdi_left, op, deltas)
                case.call(f"{label} tdi {op} small", CTX, tdi_left, op, small)
            scalar_ts = _raw_ts(
                int(rng.integers(-(10**9), 4 * 10**9)) * _PER_SECOND[right_unit],
                right_unit,
                None if zone is None else "Europe/Berlin",
            )
            for op in ops:
                if op not in ("truediv", "floordiv", "add"):
                    case.call(f"{label} dti {op} ts", CTX, left, op, scalar_ts)
            for j in range(3):
                td = _raw_td(
                    int(rng.integers(-(10**6), 10**6)) * _PER_SECOND[right_unit] + j, right_unit
                )
                for op in ops:
                    case.call(f"{label} tdi {op} td{j}", CTX, tdi_left, op, td)
                    case.call(f"{label} td{j} {op} tdi", CTX, td, op, tdi_left)
                for op in ["add", "sub"]:
                    case.call(f"{label} dti {op} td{j}", CTX, left, op, td)
            for number in [
                int(rng.integers(-50, 50)),
                float(rng.normal() * 1e3),
                float(rng.normal() * 1e-3),
            ]:
                for op in ["mul", "truediv", "floordiv"]:
                    case.call(f"{label} tdi {op} {number!r}", CTX, tdi_left, op, number)
    return case


def record() -> list[Case]:
    """Record the cases of the pandas datetime and timedelta indexes."""
    pt_target._check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        return [
            _index_method_case(),
            _index_binary_case(),
            _index_unary_case(),
            _index_method_sweep_case(),
            _index_binary_sweep_case(),
        ]
