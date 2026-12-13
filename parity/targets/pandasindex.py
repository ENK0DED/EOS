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

import contextlib
import ctypes
import datetime
import gc
import warnings
from typing import Any, Callable, Iterator, Optional

import numpy as np
import pandas as pd
import pendulum
from pandas.tseries.api import guess_datetime_format as pandas_guess_datetime_format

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
    if isinstance(value, pd.Series):
        return {"kind": "Series", "dtype": str(value.dtype), "values": encode(pd.Index(value))}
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


def date_range(ctx: dict[str, Any], kwargs: dict[str, Any]) -> Any:
    """``pd.date_range(**kwargs)``."""
    return _call(ctx, lambda: pd.date_range(**decode(kwargs)))


def _to_datetime_arg(desc: dict[str, Any]) -> Any:
    """The argument of ``pd.to_datetime`` a descriptor names.

    ``{"container": "scalar", "value": v}``, or ``{"container": "list" | "array" |
    "index" | "series", "dtype": dtype, "values": [...]}`` with ``dtype`` one of
    ``object``, ``int64``, ``uint64``, ``float64``, ``bool``, ``M8`` with a ``DatetimeIndex``
    descriptor as ``values``, or ``str``: ``pd.Series(values)`` or ``pd.Index(values)``,
    whose inferred dtype is ``str``.
    """
    container = desc["container"]
    if container == "scalar":
        return decode(desc["value"])
    if desc["dtype"] == "M8":
        index = decode(desc["values"])
        return {"index": index, "series": pd.Series(index), "array": index.to_numpy()}[container]
    values = decode(desc["values"])
    if container == "list":
        return values
    if desc["dtype"] == "str":
        return pd.Index(values) if container == "index" else pd.Series(values)
    array = np.empty(len(values), dtype=object)
    array[:] = values
    if desc["dtype"] != "object":
        array = array.astype(desc["dtype"])
    if container == "array":
        return array
    if container == "index":
        return pd.Index(array, dtype=array.dtype)
    return pd.Series(array, dtype=array.dtype)


def _frozen_now(cls: type, tz: Optional[datetime.tzinfo] = None) -> datetime.datetime:
    return dtu_target._FrozenDatetime.now(tz)


@contextlib.contextmanager
def _frozen_type_clock() -> Iterator[None]:
    """``datetime.datetime.now`` of the type itself is the frozen clock.

    pandas' compiled code reads the clock as ``datetime.now(tz)`` on the type
    (``Timestamp.now``, which ``"now"`` and ``"today"`` call), past the module patches of
    ``datetimeutil._frozen_clock``; the type's dictionary is changed in place and restored.
    """
    namespace = gc.get_referents(datetime.datetime.__dict__)[0]
    saved = namespace["now"]
    namespace["now"] = classmethod(_frozen_now)
    ctypes.pythonapi.PyType_Modified(ctypes.py_object(datetime.datetime))
    try:
        yield
    finally:
        namespace["now"] = saved
        ctypes.pythonapi.PyType_Modified(ctypes.py_object(datetime.datetime))


@contextlib.contextmanager
def _warnings_into(warned: list[dict[str, str]]) -> Iterator[None]:
    """Every warning of the block, as ``{"category", "message"}`` appended to ``warned``.

    ``warnings.catch_warnings(record=True)`` with the filter ``"always"``: a warning that
    the filters would show once is recorded every time.
    """
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        try:
            yield
        finally:
            warned.extend(
                {"category": w.category.__name__, "message": str(w.message)} for w in caught
            )


def to_datetime(
    ctx: dict[str, Any],
    arg: dict[str, Any],
    kwargs: dict[str, Any],
    warned: list[dict[str, str]],
) -> Any:
    """``pd.to_datetime(arg, **kwargs)``, the clock frozen for ``"now"`` and ``"today"``.

    The warnings of the call are appended to ``warned``.
    """

    def run() -> Any:
        with _frozen_type_clock(), _warnings_into(warned):
            return pd.to_datetime(_to_datetime_arg(arg), **decode(kwargs))

    return _call(ctx, run)


def guess_datetime_format(ctx: dict[str, Any], text: str, warned: list[dict[str, str]]) -> Any:
    """``pandas.tseries.api.guess_datetime_format(text)``, its warnings appended to ``warned``."""

    def run() -> Any:
        with _warnings_into(warned):
            return pandas_guess_datetime_format(text)

    return _call(ctx, run)


def construct(
    ctx: dict[str, Any],
    how: str,
    data: Any,
    kwargs: dict[str, Any],
    warned: list[dict[str, str]],
) -> Any:
    """``pd.DatetimeIndex(data, **kwargs)``, ``pd.Index(data)`` or ``data.date`` by ``how``.

    ``how`` is ``"DatetimeIndex"``, ``"Index"`` or ``"date"`` (``data`` an index
    descriptor). An ``Index`` that is no ``DatetimeIndex`` is recorded as its dtype and the
    elements of ``tolist()``, ``date`` as the elements of the object array. The clock is
    frozen for ``"now"`` and ``"today"``; the warnings of the call are appended to
    ``warned``.
    """

    def run() -> Any:
        with _frozen_type_clock(), _warnings_into(warned):
            value = decode(data)
            if how == "date":
                return {"kind": "dates", "values": [encode(d) for d in value.date]}
            if how == "DatetimeIndex":
                return encode(pd.DatetimeIndex(value, **decode(kwargs)))
            index = pd.Index(value)
            if isinstance(index, pd.DatetimeIndex):
                return encode(index)
            return {
                "kind": "Index",
                "dtype": str(index.dtype),
                "values": [encode(item) for item in index.tolist()],
            }

    with dtu_target._context(ctx):
        return run()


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
    "dayofweek",
    "weekday",
    "day_of_year",
    "dayofyear",
    "quarter",
    "days_in_month",
    "is_month_start",
    "is_month_end",
    "is_quarter_start",
    "is_quarter_end",
    "is_year_start",
    "is_year_end",
    "is_leap_year",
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
        for k in sorted({0, -1, len(index["values"]), -len(index["values"]) - 1}):
            case.call(f"dti{i} getitem {k}", CTX, index, "__getitem__", [k])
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
                ["NaT"],
                5,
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
        for k in sorted({0, -1, len(index["values"]), -len(index["values"]) - 1}):
            case.call(f"tdi{i} getitem {k}", CTX, index, "__getitem__", [k])
        for unit in UNITS:
            case.call(f"tdi{i} as_unit {unit}", CTX, index, "as_unit", [unit])
        for freq in ROUND_FREQS:
            for method in ["floor", "ceil", "round"]:
                case.call(f"tdi{i} {method} {freq}", CTX, index, method, [freq])
    # The fields of an empty index, of one of `NaT` only and of two values. (A name the
    # index lacks raises `AttributeError`, which the recorder takes for a mistake of the
    # target: `tests/index_fields.rs` checks it.)
    field_indexes = [
        ("empty", _dti([], "ns"), _tdi([], "ns")),
        ("nat", _dti([None], "s", BERLIN), _tdi([None], "s")),
        ("two", _dti([1, 2], "s"), _tdi([1, 2], "s")),
    ]
    for label, dti, tdi in field_indexes:
        for name in DATETIME_FIELDS:
            case.call(f"field {label} dti {name}", CTX, dti, name, [])
        for name in TIMEDELTA_FIELDS:
            case.call(f"field {label} tdi {name}", CTX, tdi, name, [])
    # `normalize_i8_timestamps` takes one value at a time to its wall time and down to
    # midnight: the first value that fails either step is the one pandas reports.
    for k, values in enumerate(
        [
            [-(2**63) + 1, 2**63 - 1, None, 3],
            [2**63 - 1, -(2**63) + 1, None, 3],
            [3, None, 2**63 - 1, -(2**63) + 1],
        ]
    ):
        for zone in [_zi("Pacific/Apia"), BERLIN, UTC_ZI, None]:
            name = "naive" if zone is None else zone["key"]
            index = _dti(values, "s", zone)
            case.call(f"normalize element {k} {name}", CTX, index, "normalize", [])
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
    # `Day` and `DateOffset(days=...)` whose days leave int64 in the unit of the index,
    # or whose product of `n` and `days` leaves it.
    big_offsets = [
        ("Day 106751", _offset("106751D")),
        ("Day 106752", _offset("106752D")),
        ("Day 1e14", _offset("100000000000000D")),
        ("Day 2e14", _offset("200000000000000D")),
        ("DateOffset 106752", _date_offset(106752)),
        ("DateOffset 1e14", _date_offset(10**14)),
        ("DateOffset 2e14", _date_offset(2 * 10**14)),
        ("DateOffset 1e10 times 1e10", _date_offset(10**10, n=10**10)),
        ("DateOffset n min", _date_offset(1, n=-(2**63))),
        ("DateOffset n max", _date_offset(1, n=2**63 - 1)),
    ]
    for unit in ["s", "ns"]:
        for zone_name, zone in [("naive", None), ("UTC", UTC_ZI), ("Berlin", BERLIN)]:
            index = _dti([0, None], unit, zone)
            for label, offset in big_offsets:
                for op in ["add", "sub"]:
                    case.call(f"big {unit} {zone_name} {op} {label}", CTX, index, op, offset)
    # The ends of int64: the wall times overflow before the offset's shift is computed.
    for zone_name, zone in [("naive", None), ("UTC", UTC_ZI), ("Berlin", BERLIN)]:
        index = _dti([-(2**63) + 1, 2**63 - 1, 0, None], "ns", zone)
        for label, offset in big_offsets:
            for op in ["add", "sub"]:
                case.call(f"big ends ns {zone_name} {op} {label}", CTX, index, op, offset)
    # `-offset` comes before the refusal of `DateOffset` by a timedelta array.
    for label, offset in big_offsets[-2:]:
        for op in ["add", "sub"]:
            case.call(f"big tdi {op} {label}", CTX, _tdi([1], "ns"), op, offset)
    # A float divisor beyond int64: numpy converts it to int64 first.
    for t, index in enumerate([_tdi([1, -7, 0], "ns"), _tdi([None], "s"), _tdi([], "ns")]):
        for number in [1e20, -1e20, 2.0**63, -(2.0**63), 9.2233720368547748e18, 1e300]:
            for op in ["truediv", "floordiv"]:
                case.call(f"big divisor t{t} {op} {number!r}", CTX, index, op, number)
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


def _ts_value(text: str, unit: str = "ns", tz: str | None = None) -> int:
    ts = pd.Timestamp(text)
    if tz is not None:
        ts = ts.tz_localize(tz)
    return int(ts.as_unit(unit)._value)  # type: ignore[arg-type, attr-defined]


def _endpoint(text: str, unit: str = "ns", tz: str | None = None) -> dict[str, Any]:
    """A ``Timestamp`` endpoint of the wall time ``text``, localized to ``tz``."""
    return _raw_ts(_ts_value(text, unit, tz), unit, tz)


def _shifted(desc: dict[str, Any], seconds: float) -> dict[str, Any]:
    per_s = _PER_SECOND[desc["unit"]]
    return dict(desc, value=desc["value"] + int(seconds * per_s))


def _named_kwargs(*items: tuple[str, dict[str, Any]]) -> list[tuple[str, dict[str, Any]]]:
    """The ``(name, keyword arguments)`` pairs ``items``, typed for a comprehension."""
    return list(items)


_PENDULUM_BERLIN = {"type": "Timezone", "key": "Europe/Berlin"}


def _date_range_case() -> Case:
    case = dtu_target._case(
        "pandasindex/date_range",
        date_range,
        "pd.date_range with start, end, periods, freq (the strings EOS writes, a "
        "Timedelta, Day), inclusive, tz, unit, normalize, ambiguous and nonexistent, "
        "across changes of the clock, and its errors.",
    )
    calls: list[tuple[str, dict[str, Any]]] = []
    # The forms EOS writes (see PORTING.md).
    for day in ["2024-03-31", "2024-10-27", "2024-06-15"]:
        today = _endpoint(day, "us", "Europe/Berlin")
        tomorrow = _endpoint(str(pd.Timestamp(day) + pd.Timedelta(days=1)), "us", "Europe/Berlin")
        calls.append(
            (
                f"eos today {day} 15min left",
                {"start": today, "end": tomorrow, "freq": "15min", "inclusive": "left"},
            )
        )
        start_utc = _raw_ts(_ts_value(day, "s", "Europe/Berlin"), "s", "UTC")
        end_utc = _raw_ts(
            _ts_value(str(pd.Timestamp(day) + pd.Timedelta(days=1)), "s", "Europe/Berlin"),
            "s",
            "UTC",
        )
        calls.append(
            (
                f"eos market day {day} 1h left",
                {"start": start_utc, "end": end_utc, "freq": "1h", "inclusive": "left"},
            )
        )
        pendulum_start = dtu_target_dt(day, _PENDULUM_BERLIN, "pendulum")
        pendulum_end = dtu_target_dt(
            str(pd.Timestamp(day) + pd.Timedelta(days=2)), _PENDULUM_BERLIN, "pendulum"
        )
        calls.append(
            (
                f"eos pendulum {day} 1h left",
                {"start": pendulum_start, "end": pendulum_end, "freq": "1h", "inclusive": "left"},
            )
        )
        first = _endpoint(day + " 00:15", "ns", "Europe/Berlin")
        last = _shifted(first, 86400 - 1800)
        for tz in [_zone(BERLIN), "Europe/Berlin", None]:
            calls.append(
                (
                    f"eos uniform {day} tz={tz}",
                    {"start": first, "end": last, "freq": _td(minutes=15), "tz": tz},
                )
            )
        calls.append((f"eos reindex {day} 1h", {"start": first, "end": last, "freq": "1h"}))
        for seconds in [900, 3600, 60]:
            calls.append(
                (
                    f"eos grid {day} {seconds}s",
                    {"start": today, "periods": 30, "freq": f"{seconds}s"},
                )
            )
        for minutes in [15, 60, 5]:
            calls.append(
                (
                    f"eos window {day} {minutes}min",
                    {"start": start_utc, "periods": 30, "freq": f"{minutes}min"},
                )
            )
        floor_start = _endpoint(day + " 13:15", "ns", "UTC")
        calls.append(
            (
                f"eos measurements {day} 15min left",
                {
                    "start": _shifted(floor_start, -2 * 86400),
                    "end": floor_start,
                    "freq": "15min",
                    "inclusive": "left",
                },
            )
        )
    calls.append(("eos doc periods=3", {"start": "2024-01-01", "periods": 3}))
    # A matrix of endpoints, frequencies and modes.
    starts: dict[str, Any] = {
        "naive ns": _endpoint("2024-03-30 22:00"),
        "naive s": _endpoint("2024-03-30 22:00:00", "s"),
        "naive ms": _endpoint("2024-03-30 22:00:00.250", "ms"),
        "berlin us": _endpoint("2024-03-30 22:00", "us", "Europe/Berlin"),
        "berlin fall": _endpoint("2024-10-26 22:00", "ns", "Europe/Berlin"),
        "utc ns": _endpoint("2024-03-31 00:30", "ns", "UTC"),
        "new york s": _endpoint("2024-11-02 22:00", "s", "America/New_York"),
        "lord howe ns": _endpoint("2024-04-06 22:00", "ns", "Australia/Lord_Howe"),
        "string": "2024-03-30 22:00",
        "string zone": "2024-03-30T22:00:00+01:00",
        "datetime berlin": dtu_target_dt("2024-03-30 22:00", BERLIN, "stdlib"),
        "pendulum berlin": dtu_target_dt("2024-03-30 22:00", _PENDULUM_BERLIN, "pendulum"),
    }
    freqs: list[tuple[str, Any, float]] = [
        ("1h", "1h", 3600),
        ("h", "h", 3600),
        ("15min", "15min", 900),
        ("7min", "7min", 420),
        ("90s", "90s", 90),
        ("1s", "1s", 1),
        ("D", "D", 86400),
        ("2D", "2D", 172800),
        ("td15min", _td(minutes=15), 900),
        ("1ms", "1ms", 0.001),
    ]
    for start_name, start in starts.items():
        for freq_name, freq, step_seconds in freqs:
            calls.append(
                (f"{start_name} {freq_name} periods", {"start": start, "periods": 9, "freq": freq})
            )
            if isinstance(start, dict) and start.get("kind") == "RawTimestamp":
                end = _shifted(start, step_seconds * 8.5)
                for inclusive in ["both", "left", "right", "neither"]:
                    calls.append(
                        (
                            f"{start_name} {freq_name} end {inclusive}",
                            {"start": start, "end": end, "freq": freq, "inclusive": inclusive},
                        )
                    )
                aligned = _shifted(start, step_seconds * 8)
                for inclusive in ["both", "left", "right", "neither"]:
                    calls.append(
                        (
                            f"{start_name} {freq_name} aligned {inclusive}",
                            {"start": start, "end": aligned, "freq": freq, "inclusive": inclusive},
                        )
                    )
                calls.append(
                    (
                        f"{start_name} {freq_name} end periods",
                        {"end": aligned, "periods": 9, "freq": freq},
                    )
                )
                calls.append(
                    (
                        f"{start_name} {freq_name} normalize",
                        {"start": start, "periods": 4, "freq": freq, "normalize": True},
                    )
                )
                for unit in ["s", "ms", "ns"]:
                    calls.append(
                        (
                            f"{start_name} {freq_name} unit {unit}",
                            {"start": start, "periods": 4, "freq": freq, "unit": unit},
                        )
                    )
        if isinstance(start, dict) and start.get("kind") == "RawTimestamp":
            end = _shifted(start, 86400 * 1.5)
            for periods in [0, 1, 2, 5, 7]:
                calls.append(
                    (
                        f"{start_name} linspace {periods}",
                        {"start": start, "end": end, "periods": periods, "freq": None},
                    )
                )
    # Naive endpoints with tz=, across changes of the clock.
    zones: list[Any] = [
        "Europe/Berlin",
        "America/New_York",
        "Australia/Lord_Howe",
        "UTC",
        _zone(BERLIN),
        _zone(KOLKATA),
    ]
    for zone in zones:
        label = zone if isinstance(zone, str) else "zone " + str(zone["tz"].get("key"))
        for start_text, freq in [
            ("2024-03-31 01:00", "30min"),
            ("2024-10-27 01:00", "30min"),
            ("2024-03-10 01:00", "h"),
            ("2024-11-03 00:00", "h"),
            ("2024-04-07 01:00", "15min"),
            ("2024-03-29 02:30", "D"),
            ("2024-10-25 02:30", "D"),
        ]:
            calls.append(
                (
                    f"tz {label} {start_text} {freq} periods",
                    {"start": start_text, "periods": 8, "freq": freq, "tz": zone},
                )
            )
            calls.append(
                (
                    f"tz {label} {start_text} {freq} end",
                    {
                        "start": start_text,
                        "end": str(pd.Timestamp(start_text) + pd.Timedelta(hours=60)),
                        "freq": freq,
                        "tz": zone,
                    },
                )
            )
            variants: list[dict[str, Any]] = [
                {"nonexistent": "shift_forward"},
                {"nonexistent": "NaT"},
                {"ambiguous": True},
                {"ambiguous": False},
                {"ambiguous": "NaT"},
                {"ambiguous": "infer"},
                {"nonexistent": _td(1, "h")},
                {"ambiguous": "NaT", "nonexistent": "shift_backward"},
            ]
            for kwargs in variants:
                text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                calls.append(
                    (
                        f"tz {label} {start_text} {freq} periods {text}",
                        {"start": start_text, "periods": 8, "freq": freq, "tz": zone, **kwargs},
                    )
                )
        for start_text in ["2024-03-31 02:30", "2024-10-27 02:30"]:
            points: list[dict[str, Any]] = [
                {},
                {"nonexistent": "shift_forward"},
                {"nonexistent": "NaT"},
                {"ambiguous": True},
                {"ambiguous": False},
                {"ambiguous": "infer"},
                {"ambiguous": "NaT"},
            ]
            for kwargs in points:
                text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                calls.append(
                    (
                        f"tz {label} point {start_text} {text}",
                        {"start": start_text, "periods": 3, "freq": "h", "tz": zone, **kwargs},
                    )
                )
    calls.append(
        (
            "tz sao paulo midnight D",
            {"start": "2018-11-02", "periods": 4, "freq": "D", "tz": "America/Sao_Paulo"},
        )
    )
    calls.append(
        (
            "tz sao paulo midnight D NaT",
            {
                "start": "2018-11-02",
                "periods": 4,
                "freq": "D",
                "tz": "America/Sao_Paulo",
                "nonexistent": "NaT",
            },
        )
    )
    # Errors.
    berlin = starts["berlin us"]
    errors: list[tuple[str, dict[str, Any]]] = [
        ("zones differ", {"start": berlin, "end": starts["new york s"], "freq": "h"}),
        ("tz differs", {"start": berlin, "periods": 3, "freq": "h", "tz": "America/New_York"}),
        (
            "tz utc differs",
            {"start": starts["utc ns"], "periods": 3, "freq": "h", "tz": "Europe/Berlin"},
        ),
        ("tz utc same", {"start": starts["utc ns"], "periods": 3, "freq": "h", "tz": "UTC"}),
        ("start NaT", {"start": NAT, "periods": 3}),
        ("end NaT", {"end": NAT, "periods": 3}),
        ("start NaT with unit", {"start": "NaT", "periods": 3, "unit": "s"}),
        ("periods float", {"start": berlin, "periods": 2.5, "freq": "h"}),
        ("periods integral float", {"start": berlin, "periods": 2.0, "freq": "h"}),
        ("periods bool", {"start": berlin, "periods": True, "freq": "h"}),
        ("only start", {"start": berlin}),
        ("only periods", {"periods": 3}),
        ("only freq", {"freq": "h"}),
        ("nothing", {}),
        ("all four", {"start": berlin, "end": _shifted(berlin, 3600), "periods": 2, "freq": "h"}),
        ("end and freq", {"end": berlin, "freq": "h"}),
        ("unit D", {"start": berlin, "periods": 3, "freq": "h", "unit": "D"}),
        ("unit lossy", {"start": starts["naive ms"], "periods": 3, "freq": "h", "unit": "s"}),
        ("inclusive wrong", {"start": berlin, "periods": 3, "freq": "h", "inclusive": "wrong"}),
        # A tick range localized as a whole (`tz_localize_to_utc`) across the spring gap.
        *[
            (
                f"tick nonexistent {text}",
                {
                    "start": "2024-03-31 01:30",
                    "periods": 3,
                    "freq": "30min",
                    "tz": "Europe/Berlin",
                    "nonexistent": value,
                },
            )
            for text, value in [("[NaT]", ["NaT"]), ("wrong", "wrong"), ("NaT", "NaT"), ("5", 5)]
        ],
        ("freq 0h periods", {"start": berlin, "periods": 3, "freq": "0h"}),
        ("freq 0h end", {"start": berlin, "end": _shifted(berlin, 3600), "freq": "0h"}),
        ("freq -1h end", {"start": _shifted(berlin, 36000), "end": berlin, "freq": "-1h"}),
        ("freq -1h periods", {"start": berlin, "periods": 4, "freq": "-1h"}),
        ("freq -1h end periods", {"end": berlin, "periods": 4, "freq": "-1h"}),
        # `Day` localizes a naive endpoint to `tz=None` first, which checks `ambiguous` and
        # `nonexistent` before the range meets a change of the clock.
        *[
            (
                f"day arguments {point} {freq} {text}",
                {point: wall, "periods": 4, "freq": freq, "tz": "Europe/Berlin", **kwargs},
            )
            for point, wall in [("start", "2024-03-30 02:15"), ("end", "2024-04-02 02:15")]
            for freq in ["D", "2D"]
            for text, kwargs in _named_kwargs(
                ("nonexistent wrong", {"nonexistent": "wrong"}),
                ("nonexistent [NaT]", {"nonexistent": ["NaT"]}),
                ("ambiguous [True]", {"ambiguous": [True]}),
                ("ambiguous wrong", {"ambiguous": "wrong"}),
                ("ambiguous infer", {"ambiguous": "infer"}),
                ("nonexistent shift_forward", {"nonexistent": "shift_forward"}),
            )
        ],
        *[
            (
                f"day arguments autumn {text}",
                {
                    "start": "2024-10-26 02:30",
                    "periods": 3,
                    "freq": "D",
                    "tz": "Europe/Berlin",
                    **kwargs,
                },
            )
            for text, kwargs in _named_kwargs(
                ("ambiguous [True]", {"ambiguous": [True]}),
                ("ambiguous [True, False, True]", {"ambiguous": [True, False, True]}),
                ("ambiguous wrong", {"ambiguous": "wrong"}),
                ("nonexistent wrong", {"nonexistent": "wrong"}),
                ("nonexistent [NaT]", {"nonexistent": ["NaT"]}),
            )
        ],
        # An aware endpoint is not localized as a point: `tz_localize_to_utc` of the range
        # checks `ambiguous` (its length) and then `nonexistent`, before the wall times.
        *[
            (
                f"day arguments aware {wall} {text}",
                {
                    "start": _raw_ts(_ts_value(utc, "us", "UTC"), "us", "Europe/Berlin"),
                    "periods": 3,
                    "freq": "D",
                    **kwargs,
                },
            )
            for wall, utc in [("02:15", "2024-03-30 01:15"), ("01:00", "2024-03-30 00:00")]
            for text, kwargs in _named_kwargs(
                ("nonexistent [NaT]", {"nonexistent": ["NaT"]}),
                ("nonexistent wrong", {"nonexistent": "wrong"}),
                ("nonexistent 5", {"nonexistent": 5}),
                ("nonexistent NaT", {"nonexistent": "NaT"}),
                ("ambiguous [True] nonexistent wrong", {"ambiguous": [True], "nonexistent": "x"}),
            )
        ],
        # A descending range whose end is off the grid: `(end - start) // stride` floors.
        *[
            (
                f"descending off grid {freq} {inclusive} {tz}",
                {
                    "start": "2024-01-02 04:15",
                    "end": "2024-01-02 01:45",
                    "freq": freq,
                    "inclusive": inclusive,
                    "tz": tz,
                },
            )
            for freq in ["-1h", "-90min", "-7min"]
            for inclusive in ["both", "left", "right", "neither"]
            for tz in [None, "Europe/Berlin"]
        ],
        *[
            (
                f"descending ns {start} {end} {freq}",
                {"start": _raw_ts(start, "ns"), "end": _raw_ts(end, "ns"), "freq": freq},
            )
            for start, end, freq in [
                (100, 0, "-7ns"),
                (10, 0, "-3ns"),
                (10, -1, "-3ns"),
                (0, -100, "-7ns"),
                (9, 0, "-3ns"),
                (100, 0, "7ns"),
            ]
        ],
        # A span below int64: NumPy computes `end - start` of Python ints in an object
        # array, which `np.linspace` cannot cast to float64.
        *[
            (
                f"linspace span {sign} {unit}",
                {
                    "start": _raw_ts(sign * (2**63 - 1), unit),
                    "end": _raw_ts(-sign * (2**63 - 1), unit),
                    "periods": 5,
                    "freq": None,
                },
            )
            for unit in ["s", "ms", "us", "ns"]
            for sign in [1, -1]
        ],
        ("freq 1ns unit s", {"start": berlin, "periods": 3, "freq": "1ns", "unit": "s"}),
        ("freq 1500ms unit s", {"start": berlin, "periods": 3, "freq": "1500ms", "unit": "s"}),
        ("start after end", {"start": _shifted(berlin, 7200), "end": berlin, "freq": "h"}),
        ("start equals end", {"start": berlin, "end": berlin, "freq": "h"}),
        (
            "start equals end left",
            {"start": berlin, "end": berlin, "freq": "h", "inclusive": "left"},
        ),
        (
            "start equals end neither",
            {"start": berlin, "end": berlin, "freq": "h", "inclusive": "neither"},
        ),
        ("periods 0", {"start": berlin, "periods": 0, "freq": "h"}),
        ("periods -1", {"start": berlin, "periods": -1, "freq": "h"}),
        ("periods -1 end", {"end": berlin, "periods": -1, "freq": "h"}),
        (
            "linspace periods -1",
            {"start": berlin, "end": _shifted(berlin, 60), "periods": -1, "freq": None},
        ),
        ("overflow start", {"start": "2262-04-10", "periods": 10, "freq": "D"}),
        ("overflow start s", {"start": _endpoint("2262-04-10", "s"), "periods": 10, "freq": "D"}),
        ("overflow end", {"end": "1677-09-23", "periods": 10, "freq": "D"}),
        ("overflow periods", {"start": "2024-01-01", "periods": 2**62, "freq": "h"}),
        ("near max", {"end": _raw_ts(2**63 - 1, "ns"), "periods": 3, "freq": "1ns"}),
        ("near max start", {"start": _raw_ts(2**63 - 3, "ns"), "periods": 3, "freq": "1ns"}),
        ("near min", {"start": _raw_ts(-(2**63) + 1, "ns"), "periods": 3, "freq": "1ns"}),
        ("near min end", {"end": _raw_ts(-(2**63) + 3, "ns"), "periods": 3, "freq": "1ns"}),
        (
            "near max end bound",
            {"start": _raw_ts(2**63 - 10, "ns"), "end": _raw_ts(2**63 - 1, "ns"), "freq": "4ns"},
        ),
        ("near min end on NaT", {"end": _raw_ts(-(2**63) + 2, "ns"), "periods": 3, "freq": "1ns"}),
        ("overflow start positive", {"start": "2200-01-01", "periods": 3 * 10**15, "freq": "h"}),
        (
            "overflow start positive below uint64",
            {"start": "2200-01-01", "periods": 4 * 10**9, "freq": "h"},
        ),
        (
            "linspace fraction",
            {
                "start": "2024-01-01",
                "end": "2024-01-01 00:00:00.000000010",
                "periods": 4,
                "freq": None,
            },
        ),
        (
            "linspace fraction backwards",
            {
                "start": "2024-01-01 00:00:00.000000010",
                "end": "2024-01-01",
                "periods": 4,
                "freq": None,
            },
        ),
        *[
            (
                f"linspace start equals end {inclusive}",
                {
                    "start": "2024-01-01 10:00",
                    "end": "2024-01-01 10:00",
                    "periods": 5,
                    "freq": None,
                    "inclusive": inclusive,
                },
            )
            for inclusive in ["both", "left", "right", "neither"]
        ],
        *[
            (
                f"linspace endpoints NaT {inclusive}",
                {
                    "start": "2024-03-31 02:30",
                    "end": "2024-03-31 02:45",
                    "periods": 5,
                    "freq": None,
                    "tz": "Europe/Berlin",
                    "nonexistent": "NaT",
                    "inclusive": inclusive,
                },
            )
            for inclusive in ["both", "left", "right", "neither"]
        ],
        ("bad string", {"start": "not a date", "periods": 3}),
        ("bad freq", {"start": berlin, "periods": 3, "freq": "1xyz"}),
        (
            "normalize aware",
            {"start": berlin, "end": _shifted(berlin, 86400 * 3), "freq": "D", "normalize": True},
        ),
        (
            "normalize tz",
            {
                "start": "2024-03-30 22:00",
                "periods": 3,
                "freq": "D",
                "normalize": True,
                "tz": "Europe/Berlin",
            },
        ),
    ]
    # A span opposite to the step: `(end - start) // stride` floors it (no value).
    for start_ns, end_ns, freq in [(1, 0, "2ns"), (3, 0, "2ns"), (0, -3, "2ns"), (0, 3, "-2ns")]:
        calls.append(
            (
                f"span opposite to the step {start_ns} {end_ns} {freq}",
                {"start": _raw_ts(start_ns, "ns"), "end": _raw_ts(end_ns, "ns"), "freq": freq},
            )
        )
    for label, kwargs in calls + errors:
        case.call(label, CTX, kwargs)
    return case


def dtu_target_dt(text: str, tz: Any, cls: str) -> dict[str, Any]:
    """A ``datetime`` descriptor of the wall time ``text`` in ``tz`` (class ``cls``)."""
    ts = pd.Timestamp(text)
    fields = [ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second, ts.microsecond]
    return pt_target._dt(*fields, tz=tz, cls=cls)


# ---------------------------------------------------------------- to_datetime


def _container(container: str, values: list[Any], dtype: str = "object") -> dict[str, Any]:
    return {"container": container, "dtype": dtype, "values": values}


def _str_series(values: list[Any]) -> dict[str, Any]:
    """A ``Series`` of ``values`` with the dtype pandas infers, which must be ``str``.

    ``read_csv`` and a ``Series`` of provider strings hold this dtype; the case records
    the values given, ``None`` included, which the ``str`` dtype holds as ``NaN``.
    """
    if not _infers_str(values):
        raise ValueError(f"pandas infers no str dtype for {values!r}")
    return _container("series", values, "str")


def _str_index(values: list[Any]) -> dict[str, Any]:
    """An ``Index`` of ``values`` with the ``str`` dtype pandas infers (see ``_str_series``)."""
    if not _infers_str(values) or pd.Index(values).dtype != "str":
        raise ValueError(f"pandas infers no str dtype for {values!r}")
    return _container("index", values, "str")


def _infers_str(values: list[Any]) -> bool:
    """``pd.Series(values)`` has the ``str`` dtype: strings, with ``None`` among them."""
    if any(not (isinstance(v, str) or v is None) for v in values):
        return False
    return any(v is not None for v in values) and pd.Series(values).dtype == "str"


def _berlin_isoformats(start: str, periods: int, freq: str) -> list[str]:
    stamps = pd.date_range(start, periods=periods, freq=freq, tz="Europe/Berlin")
    return [stamp.isoformat() for stamp in stamps]


def _tibber_isoformats() -> list[str]:
    """The strings of ``prediction/elecpricetibber.py:327``.

    ``isoformat()`` of pendulum ``DateTime``s in Berlin, quarter-hours across the end of
    summer time.
    """
    start = pendulum.datetime(2024, 10, 27, 1, 30, tz="Europe/Berlin")
    return [start.add(minutes=15 * i).isoformat() for i in range(10)]


STRING_SETS: dict[str, list[Any]] = {
    "openmeteo": [f"2024-03-31T{h:02d}:{m:02d}" for h in range(0, 4) for m in (0, 15, 30, 45)],
    "isoformat berlin": _berlin_isoformats("2024-03-30 22:00", 6, "h"),
    "isoformat berlin fall": _berlin_isoformats("2024-10-27 00:00", 5, "h"),
    "tibber pendulum isoformat": _tibber_isoformats(),
    "isoformat utc fraction": [
        "2024-06-01T12:00:00+00:00",
        "2024-06-01T12:00:00.123000+00:00",
        None,
    ],
    "csv utc": ["2024-01-01 00:00:00+00:00", "2024-01-01 01:00:00+00:00"],
    "available": ["2024-06-01T12:00:00.123000+00:00", None, "2024-06-01T12:15:00+00:00"],
    "dates": ["2024-01-01", "2024-01-02"],
    "mixed units": [
        "2024-01-01 10:00:00",
        "2024-01-01 10:00:00.5",
        "2024-01-01 10:00:00.000001",
        "2024-01-01 10:00:00.000000001",
    ],
    "aware then naive": ["2024-01-01 10:00:00+01:00", "2024-01-01 10:00:00"],
    "naive then aware": ["2024-01-01 10:00:00", "2024-01-01 10:00:00+01:00"],
    "two offsets": ["2024-01-01 10:00:00+01:00", "2024-01-01 10:00:00+02:00"],
    "zulu": ["2024-01-01T10:00:00Z", "2024-01-01T11:00:00Z"],
    "zulu and offset": ["2024-01-01T10:00:00Z", "2024-01-01T11:00:00+00:00"],
    "nulls": [None, "2024-01-01", float("nan"), "", "NaT", NAT],
    "empty first": ["", "2024-01-01"],
    "empty then date then slashes": ["", "2024-01-01", "2024/01/02"],
    "only nulls": ["NaT", "nan", None, float("nan")],
    "numbers as strings": ["20240101", "20240102"],
    "epoch as strings": ["1700000000", "1700000001"],
    "date then number": ["2024-01-01", "1700000000"],
    "date then compact": ["2024-01-01", "20240102"],
    "date then slashes": ["2024-01-01", "2024/01/02"],
    "lowercase t": ["2024-01-01T10:00", "2024-01-01t11:00"],
    "spaces": [" 2024-01-01", "2024-01-01 "],
    "year month": ["2024-01", "2024-02"],
    "year": ["2024", "2025"],
    "hour": ["2024-01-01 10", "2024-01-01 11"],
    "nanos offset": ["2024-01-01 10:00:00.123456789+05:30"],
    "old": ["1500-01-01", "2024-01-01"],
    "far and nanos": ["2300-01-01", "2024-01-01 00:00:00.000000001"],
    "day 30 feb": ["2024-02-30"],
    "month 13": ["2024-13-01"],
    "hour 25": ["2024-01-01 25:00"],
    "not a date": ["not a date"],
    "date then garbage": ["2024-01-01", "garbage"],
    "month names": ["Jan 1 2024", "Feb 2 2024"],
    "slashes": ["01/02/2024", "03/04/2024"],
    "offset with seconds": ["2024-01-01 10:00:00+01:00:30"],
    "offset compact": ["2024-01-01 10:00:00+0100", "2024-01-01 11:00:00+0100"],
    "minute offset": ["2024-01-01T10:00+01:00"],
    "space offset": ["2024-01-01 10:00:00 +01:00"],
    "single digits": ["2024-1-5 3:04:05", "2024-1-6 3:04:05"],
    "repeated": ["2024-01-01"] * 30 + ["2024-01-02"] * 30 + [None],
    "repeated offsets": ["2024-01-01 10:00:00+01:00"] * 40 + ["2024-01-01 10:00:00+02:00"] * 20,
    "dot dates": ["2024.01.02", "2024.01.03"],
    "utc name": ["2024-01-01 10:00:00 UTC", "2024-01-01 11:00:00 UTC"],
    "year zero": ["0000-01-01"],
    "negative year": ["-2024-01-01"],
    # Guessed formats that are not ISO 8601 (`array_strptime` with its regex), and strings
    # whose format is not guessed (`dateutil` per element, after a `UserWarning`).
    "zulu minutes": ["2024-01-01T10:15Z", "2024-01-01T11:30Z"],
    "offset minutes": ["2024-01-01T10:15+01:00", "2024-01-02T10:15+01:00"],
    "day month name": ["14 March 2024", "15 March 2024", None],
    # Each month by its full and its abbreviated name (`%B`, `%b`).
    "full month names": [
        f"14 {m} 2024"
        for m in [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ]
    ],
    "abbreviated month names": [
        f"14 {m} 2024"
        for m in [
            "Jan",
            "Feb",
            "Mar",
            "Apr",
            "May",
            "Jun",
            "Jul",
            "Aug",
            "Sep",
            "Oct",
            "Nov",
            "Dec",
        ]
    ],
    "upper month name": ["14 MARCH 2024", "15 march 2024"],
    "day first slashes": ["13/01/2024", "14/01/2024"],
    "month first slashes time": ["01/13/2024 10:00", "01/14/2024 11:30"],
    "dots": ["14.03.2024", "15.03.2024"],
    "dots then time": ["14.03.2024", "15.03.2024 10:15"],
    "dots fraction": ["14.03.2024 10:15:30.123456", "14.03.2024 10:15:30.5"],
    "rfc 2822": ["Thu, 14 Mar 2024 10:15:00 +0100", "Fri, 15 Mar 2024 10:15:00 +0100"],
    "rfc 2822 offsets": ["Thu, 14 Mar 2024 10:15:00 +0100", "Sun, 31 Mar 2024 10:15:00 +0200"],
    "month name pm": ["March 14, 2024 10:15 PM", "March 15, 2024 12:05 AM"],
    "abbreviated month": ["Mar 14 2024", "Apr 1 2024"],
    "dashed month": ["14-Mar-2024", "15-mar-2024"],
    "weekday": ["Thursday, March 14, 2024", "Friday, March 15, 2024"],
    "wrong weekday": ["Monday, March 14, 2024"],
    "utc name minutes": ["2024-01-01 10:00 UTC", "2024-06-01 10:00 UTC"],
    "gmt name": ["2024-01-01 10:00:00 GMT", "2024-01-02 10:00:00 GMT"],
    "two digit year": ["14/03/24", "15/03/24"],
    "time first": ["10:15 14.03.2024", "11:15 15.03.2024"],
    "number then date": ["1", "2024-01-01"],
    "quarters": ["2024Q1", "2024Q2"],
    "word then date": ["yesterday", "2024-01-01"],
    "day month then iso": ["14 Mar", "2024-03-14"],
    "three dotted parts": ["1.2.2024", "2.2.2024"],
    "month name then nan": ["March 2024", None, "April 2024"],
    "year 99": ["0099-01-01", "0100-01-01"],
    "year 99 month name": ["1 March 0099", "2 March 0099"],
}

# Formats given to `to_datetime` that are not ISO 8601, with the strings they parse.
NONISO_FORMAT_CALLS: list[tuple[str, list[Any]]] = [
    ("%d.%m.%Y %H:%M", ["14.03.2024 10:15", "1.3.2024 7:05", "14.03.2024"]),
    ("%d %B %Y", ["14 March 2024", "1 MAY 2024", "1 \u017feptember 2024"]),
    ("%d %b %Y %I:%M %p", ["14 Mar 2024 10:15 PM", "14 Mar 2024 12:00 am"]),
    ("%Y-%m-%d %H:%M:%S %Z", ["2024-01-01 10:00:00 UTC", "2024-01-01 10:00:00 Europe/Berlin"]),
    ("%Y-%m-%d %H:%M %Z", ["2024-07-01 10:00 Europe/Berlin", "2024-01-01 10:00 Europe/Berlin"]),
    ("%Y-%m-%d %H:%M %Z", ["2024-03-31 02:30 Europe/Berlin"]),
    ("%Y-%m-%d %H:%M %Z", ["2024-10-27 02:30 Europe/Berlin"]),
    ("%Y-%m-%d %H:%M %Z", ["2024-01-01 10:00 utc"]),
    ("%Y %j", ["2024 060", "2023 365", "2023 366"]),
    ("%Y %U %w", ["2024 10 4", "2024 00 0"]),
    ("%Y %W %a", ["2024 10 Thu", "2024 0 Mon"]),
    ("%G-%V-%u", ["2024-11-4", "2020-53-1", "2021-53-1"]),
    ("%y%m%d", ["240314", "690101", "680101"]),
    ("%c", ["Thu Mar 14 10:15:00 2024"]),
    ("%x %X", ["03/14/24 10:15:00"]),
    ("%Y-%m-%dT%H:%M:%S.%N", ["2024-01-01T10:00:00.123456789"]),
    ("%-m/%-d/%Y", ["3/14/2024"]),
    ("%Y%m%d%H%M", ["202403141015"]),
    ("%d/%m/%Y %H:%M:%S%z", ["14/03/2024 10:15:00+01:00", "14/03/2024 10:15:00-0230"]),
    ("%Y-%m-%d %Q", ["2024-01-01 x"]),
    ("%Y-%m-%d %", ["2024-01-01 %"]),
    ("%Y-%m-%d % d", ["2024-01-01  1"]),
    ("%Y %W", ["2024 10"]),
    ("%Y-%m-%d %H:%M %Z%z", ["2024-01-01 10:00 UTC+0000"]),
    ("%G-%V", ["2024-11"]),
    ("%Y %V %u", ["2024 11 4"]),
    ("%Y %j %G-%V-%u", ["2024 060 2024-11-4"]),
    ("%Y-%m-%d", [1, 2.5, "2024-01-01"]),
    ("%d'%m'%Y", ["14'03'2024", "14\u02bc03\u02bc2024"]),
    # Brackets of the literal text are escaped: they open no class.
    ("[%Y-%m-%d]", ["[2024-03-14]", "2024-03-14"]),
    ("%Y]%m[%d", ["2024]03[14"]),
    ("[^%Y]", ["[^2024]"]),
    ("%Y[\U00010400]%m", ["2024[\U00010428]03", "2024[\U00010400]03"]),
    # Characters beyond the BMP in the literal text, cased (Deseret) and not.
    ("%Y\U00010400%m", ["2024\U0001040003", "2024\U0001042803", "2024x03"]),
    ("%Y\U0001f600%m", ["2024\U0001f60003"]),
    ("%Y\u212a%m", ["2024k03", "2024K03"]),
    ("%Y\\%m", ["2024\\03"]),
]

STRING_KWARGS: list[dict[str, Any]] = [
    {},
    {"utc": True},
    {"format": "mixed"},
    {"format": "mixed", "utc": True},
    {"format": "ISO8601"},
    {"format": "ISO8601", "utc": True},
    {"errors": "coerce"},
    {"errors": "coerce", "utc": True},
    {"format": "mixed", "errors": "coerce"},
]

FORMATS = [
    "%Y-%m-%d",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%d %H:%M:%S.%f",
    "%Y-%m-%dT%H:%M:%S%z",
    "%Y-%m-%d %H:%M:%S%z",
    "%Y%m%d",
    "%Y-%m",
    "%Y",
]


def _datetime_elements() -> dict[str, list[Any]]:
    berlin_dt = dtu_target_dt("2024-03-31 01:30", BERLIN, "stdlib")
    berlin_summer = dtu_target_dt("2024-03-31 03:30", BERLIN, "stdlib")
    new_york = dtu_target_dt("2024-03-31 01:30", NEW_YORK, "stdlib")
    pendulum = dtu_target_dt("2024-03-31 01:30", _PENDULUM_BERLIN, "pendulum")
    pendulum_summer = dtu_target_dt("2024-03-31 03:30", _PENDULUM_BERLIN, "pendulum")
    naive = pt_target._dt(2024, 1, 1, 10, 0, 0, 500)
    naive2 = pt_target._dt(2024, 1, 2, 10, 0, 0, 0)
    fixed = pt_target._dt(2024, 1, 1, 10, 0, 0, 0, tz=KOLKATA)
    date = {"kind": "date", "class": "stdlib", "fields": [2024, 1, 1]}
    ts_ns = _endpoint("2024-01-01 10:00:00.000000001", "ns")
    ts_s = _endpoint("2024-01-01 10:00:00", "s")
    ts_berlin = _endpoint("2024-03-31 01:30", "us", "Europe/Berlin")
    ts_utc = _endpoint("2024-03-31 01:30", "ms", "UTC")
    return {
        "pendulum berlin": [pendulum, pendulum_summer],
        "pendulum and none": [pendulum, None, pendulum_summer],
        "datetimes berlin": [berlin_dt, berlin_summer],
        "datetimes two zones": [berlin_dt, new_york],
        "datetimes naive": [naive, naive2],
        "naive and aware": [naive, berlin_dt],
        "aware and naive": [berlin_dt, naive],
        "fixed and berlin": [fixed, berlin_dt],
        "timestamps units": [ts_s, ts_ns],
        "timestamp and datetime": [ts_s, naive],
        "timestamps aware": [ts_berlin, ts_utc],
        "timestamp aware and string": [ts_berlin, "2024-03-31 01:30+01:00"],
        "datetime and string": [naive, "2024-01-01 10:00"],
        "aware datetime and offset string": [berlin_dt, "2024-03-31 01:30+01:00"],
        "dates": [date, date],
        "date and string": [date, "2024-01-01 10:00"],
        "date and datetime": [date, naive],
        "ints": [1, 2],
        "int nat": [1, NPY_NAT],
        "floats": [1.5, 2.0, float("nan")],
        "float nat": [float(NPY_NAT), 1.0],
        "int and string": [1700000000, "2024-01-01"],
        "string and int": ["2024-01-01", 1700000000],
        "big int": [2**62],
        "huge float": [1e20],
        "bool": [True],
        "string and bool": ["2024-01-01", False],
        "string and date": ["2024-01-01 10:00", date],
        "string and datetime": ["2024-01-01 10:00", naive],
        "offset string and aware datetime": ["2024-03-31 01:30+01:00", berlin_dt],
        "offset string and date": ["2024-01-01 10:00:00+01:00", date],
        "offset string and int": ["2024-01-01 10:00:00+01:00", 1700000000],
    }


def _cache_patterns() -> dict[str, list[Any]]:
    """Patterns repeated to 50, 51 and 52 values for the cache of ``to_datetime``.

    Two equal timestamps with unequal hashes are left out: where pandas' hash table takes
    them for one depends on its slots (``rust/PORTING.md``).
    """
    fold0 = dtu_target_dt("2024-10-27 02:30", BERLIN, "stdlib")
    fold1 = dict(fold0, fold=1)
    pendulum0 = dtu_target_dt("2024-10-27 02:30", _PENDULUM_BERLIN, "pendulum")
    pendulum1 = dict(pendulum0, fold=1)
    utc_same = dtu_target_dt("2024-10-27 00:30", _fixed(0), "stdlib")
    naive = pt_target._dt(2024, 1, 1, 10, 0, 0, 0)
    ts_fold1 = _raw_ts(_ts_value("2024-10-27 01:30", "us", "UTC"), "us", "Europe/Berlin")
    return {
        "int and string": [1, "2024-01-01"],
        "bool and string": [True, "2024-01-01"],
        "int and float": [1, 1.0],
        "bool and int": [True, 1],
        "bools": [True, False],
        "float nan and string": [float("nan"), "2024-01-01"],
        "berlin fold datetimes": [fold0, fold1],
        "pendulum fold datetimes": [pendulum0, pendulum1],
        "timestamp fold and datetime": [ts_fold1, fold0],
        "berlin and utc same instant": [fold0, utc_same],
        "units": [_raw_ts(0, "s"), _raw_ts(0, "ns")],
        "one instant in two units": [_raw_ts(1, "s"), _raw_ts(10**9, "ns")],
        "nan and now": [float("nan"), "now"],
        "two ints": [1, 2],
        "int and float values": [1, 2.5],
        "naive none nat": [naive, None, NAT],
        "strings none nan": ["2024-01-01 10:00", None, float("nan")],
        "now": ["now", "2024-01-01 10:00"],
        "one string": ["14 March 2024"],
        "offset strings": ["2024-01-01T10:15+01:00", "2024-01-01T10:15Z"],
        "date and string": [{"kind": "date", "class": "stdlib", "fields": [2024, 1, 1]}, "x"],
        # `np.array` of a list drops the NULs that end a string; the lookup keeps them.
        "string ending in nul": ["2024-01-01\x00"],
        "strings with and without nul": ["2024-01-01", "2024-01-01\x00\x00"],
        "string with inner nul": ["2024-01-01\x00x", "2024-01-02"],
        "nul and string": ["\x00", "2024-01-01"],
        # Three values, two of them null: the index of unique values holds `None` and
        # `NaT`, which `drop_duplicated` takes for one.
        "none nat timestamp": [None, NAT, _raw_ts(1, "ns")],
        "string and nan": ["2024-01-01", float("nan")],
    }


def _cache_shares() -> dict[str, list[Any]]:
    """Lists around the share of distinct values ``should_cache`` allows.

    ``"now"`` reads the clock once per value converted: once with the cache.
    """

    def minutes(start: int, count: int) -> list[Any]:
        return [f"2024-01-01 {m // 60:02d}:{m % 60:02d}" for m in range(start, start + count)]

    return {
        # 51 values: the first 5 hold 3 distinct (at most 3.5), then 4.
        "three of five": ["now", *minutes(0, 2), "now", "now", *["now"] * 46],
        "four of five": ["now", *minutes(0, 3), "now", *["now"] * 46],
        # `set` takes 1 and 1.0 for one value: 3 distinct.
        "ints and floats of one value": [1, 1.0, 2.0, 2, "now", *["now"] * 46],
        # 6,000 values: the first 500 are read, 350 distinct, at most 70 %; the first
        # 600 hold 450.
        "first 500 of 6000": ["now", *minutes(0, 349), *["now"] * 150, *minutes(349, 100)]
        + ["now"] * 5400,
    }


def _cache_samples() -> dict[str, list[Any]]:
    """Lists whose first tenth ``should_cache`` reads by Python's ``set``.

    The ``set`` keeps two equal timestamps of unequal hashes apart, whatever its layout.
    """
    year_10000 = [_raw_ts(253402300800, "s"), _raw_ts(253402300800000, "ms")]
    seconds = [_raw_ts(k, "s") for k in range(3)]
    return {
        # 5 distinct of 5: no cache.
        "two equal timestamps of unequal hashes": [*year_10000, *seconds, *[None] * 46],
    }


def _kwargs_list(items: list[dict[str, Any]]) -> list[dict[str, Any]]:
    return items


def _to_datetime_case() -> Case:
    case = dtu_target._case(
        "pandasindex/to_datetime",
        to_datetime,
        "pd.to_datetime of scalars, lists, arrays, Index and Series of strings, numbers, "
        "datetimes and datetime64 values, with utc, format (None, mixed, ISO8601, ISO "
        "formats), exact, unit and errors, as EOS calls it and around those forms.",
    )
    calls: list[tuple[str, dict[str, Any], dict[str, Any]]] = []
    for name, values in STRING_SETS.items():
        for kwargs in STRING_KWARGS:
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            for container in ["list", "series"]:
                calls.append(
                    (f"strings {name} {container} {text}", _container(container, values), kwargs)
                )
        for fmt in FORMATS:
            for exact in [True, False]:
                kwargs = {"format": fmt} if exact else {"format": fmt, "exact": False}
                calls.append(
                    (
                        f"strings {name} format {fmt} exact={exact}",
                        _container("list", values),
                        kwargs,
                    )
                )
                calls.append(
                    (
                        f"strings {name} format {fmt} exact={exact} coerce",
                        _container("list", values),
                        {**kwargs, "errors": "coerce"},
                    )
                )
        calls.append((f"strings {name} index utc", _container("index", values), {"utc": True}))
        for kwargs in _kwargs_list([{}, {"utc": True}, {"errors": "coerce"}]):
            if not _infers_str(values):
                continue
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            calls.append((f"strings {name} str series {text}", _str_series(values), kwargs))
        if _infers_str(values):
            # The index `read_csv(index_col=0)` gives (`elecpriceresidualloaddata.py:165`).
            calls.append((f"strings {name} str index utc", _str_index(values), {"utc": True}))
        calls.append(
            (f"strings {name} array mixed", _container("array", values), {"format": "mixed"})
        )
    for fmt, values in NONISO_FORMAT_CALLS:
        for extra in _kwargs_list([{}, {"exact": False}, {"errors": "coerce"}, {"utc": True}]):
            text = " ".join(f"{k}={v}" for k, v in extra.items())
            calls.append(
                (
                    f"strings format {fmt!r} {values!r} {text}",
                    _container("list", values),
                    {"format": fmt, **extra},
                )
            )
    for name, values in _datetime_elements().items():
        for kwargs in _kwargs_list(
            [
                {},
                {"utc": True},
                {"format": "mixed"},
                {"errors": "coerce"},
                {"format": "ISO8601", "utc": True},
                {"unit": "s"},
                {"unit": "ms", "utc": True},
            ]
        ):
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            calls.append((f"objects {name} {text}", _container("list", values), kwargs))
    # The lists of the constructor case.
    for name, values in _construct_elements().items():
        for kwargs in _kwargs_list([{}, {"utc": True}]):
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            calls.append((f"objects {name} {text}", _container("list", values), kwargs))
    # The cache of unique values: above 50 values, at most 70 % distinct in the first
    # tenth. The clock advances, so the reads of "now" show the values converted.
    cache_calls: list[tuple[str, dict[str, Any], dict[str, Any]]] = []
    for name, pattern in _cache_patterns().items():
        for size in (50, 51, 52):
            values = (pattern * (size // len(pattern) + 1))[:size]
            for container in ("list", "array", "index", "series"):
                for kwargs in _kwargs_list([{}, {"utc": True}, {"errors": "coerce"}]):
                    text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                    label = f"cache {name} {size} {container} {text}"
                    cache_calls.append((label, _container(container, values), kwargs))
            if _infers_str(values):
                for kwargs in _kwargs_list([{}, {"utc": True}]):
                    text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                    label = f"cache {name} {size} str series {text}"
                    cache_calls.append((label, _str_series(values), kwargs))
    # `unit=` and an ISO format leave the cache out: "now" is read once per value.
    now = (_cache_patterns()["now"] * 26)[:51]
    for name in ("now", "int and string"):
        values = (_cache_patterns()[name] * 26)[:51]
        for container in ("list", "series"):
            label = f"cache unit {name} 51 {container} unit=s"
            cache_calls.append((label, _container(container, values), {"unit": "s"}))
    for fmt in ("%Y-%m-%d %H:%M", "%H:%M %Y-%m-%d", "ISO8601", "mixed"):
        cache_calls.append(
            (f"cache format now 51 list format={fmt}", _container("list", now), {"format": fmt})
        )
    for name, values in _cache_shares().items():
        cache_calls.append((f"cache share {name}", _container("list", values), {}))
    for name, values in _cache_samples().items():
        for container in ("list", "array", "index", "series"):
            for kwargs in _kwargs_list([{}, {"utc": True}]):
                text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                label = f"cache sample {name} {container} {text}"
                cache_calls.append((label, _container(container, values), kwargs))
    # Numeric arrays and Series, with and without unit.
    presence = [1711843200.0 + 900 * k + 450.0 for k in range(6)]
    smard = [1711843200000 + 3600000 * k for k in range(4)]
    numeric: dict[str, tuple[str, list[Any]]] = {
        "presence floats": ("float64", presence),
        "smard ms": ("int64", smard),
        "ints": ("int64", [0, 1, -1, 1700000000]),
        "ints nat": ("int64", [NPY_NAT, 5]),
        "ints big": ("int64", [2**62, 1]),
        "ints near max": ("int64", [2**63 - 1]),
        "floats fraction": ("float64", [1.5, float("nan"), -0.25]),
        "floats integral": ("float64", [1.0, float("nan"), 2.0]),
        "floats huge": ("float64", [1e20, 1.0]),
        "floats inf": ("float64", [float("inf")]),
        "floats nat": ("float64", [float(NPY_NAT)]),
        "floats tiny": ("float64", [1e-10, 123456.789012345]),
        "floats negative": ("float64", [-1.5, -1e9]),
        # Below 2**63, 2**63, -2**63 and the float below it: numpy's cast gives the
        # int64 minimum beyond int64 (x86-64 `cvttsd2si`).
        "floats int64 bounds": (
            "float64",
            [9.223372036854775e18, 2.0**63, -(2.0**63), -9.223372036854777e18, float("-inf")],
        ),
        "bools": ("bool", [True, False]),
    }
    for name, (dtype, values) in numeric.items():
        for unit in [None, "s", "ms", "us", "ns"]:
            for extra in _kwargs_list([{}, {"utc": True}, {"errors": "coerce"}]):
                kwargs = dict(extra)
                if unit is not None:
                    kwargs["unit"] = unit
                if dtype == "bool" and unit is not None:
                    continue
                text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                for container in ["array", "series"]:
                    calls.append(
                        (
                            f"numbers {name} {container} {text}",
                            _container(container, values, dtype),
                            kwargs,
                        )
                    )
    # Every kind of unit text: numpy parses it in `astype(f"datetime64[{unit}]")` first on
    # the int path, pandas in `abbrev_to_npy_unit` on the others.
    unit_values: dict[str, tuple[str, list[Any]]] = {
        "ints": ("int64", [5, -7, 0]),
        "ints big": ("int64", [2**62, 1]),
        "ints empty": ("int64", []),
        "floats round": ("float64", [5.0, -7.0, float("nan")]),
        "floats fraction": ("float64", [1.5, -0.25]),
        "floats huge": ("float64", [1e20, 1.0]),
        "floats huge fraction": ("float64", [1e20, 1.2]),
    }
    units = ["bogus", "µs", "μs", "", "ps", "fs", "as", "Y", "M", "W", "D", "h", "m"]
    units += ["generic", "10s", "2D", "S", "min", "Y2"]
    for name, (dtype, values) in unit_values.items():
        for unit in units:
            for extra in _kwargs_list([{"utc": True}, {"errors": "coerce"}]):
                text = " ".join(f"{k}={v}" for k, v in extra.items())
                calls.append(
                    (
                        f"numbers unit {unit!r} {name} {text}",
                        _container("array", values, dtype),
                        {**extra, "unit": unit},
                    )
                )
    for unit in units:
        calls.append(
            (
                f"numbers unit {unit!r} objects",
                _container("list", [5, "2024-01-01"]),
                {"unit": unit, "utc": True},
            )
        )
    # Numbers beyond the unit's range among other objects: `cast_from_unit` goes through
    # `np.datetime64(int(ts), unit)` for Y and M, through `<int64_t>ts` otherwise.
    unit_objects = {
        "huge float": [1e20, "2024-01-01"],
        "big int": [2**62, "2024-01-01"],
        "fraction": [1.5, "2024-01-01"],
    }
    for name, values in unit_objects.items():
        for unit in ["Y", "M", "W", "D", "s", "ps"]:
            for extra in _kwargs_list([{"utc": True}, {"errors": "coerce"}]):
                text = " ".join(f"{k}={v}" for k, v in extra.items())
                calls.append(
                    (
                        f"numbers unit {unit!r} objects {name} {text}",
                        _container("list", values),
                        {**extra, "unit": unit},
                    )
                )
    # A one-digit hour at the end: the C parser of ISO formats refuses it and the regex
    # path of `array_strptime` reads it, which differs from the C parser for the years
    # the regex path refuses (0 and negative years).
    for text in ["0000-01-01 1", "-0001-01-01 1", "0000-01-01 01", "2024-01-01 1", "2024-01-01 01"]:
        for extra in [{}, {"errors": "coerce"}]:
            label = " ".join(f"{k}={v}" for k, v in extra.items())
            calls.append(
                (
                    f"strings one-digit hour {text!r} format %Y-%m-%d %H {label}",
                    _container("list", [text]),
                    {**extra, "format": "%Y-%m-%d %H"},
                )
            )
    calls.append(
        (
            "numbers ints format and unit",
            _container("array", [1], "int64"),
            {"unit": "s", "format": "%Y"},
        )
    )
    calls.append(
        ("objects strings with unit", _container("list", ["2024-01-01", 5, 1.5]), {"unit": "s"})
    )
    calls.append(
        (
            "objects strings with unit utc",
            _container("list", ["2024-01-01+01:00", 5]),
            {"unit": "ms", "utc": True},
        )
    )
    # Ints beyond int64: `cast_from_unit` raises `OutOfBoundsDatetime` from the
    # `OverflowError` of `<int64_t>ts` (of `np.datetime64(ts, unit)` for Y and M) after it
    # read the unit, a format reads `str()` of them, and `np.array([v])` of a scalar in
    # [2**63, 2**64) is a uint64 array, which with unit= raises before
    # (`_to_datetime_with_unit`).
    big_values = {
        "2**63": 2**63,
        "2**64-1": 2**64 - 1,
        "2**64": 2**64,
        "-2**63-1": -(2**63) - 1,
        "10**30": 10**30,
        "2**200": 2**200,
        "-2**200": -(2**200),
        # Within int64, as the Rust form may hold them too.
        "-2**63": -(2**63),
        "2**63-1": 2**63 - 1,
    }
    big_kwargs = _kwargs_list(
        [
            {},
            {"utc": True},
            {"errors": "coerce"},
            {"unit": "s"},
            {"unit": "ms", "errors": "coerce"},
            {"unit": "Y"},
            {"unit": "M", "errors": "coerce"},
            {"unit": "D", "utc": True, "errors": "coerce"},
            {"unit": "bogus"},
            {"format": "mixed"},
            {"format": "ISO8601"},
            {"format": "%Y"},
            {"format": "%Y", "errors": "coerce"},
            {"format": "%Y-%m-%d"},
        ]
    )
    for name, big in big_values.items():
        desc = {"kind": "bigint", "text": str(big)}
        lists: dict[str, list[Any]] = {
            "alone": [desc],
            "with string": [desc, "2024-01-01"],
            "after string": ["2024-01-01", desc],
            "with none": [None, desc],
            "with int": [5, desc],
        }
        for kwargs in big_kwargs:
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            calls.append(
                (f"big int scalar {name} {text}", {"container": "scalar", "value": desc}, kwargs)
            )
            for lname, values in lists.items():
                for container in ["list", "array", "series"]:
                    calls.append(
                        (
                            f"big int {lname} {name} {container} {text}",
                            _container(container, values),
                            kwargs,
                        )
                    )
    # uint64 arrays, an Index and a Series: `ensure_object` makes ints of them without
    # unit=; with unit= one beyond int64 raises, or with errors coerced goes as objects.
    uints: dict[str, list[Any]] = {
        "small": [5, 7],
        "beyond int64": [{"kind": "bigint", "text": str(2**63)}, 5],
        "max": [{"kind": "bigint", "text": str(2**64 - 1)}],
        "empty": [],
    }
    for name, values in uints.items():
        for kwargs in big_kwargs:
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            for container in ["array", "index", "series"]:
                calls.append(
                    (
                        f"uint64 {name} {container} {text}",
                        _container(container, values, "uint64"),
                        kwargs,
                    )
                )
    # Above 50 values the cache is built of an object array, an Index or a Series as it
    # comes: the conversion of the unique values raises first.
    many_big = [{"kind": "bigint", "text": str(2**63)}] * 51
    for container in ["array", "index", "series"]:
        for kwargs in [{}, {"format": "%Y"}]:
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            calls.append(
                (f"big int cached {container} {text}", _container(container, many_big), kwargs)
            )
    # datetime64 values.
    dtis = {
        "naive ns": _dti([1711843200000000000, None], "ns"),
        "naive s": _dti([1711843200, 1711846800], "s"),
        "berlin us": _dti([1711843200000000, None], "us", BERLIN),
        "utc ms": _dti([1711843200000], "ms", UTC_ZI),
        "kolkata s": _dti([1711843200], "s", KOLKATA),
    }
    # What the PV adapter builds from stored milliseconds (`pvakkuadapt.py:498-504`,
    # `pvakkuadaptstore.py:663-666`): `Timestamp(ms, unit="ms", tz="UTC")` is in `us` with
    # `datetime.timezone.utc`, and an index of `NaT` only is naive `datetime64[s]`.
    stored = pd.Timestamp(1711843200000, unit="ms", tz="UTC")
    for name, built in {
        "pv timestamps": pd.Index([stored, pd.NaT]),
        "pv series": pd.DatetimeIndex(pd.Series([stored])),
        "pv nat only": pd.Index([pd.NaT]),
    }.items():
        values = [None if v == NPY_NAT else int(v) for v in built.asi8]  # type: ignore[attr-defined]
        tz = None if built.tz is None else pt_target._encode_tz(built.tz)  # type: ignore[attr-defined]
        dtis[name] = _dti(values, built.unit, tz)  # type: ignore[attr-defined]
    for name, desc in dtis.items():
        for container in ["index", "series", "array"]:
            if container == "array" and desc["tz"] is not None:
                continue
            for kwargs in _kwargs_list(
                [
                    {},
                    {"utc": True},
                    {"format": "mixed"},
                    {"utc": True, "format": "mixed"},
                    {"unit": "s"},
                ]
            ):
                text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                calls.append(
                    (
                        f"datetime64 {name} {container} {text}",
                        {"container": container, "dtype": "M8", "values": desc},
                        kwargs,
                    )
                )
    # Scalars.
    scalars: dict[str, Any] = {
        "string": "2024-01-01",
        "string offset": "2024-01-01T10:00:00+02:00",
        "string empty": "",
        "string nat": "NaT",
        "string bad": "not a date",
        "int": 1700000000,
        "float": 1.7e9,
        "nan": float("nan"),
        "none": None,
        "nat": NAT,
        "timestamp naive": _endpoint("2024-01-01 10:00", "s"),
        "timestamp berlin": _endpoint("2024-03-31 01:30", "us", "Europe/Berlin"),
        "pendulum": dtu_target_dt("2024-03-31 01:30", _PENDULUM_BERLIN, "pendulum"),
        "datetime": pt_target._dt(2024, 1, 1, 10, 0, 0, 500),
        "date": {"kind": "date", "class": "stdlib", "fields": [2024, 1, 1]},
        "bool": True,
    }
    for name, value in scalars.items():
        for kwargs in _kwargs_list(
            [{}, {"utc": True}, {"unit": "s"}, {"format": "mixed"}, {"errors": "coerce"}]
        ):
            text = " ".join(f"{k}={v}" for k, v in kwargs.items())
            calls.append((f"scalar {name} {text}", {"container": "scalar", "value": value}, kwargs))
    # Argument errors.
    dates = _container("list", ["2024-01-01"])
    calls.append(("errors ignore", dates, {"errors": "ignore"}))
    calls.append(("exact with mixed", dates, {"format": "mixed", "exact": True}))
    calls.append(("exact with ISO8601", dates, {"format": "ISO8601", "exact": False}))
    calls.append(("format and unit", dates, {"format": "%Y-%m-%d", "unit": "s"}))
    for label, arg, kwargs in calls:
        case.call(label, CTX, arg, kwargs, [])
    advancing = dtu_target._ctx("Europe/Berlin", tz="Europe/Berlin", step=1_234_567)
    for label, arg, kwargs in cache_calls:
        case.call(label, advancing, arg, kwargs, [])
    # "now" and "today" read the clock (`parse_today_now`): `Timestamp.now(timezone.utc)`
    # for "now" with `utc=True`, else the local wall time; once per value and again when
    # a finer resolution makes pandas parse the values a second time.
    clocks = {
        "frozen": CTX,
        "advancing berlin": dtu_target._ctx("Europe/Berlin", tz="Europe/Berlin", step=1_234_567),
    }
    clock_values: dict[str, list[Any]] = {
        "now": ["now"],
        "today": ["today"],
        "now today": ["now", "today", "now"],
        "now then ns": ["now", "2024-01-01 00:00:00.123456789"],
        "s then now": ["2024-01-01", "now"],
        "now and offset": ["now", "2024-01-01T00:00:00+01:00"],
        "now nat": ["now", None, "NaT"],
    }
    for clock, ctx in clocks.items():
        for name, values in clock_values.items():
            for container in ["list", "series"]:
                for kwargs in _kwargs_list(
                    [
                        {},
                        {"utc": True},
                        {"format": "ISO8601"},
                        {"format": "%Y-%m-%d", "errors": "coerce"},
                        {"format": "mixed", "utc": True},
                        {"unit": "ms"},
                        {"unit": "s", "utc": True},
                    ]
                ):
                    text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                    case.call(
                        f"clock {clock} {name} {container} {text}",
                        ctx,
                        _container(container, values),
                        kwargs,
                        [],
                    )
    return case


GUESS_STRINGS = sorted(
    {v for values in STRING_SETS.values() for v in values if isinstance(v, str)}
    | {
        "2024-01-01T10:00:00.5",
        "2024-01-01T10:00:00.123456789",
        "2024-01-01 10:00:00.1234567",
        "2024-01-01T10:00:00+05:30",
        "2024-01-01T10:00:00-0800",
        "2024-01-01 10:00:00 GMT",
        "2024-06",
        "20240101T1000",
        "2024-01-01 10:00:00 PM",
        "10:00",
        "2024-W01",
        "1.5",
        "2024-01-01 10:00:00.000",
        "2024 01 01",
        "2024-01-01 10:00:00Z",
    }
)


def _guess_case() -> Case:
    case = dtu_target._case(
        "pandasindex/guess_datetime_format",
        guess_datetime_format,
        "guess_datetime_format of the strings to_datetime sees, with its warnings.",
    )
    for text in GUESS_STRINGS:
        case.call(f"guess_datetime_format {text!r}", CTX, text, [])
    return case


# ---------------------------------------------------------------- zones


def _construct_elements() -> dict[str, list[Any]]:
    """Lists around the inference of the constructors, beyond ``_datetime_elements``."""
    pendulum = dtu_target_dt("2024-03-31 01:30", _PENDULUM_BERLIN, "pendulum")
    pendulum_utc = dtu_target_dt("2024-03-31 01:30", {"type": "Timezone", "key": "UTC"}, "pendulum")
    zoneinfo_berlin = dtu_target_dt("2024-01-01 12:00", BERLIN, "stdlib")
    timezone_utc = dtu_target_dt("2024-01-01 12:00", _fixed(0), "stdlib")
    naive = pt_target._dt(2024, 1, 1, 12, 0, 0, 123)
    fold0 = pt_target._dt(2024, 10, 27, 2, 30, 0, 0)
    fold1 = pt_target._dt(2024, 10, 27, 2, 30, 0, 0, fold=1)
    gap = pt_target._dt(2024, 3, 31, 2, 30, 0, 0)
    date = {"kind": "date", "class": "stdlib", "fields": [2024, 1, 1]}
    far_date = {"kind": "date", "class": "stdlib", "fields": [2500, 1, 1]}
    ts_ns = _endpoint("2024-01-01 10:00:00.000000001", "ns")
    return {
        "empty": [],
        "one pendulum": [pendulum],
        "one naive": [naive],
        "none": [None],
        "nat": [NAT],
        "nat and none": [NAT, None],
        "nan": [float("nan")],
        "nat and nan": [NAT, float("nan")],
        "none and pendulum": [None, pendulum],
        "nat and naive": [NAT, naive],
        "nan and naive": [float("nan"), naive],
        "none and naive": [None, naive],
        "pendulum berlin and utc": [pendulum, pendulum_utc],
        "zoneinfo and pendulum berlin": [zoneinfo_berlin, pendulum],
        # Not `timezone.utc` with `ZoneInfo("UTC")`: pandas takes a `ZoneInfo("UTC")`
        # for UTC only if it is the object pandas cached first (`is_utc_zoneinfo`),
        # which the zone cache cleared for the recording is not.
        "pendulum utc and timezone utc": [pendulum_utc, timezone_utc],
        "aware and int": [pendulum, 1],
        "int and aware": [1, pendulum],
        "int and naive": [1, naive],
        "naive and int": [naive, 1],
        "naive and date": [naive, date],
        "nat and int": [NAT, 1],
        "int and none": [1, None],
        "ints and float": [1, 2.5],
        "float and none": [1.5, None],
        "bools": [True, False],
        "bool and none": [True, None],
        "bool and int": [True, 1],
        "strings": ["2024-01-01", "2024-01-02 10:00"],
        "string and none": ["2024-01-01", None],
        "string and nan": ["2024-01-01", float("nan")],
        "string and nat": ["2024-01-01", NAT],
        "string and naive": ["2024-01-01", naive],
        "offset strings": ["2024-01-01 10:00+01:00", "2024-01-01 10:00+02:00"],
        "offset string": ["2024-01-01 10:00+01:00"],
        "fold datetimes": [fold0, fold1],
        "gap datetime": [gap],
        "ambiguous string": ["2024-10-27 02:30"],
        "ambiguous dateutil string": ["27.10.2024 02:30"],
        "gap string": ["2024-03-31 02:30"],
        "gap dateutil string": ["31.03.2024 02:30"],
        "now": ["now"],
        "today and string": ["today", "2024-01-01"],
        "near max string": ["2262-04-11 23:47:16.854775807"],
        "near min string": ["1677-09-21 00:12:43.145224193"],
        # Berlin's offset in 1677 is +00:53:28: the first lands on the NaT sentinel.
        "berlin nat sentinel string": ["1677-09-21 01:06:11.145224192"],
        "berlin past nat sentinel string": ["1677-09-21 01:06:11.145224193"],
        "far date and nanoseconds": [far_date, ts_ns],
        "far date and int": [far_date, 1],
        "far timestamp and nanoseconds": [_endpoint("3000-01-01", "s"), ts_ns],
        "far aware timestamp and nanoseconds": [
            _endpoint("3000-01-01", "s", "UTC"),
            _endpoint("2024-01-01", "ns", "UTC"),
        ],
        "quarter strings": ["2024Q1", "2024Q2"],
        "int nat sentinel": [NPY_NAT],
        # The value beyond the margin of the wall times raises before the next element.
        "near min string and bad": ["1677-09-21 00:12:43.145224193", "bad"],
        "near min string and now": ["1677-09-21 00:12:43.145224193", "now"],
    }


_CONSTRUCT_TZ: dict[str, dict[str, Any]] = {
    "no tz": {},
    "tz none": {"tz": None},
    "tz utc": {"tz": "UTC"},
    "tz berlin": {"tz": "Europe/Berlin"},
    "tz zoneinfo berlin": {"tz": _zone(BERLIN)},
    "tz pendulum berlin": {"tz": _zone(_PENDULUM_BERLIN)},
}


def _construct_case() -> Case:
    case = dtu_target._case(
        "pandasindex/construct",
        construct,
        "pd.DatetimeIndex(list, tz=...) and pd.Index(list) of datetimes, Timestamps, "
        "strings, numbers and missing values, and DatetimeIndex.date.",
    )
    for name, values in {**_datetime_elements(), **_construct_elements()}.items():
        for tz_name, kwargs in _CONSTRUCT_TZ.items():
            label = f"construct DatetimeIndex {name} {tz_name}"
            case.call(label, CTX, how="DatetimeIndex", data=values, kwargs=kwargs, warned=[])
        case.call(f"construct Index {name}", CTX, how="Index", data=values, kwargs={}, warned=[])
    # Ints beyond int64: `astype(np.int64)` of ints only overflows, the conversion of the
    # elements raises `OutOfBoundsDatetime` (`convert_to_tsobject` with a zone). The
    # `Index` of them is not ported.
    big = {"kind": "bigint", "text": str(2**63)}
    small = {"kind": "bigint", "text": str(-(2**63) - 1)}
    within = {"kind": "bigint", "text": "-9223372036854775808"}
    big_elements: dict[str, list[Any]] = {
        "big int": [big],
        "big int and int": [big, 1],
        "int and negative big int": [1, small],
        "big int and string": [big, "2024-01-01"],
        "string and big int": ["2024-01-01", big],
        "none and big int": [None, big],
        "big int within int64": [within, 5],
    }
    for name, values in big_elements.items():
        for tz_name, kwargs in _CONSTRUCT_TZ.items():
            label = f"construct DatetimeIndex beyond int64 {name} {tz_name}"
            case.call(label, CTX, how="DatetimeIndex", data=values, kwargs=kwargs, warned=[])
    # 23:30 UTC before and after the change to summer time, and NaT.
    points = [*_hourly_utc("2024-03-30 23:30", 2, 86400, "us"), None]
    s_max = (2**63 - 1) // 2
    indexes = {
        "naive": _dti(points, "us"),
        "utc": _dti(points, "us", UTC_ZI),
        "berlin": _dti(points, "us", BERLIN),
        "pendulum berlin": _dti(points, "us", _PENDULUM_BERLIN),
        "kolkata": _dti(points, "us", KOLKATA),
        "empty": _dti([], "ns"),
        "nat": _dti([None], "s"),
        "year 10000": _dti([253402300800], "s"),
        "year 0": _dti([-62135596800 - 86400], "s"),
        "beyond int": _dti([s_max], "s"),
    }
    for name, index in indexes.items():
        case.call(f"construct date {name}", CTX, how="date", data=index, kwargs={}, warned=[])
    return case


def _zone_object(tz: Any) -> Any:
    """Class, ``repr`` and ``str`` of a zone object, ``None`` for no zone."""
    if tz is None:
        return None
    return {
        "class": f"{type(tz).__module__}.{type(tz).__qualname__}",
        "repr": repr(tz),
        "str": str(tz),
    }


def zone_objects(ctx: dict[str, Any], how: str, tz: Any, values: Any) -> Any:
    """The zone objects of an index made by ``how`` with the zone ``tz``.

    ``index.tz``, ``index[0].tzinfo`` and whether both are one object, next to the index.
    ``values`` are the naive or UTC values of the index, or the ``datetime`` objects of
    ``to_datetime``.
    """

    def run() -> Any:
        zone = decode(tz)
        points = decode(values)
        if how == "tz_localize":
            index = points.tz_localize(zone)
        elif how == "tz_convert":
            index = points.tz_convert(zone)
        elif how == "date_range":
            index = pd.date_range(start="2024-03-31 00:00", periods=4, freq="1h", tz=zone)
        elif how == "series":
            series = pd.Series(points.tz_localize(zone))
            return {
                "index": encode(pd.DatetimeIndex(series)),
                "index_tz": _zone_object(series.dt.tz),
                "element_tz": _zone_object(series.iloc[0].tzinfo),
                "same_object": series.dt.tz is series.iloc[0].tzinfo,
            }
        elif how == "to_datetime":
            index = pd.to_datetime(points)
        else:
            index = pd.to_datetime(points, utc=True)
        return {
            "index": encode(index),
            "index_tz": _zone_object(index.tz),
            "element_tz": _zone_object(index[0].tzinfo),
            "same_object": index.tz is index[0].tzinfo,
        }

    with dtu_target._context(ctx):
        return run()


_ZONE_KINDS: dict[str, Any] = {
    "none": None,
    "string berlin": "Europe/Berlin",
    "string utc": "UTC",
    "zoneinfo berlin": BERLIN,
    "zoneinfo utc": UTC_ZI,
    "timezone utc": _fixed(0),
    "timezone plus one": _fixed(3600),
    "timezone named": {"type": "timezone", "offset_us": 3_600_000_000, "name": "CET"},
    "pendulum berlin": _PENDULUM_BERLIN,
    "pendulum utc": {"type": "Timezone", "key": "UTC"},
    "pendulum fixed": {"type": "FixedTimezone", "offset": 3600, "name": None},
    "pendulum fixed zero": {"type": "FixedTimezone", "offset": 0, "name": None},
}


def _zone_case() -> Case:
    case = dtu_target._case(
        "pandasindex/zone_objects",
        zone_objects,
        "the zone object of an index and of its elements, by the kind of zone passed in",
    )
    # 00:00, 01:30 and 03:00 of the day Berlin moves its clock forward.
    points = _hourly_utc("2024-03-31 00:00", 3, 5400, "us")
    naive = _dti(points, "us")
    utc = _dti(points, "us", UTC_ZI)
    for name, kind in _ZONE_KINDS.items():
        tz = kind if kind is None or isinstance(kind, str) else _zone(kind)
        for how, values in (("tz_localize", naive), ("tz_convert", utc), ("series", naive)):
            if how == "tz_convert" and kind is None:
                values = utc
            case.call(f"zone_objects {how} {name}", CTX, how=how, tz=tz, values=values)
        case.call(f"zone_objects date_range {name}", CTX, how="date_range", tz=tz, values=None)
        if isinstance(kind, str):
            continue
        cls = (
            "pendulum"
            if kind is not None and kind["type"] in ("Timezone", "FixedTimezone")
            else "stdlib"
        )
        datetimes = [
            dtu_target_dt(text, kind, cls) for text in ("2024-03-31 01:30", "2024-03-31 03:30")
        ]
        for how in ("to_datetime", "to_datetime utc"):
            case.call(f"zone_objects {how} {name}", CTX, how=how, tz=None, values=datetimes)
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
            _date_range_case(),
            _to_datetime_case(),
            _guess_case(),
            _zone_case(),
            _construct_case(),
        ]
