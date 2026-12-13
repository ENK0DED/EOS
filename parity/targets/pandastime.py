"""Golden cases of the pandas date and time scalars as EOS uses them.

``Timestamp``, ``Timedelta``, the offsets of fixed length, ``Day`` and
``DateOffset(days=n)``, ``to_offset``, and their arithmetic (pandas 3.1.1).

The codec does not carry date-times, so every case calls a wrapper of this module that
takes descriptors (plain dicts, see ``decode``) and returns one (see ``encode``). The
descriptors of ``datetime``, ``date`` and zones are those of the ``datetimeutil`` target;
this module adds ``Timestamp``, ``Timedelta``, ``NaT`` and offsets:

- ``{"kind": "Timestamp", "input": ..., "kwargs": {...}, "as_unit": "s"}``: the value of
  ``pd.Timestamp(input, **kwargs)``, then ``as_unit`` where given;
- ``{"kind": "Timedelta", "input": ..., "unit": ..., "kwargs": {...}}``;
- ``{"kind": "RawTimestamp", "value": v, "unit": "s", "tz": ...}``: the value of
  ``Timestamp._from_value_and_reso`` (any int64 in any unit), and ``RawTimedelta``;
- ``{"kind": "AttributeError", "message": ...}``: an attribute that ``NaT`` lacks;
- ``{"kind": "NaT"}``, and ``{"kind": "bigint", "text": "..."}`` for an int beyond 64 bits;
- ``{"kind": "offset", "freq": "15min"}`` (``to_offset``),
  ``{"kind": "Day", "n": n}`` (``Day(n)``, for counts ``to_offset`` refuses) and
  ``{"kind": "DateOffset", "n": 1, "days": 2}``.

A result ``Timestamp`` is recorded with its value, unit, zone, fold, fields and text
forms, each attribute that raises as the exception it raises; a ``Timedelta`` likewise.

Every call gets the context of the ``datetimeutil`` target (frozen clock, bundled zone
data, ``TZ=UTC``). pandas reads its clock through the C type ``datetime.datetime``,
which the recorder cannot patch: ``timestamp_now`` records the body of
``Timestamp.now`` (``Timestamp(datetime.now(tz))``) with the frozen clock, and strings
that read the clock (``"now"``, ``"today"``, times without a date) have no cases.
"""

import datetime
import importlib.metadata
import math
import zoneinfo
from typing import Any, Callable

import numpy as np
import pandas as pd
from dateutil import tz as dateutil_tz  # type: ignore[import-untyped]
from pandas._libs.tslibs import fields  # type: ignore[attr-defined]
from pandas._libs.tslibs.timezones import maybe_get_tz  # type: ignore[import-not-found]
from pandas.tseries.frequencies import to_offset as pd_to_offset

from parity.case import Case
from parity.targets import datetimeutil as dtu_target

VERSIONS = {"pandas": "3.1.1", "numpy": "2.4.6", "tzdata": "2026.3"}

SEED = 20261212


# ---------------------------------------------------------------- descriptors


# `NPY_DATETIMEUNIT` of the resolutions pandas supports.
_NPY_RESO = {"s": 7, "ms": 8, "us": 9, "ns": 10}


def decode(desc: Any) -> Any:
    """Build the Python value of an input descriptor."""
    if isinstance(desc, list):
        return [decode(item) for item in desc]
    if isinstance(desc, dict) and "kind" not in desc:
        return {key: decode(value) for key, value in desc.items()}
    if not isinstance(desc, dict):
        return desc
    kind = desc["kind"]
    if kind == "Timestamp":
        ts = pd.Timestamp(decode(desc["input"]), **decode(desc.get("kwargs", {})))
        if "as_unit" in desc:
            ts = ts.as_unit(desc["as_unit"])
        return ts
    if kind == "Timedelta":
        kwargs = decode(desc.get("kwargs", {}))
        if "input" in desc:
            return pd.Timedelta(decode(desc["input"]), unit=desc.get("unit"), **kwargs)
        return pd.Timedelta(unit=desc.get("unit"), **kwargs)
    if kind == "RawTimestamp":
        zone = decode(desc.get("tz"))
        if isinstance(zone, str):
            zone = maybe_get_tz(zone)
        return pd.Timestamp._from_value_and_reso(  # type: ignore[attr-defined]
            desc["value"], _NPY_RESO[desc["unit"]], zone
        )
    if kind == "RawTimedelta":
        return pd.Timedelta._from_value_and_reso(  # type: ignore[attr-defined]
            desc["value"], _NPY_RESO[desc["unit"]]
        )
    if kind == "NaT":
        return pd.NaT
    if kind == "bigint":
        return int(desc["text"])
    if kind == "offset":
        return pd_to_offset(desc["freq"])
    if kind == "Day":
        return pd.offsets.Day(desc["n"])
    if kind == "DateOffset":
        return pd.DateOffset(n=desc.get("n", 1), days=desc["days"])
    return dtu_target.decode(desc)


def _encode_tz(tz: Any) -> Any:
    if isinstance(tz, dateutil_tz.tzoffset):
        offset = tz.utcoffset(None)
        return {
            "type": "tzoffset",
            "name": tz.tzname(None),
            "offset": int(offset.total_seconds()),
        }
    node = dtu_target._encode_tz(tz)
    if isinstance(tz, datetime.timezone) and node is not None:
        node["utc_singleton"] = tz is datetime.timezone.utc
    return node


def _raised(error: BaseException) -> dict[str, Any]:
    node: dict[str, Any] = {"type": type(error).__name__, "message": str(error)}
    if error.__cause__ is not None:
        node["cause"] = _raised(error.__cause__)
    return node


def _safe(function: Callable[[], Any]) -> Any:
    """The value of ``function()``, or ``{"raises": ...}`` with the exception chain."""
    try:
        return encode(function())
    except Exception as error:  # noqa: BLE001 - every exception is a result here
        return {"raises": _raised(error)}


def _encode_timestamp(ts: pd.Timestamp) -> dict[str, Any]:
    return {
        "kind": "Timestamp",
        "value": int(ts._value),  # type: ignore[attr-defined]
        "unit": ts.unit,
        "tz": _encode_tz(ts.tzinfo),
        "fold": ts.fold,
        "fields": [
            ts.year,
            ts.month,
            ts.day,
            ts.hour,
            ts.minute,
            ts.second,
            ts.microsecond,
            ts.nanosecond,
        ],
        "weekday": ts.weekday(),
        "repr": _safe(lambda: repr(ts)),
        "str": _safe(lambda: str(ts)),
        "isoformat": _safe(ts.isoformat),
        "timestamp": _safe(ts.timestamp),
        "utcoffset": _safe(ts.utcoffset),
    }


def _encode_timedelta(td: pd.Timedelta) -> dict[str, Any]:
    c = td.components
    return {
        "kind": "Timedelta",
        "value": int(td._value),  # type: ignore[attr-defined]
        "unit": td.unit,
        "components": [
            c.days,
            c.hours,
            c.minutes,
            c.seconds,
            c.milliseconds,
            c.microseconds,
            c.nanoseconds,
        ],
        "days": td.days,
        "seconds": td.seconds,
        "microseconds": td.microseconds,
        "nanoseconds": td.nanoseconds,
        "repr": repr(td),
        "str": str(td),
        "isoformat": td.isoformat(),
        "total_seconds": td.total_seconds(),
        "ns": _safe(lambda: td.value),
    }


def _encode_offset(offset: Any) -> dict[str, Any]:
    return {
        "kind": "offset",
        "class": type(offset).__name__,
        "n": offset.n,
        "repr": repr(offset),
        "freqstr": offset.freqstr,
        "nanos": _safe(lambda: offset.nanos),
    }


def encode(value: Any) -> Any:
    """Return the descriptor of a result."""
    if value is pd.NaT:
        return {"kind": "NaT"}
    if isinstance(value, pd.Timestamp):
        return _encode_timestamp(value)
    if isinstance(value, pd.Timedelta):
        return _encode_timedelta(value)
    if isinstance(value, pd.DateOffset) or hasattr(value, "rule_code"):
        return _encode_offset(value)
    if isinstance(value, (np.integer, np.floating, np.bool_)):
        return value.item()
    if isinstance(value, int) and not isinstance(value, bool) and not -(2**63) <= value < 2**63:
        return {"kind": "bigint", "text": str(value)}
    if isinstance(value, datetime.tzinfo):
        return {"kind": "zone", "tz": _encode_tz(value)}
    if isinstance(value, _Missing):
        return {"kind": "AttributeError", "message": value.message}
    if isinstance(value, datetime.datetime):
        node = dtu_target.encode(value)
        node["tz"] = _encode_tz(value.tzinfo)
        return node
    return dtu_target.encode(value)


# ---------------------------------------------------------------- wrappers


def _call(ctx: dict[str, Any], function: Callable[[], Any]) -> Any:
    with dtu_target._context(ctx):
        return encode(function())


def timestamp(ctx: dict[str, Any], ts_input: Any, kwargs: dict[str, Any]) -> Any:
    """``pd.Timestamp(ts_input, **kwargs)``."""
    return _call(ctx, lambda: pd.Timestamp(decode(ts_input), **decode(kwargs)))


def timestamp_now(ctx: dict[str, Any], tz: Any) -> Any:
    """``Timestamp.now(tz)``: its body ``Timestamp(datetime.now(tz))``, frozen clock."""

    def run() -> Any:
        zone = decode(tz)
        if isinstance(zone, str):
            zone = maybe_get_tz(zone)
        return pd.Timestamp(dtu_target._FrozenDatetime.now(zone))

    return _call(ctx, run)


class _Missing:
    """An attribute that ``NaT`` lacks: ``AttributeError``, with its message."""

    def __init__(self, message: str) -> None:
        self.message = message


def _attribute(value: Any, name: str) -> Any:
    """``getattr(value, name)``; for ``NaT`` a missing attribute is a ``_Missing``.

    ``getattr`` raises in this file, where an ``AttributeError`` counts as a mistake of
    the target (``parity.case.TARGET_MISTAKES``), so the outcome is recorded as a result.
    """
    if value is pd.NaT and not hasattr(value, name):
        try:
            getattr(value, name)
        except AttributeError as error:
            return _Missing(str(error))
    return getattr(value, name)


def timestamp_method(ctx: dict[str, Any], ts: Any, method: str, args: list[Any]) -> Any:
    """``ts.<method>(*args)`` (a dict as the last argument: keyword arguments)."""

    def run() -> Any:
        value = decode(ts)
        arguments = decode(args)
        kwargs: dict[str, Any] = {}
        if arguments and isinstance(arguments[-1], dict):
            kwargs = arguments.pop()
        attribute = _attribute(value, method)
        if isinstance(attribute, _Missing):
            return attribute
        return attribute(*arguments, **kwargs) if callable(attribute) else attribute

    return _call(ctx, run)


def timedelta(ctx: dict[str, Any], td_input: Any, unit: Any, kwargs: dict[str, Any]) -> Any:
    """``pd.Timedelta(td_input, unit=unit, **kwargs)`` (no input: keywords only)."""

    def run() -> Any:
        if isinstance(td_input, dict) and td_input.get("kind") == "no_input":
            return pd.Timedelta(unit=unit, **decode(kwargs))
        return pd.Timedelta(decode(td_input), unit=unit, **decode(kwargs))

    return _call(ctx, run)


def timedelta_method(ctx: dict[str, Any], td: Any, method: str, args: list[Any]) -> Any:
    """``td.<method>(*args)`` (a dict as the last argument: keyword arguments).

    A property ``td.<method>`` is read without them.
    """

    def run() -> Any:
        arguments = decode(args)
        kwargs: dict[str, Any] = {}
        if arguments and isinstance(arguments[-1], dict):
            kwargs = arguments.pop()
        attribute = _attribute(decode(td), method)
        if isinstance(attribute, _Missing):
            return attribute
        return attribute(*arguments, **kwargs) if callable(attribute) else attribute

    return _call(ctx, run)


def to_offset(ctx: dict[str, Any], freq: Any) -> Any:
    """``pandas.tseries.frequencies.to_offset(freq)``."""
    return _call(ctx, lambda: pd_to_offset(decode(freq)))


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
    "hash_eq": lambda a, b: hash(a) == hash(b),
}


def binary(ctx: dict[str, Any], left: Any, op: str, right: Any) -> Any:
    """``left <op> right``; ``hash_eq`` is ``hash(left) == hash(right)``."""
    return _call(ctx, lambda: _BINARY[op](decode(left), decode(right)))


_ROUND_MODES = {"floor": "MINUS_INFTY", "ceil": "PLUS_INFTY", "round": "NEAREST_HALF_EVEN"}


def round_nsint64(ctx: dict[str, Any], value: int, mode: str, unit: int) -> Any:
    """``fields.round_nsint64(np.array([value]), mode, unit)[0]``."""

    def run() -> Any:
        modes = fields.RoundTo
        result = fields.round_nsint64(
            np.array([value], dtype="i8"), getattr(modes, _ROUND_MODES[mode]), unit
        )
        return int(result[0])

    return _call(ctx, run)


def _value_and_unit(value: Any) -> Any:
    """``[_value, unit]`` of a timestamp or timedelta, ``None`` for ``NaT``."""
    if value is pd.NaT:
        return None
    return [value._value, value.unit]


_SWEEP: dict[str, Callable[[Any, str, Any], Any]] = {
    "timestamp_float": lambda v, unit, _: _value_and_unit(pd.Timestamp(v, unit=unit)),
    "timedelta_float": lambda v, unit, _: _value_and_unit(pd.Timedelta(v, unit=unit)),  # type: ignore[arg-type]
    "timestamp": lambda v, unit, _: decode(_raw_ts(v, unit)).timestamp(),
    "total_seconds": lambda v, unit, _: decode(_raw_td(v, unit)).total_seconds(),
    "td_mul": lambda v, _, td: _value_and_unit(td * v),
    "td_div": lambda v, _, td: _value_and_unit(td / v),
}


def sweep(ctx: dict[str, Any], operation: str, unit: str, values: Any, other: Any) -> Any:
    """Apply ``operation`` to each element of ``values``.

    Each element gives its result, or the exception it raises as ``{"type": ...,
    "message": ...}``.
    """

    def run() -> Any:
        td = decode(other)
        out: list[Any] = []
        for value in values.tolist():
            try:
                out.append(_SWEEP[operation](value, unit, td))
            except (ValueError, OverflowError, TypeError, ZeroDivisionError) as error:
                out.append({"type": type(error).__name__, "message": str(error)})
        return out

    with dtu_target._context(ctx):
        return run()


_UNARY: dict[str, Callable[[Any], Any]] = {
    "neg": lambda a: -a,
    "abs": lambda a: abs(a),
}


def unary(ctx: dict[str, Any], value: Any, op: str) -> Any:
    """``-value`` or ``abs(value)``."""
    return _call(ctx, lambda: _UNARY[op](decode(value)))


# ---------------------------------------------------------------- inputs


def _ts(value: Any, as_unit: str | None = None, **kwargs: Any) -> dict[str, Any]:
    node: dict[str, Any] = {"kind": "Timestamp", "input": value, "kwargs": kwargs}
    if as_unit is not None:
        node["as_unit"] = as_unit
    return node


def _td(value: Any = None, unit: str | None = None, **kwargs: Any) -> dict[str, Any]:
    node: dict[str, Any] = {"kind": "Timedelta", "kwargs": kwargs}
    if value is not None:
        node["input"] = value
    if unit is not None:
        node["unit"] = unit
    return node


def _dt(*fields: int, tz: Any = None, fold: int = 0, cls: str = "stdlib") -> dict[str, Any]:
    return {"kind": "datetime", "class": cls, "fields": list(fields), "fold": fold, "tz": tz}


def _zi(key: str) -> dict[str, Any]:
    return {"type": "ZoneInfo", "key": key}


def _fixed(seconds: int) -> dict[str, Any]:
    return {"type": "timezone", "offset_us": seconds * 1_000_000, "name": None}


NAT = {"kind": "NaT"}
CTX = dtu_target._ctx()

ISO_STRINGS = [
    "2024-01-01",
    "2024-06-15T10:20:30",
    "2024-06-15 10:20:30.5",
    "2024-06-15T10:20:30.123",
    "2024-06-15T10:20:30.1234",
    "2024-06-15T10:20:30.123456",
    "2024-06-15T10:20:30.1234567",
    "2024-06-15T10:20:30.123456789",
    "2024-06-15T10:20:30.1234567891",
    "2024-06-15T10:20:30.123456789123",
    "2024-06-15T10:20:30.123456789123456",
    "2024-06-15T10:20:30.123456789123456789",
    "2024-06-15T10:20:30Z",
    "2024-06-15T10:20:30.5Z",
    "2024-06-15T10:20:30+01:00",
    "2024-06-15T10:20:30-05:30",
    "2024-06-15T10:20:30+0100",
    "2024-06-15T10:20:30+01",
    "2024-06-15T10:20:30+1",
    "2024-06-15T10:20:30 +01:00",
    "2024-06-15T10:20:30+00:00",
    "2024-06-15T10:20:30-00:00",
    "2024-06-15T10:20:30+23:59",
    "2024-06-15T10:20:30+24:00",
    "2024-06-15T10:20:30+01:60",
    "2024-06-15T10",
    "2024-06-15T10:20",
    "2024-06-15T1",
    "2024-06-15 10:20Z",
    "2024-06-15T10Z",
    "20240615",
    "20240615T102030",
    "2024061510",
    "2024-06",
    "2024",
    "202406",
    "2024/06/15",
    "2024.06.15",
    "2024 06 15",
    "2024\\06\\15",
    "2024-6-5",
    "2024-06-15T",
    "  2024-06-15  ",
    "2024-06-15T10:20:30   ",
    "-2024-06-15",
    "-0001-01-01",
    "0001-01-01",
    "9999-12-31T23:59:59.999999",
    "1677-09-21T00:12:43.145224193",
    "1677-09-21T00:12:43.145224192",
    "2262-04-11T23:47:16.854775807",
    "2262-04-11T23:47:16.854775808",
    "1677-09-21",
    "2263-01-01",
    "2263-01-01T00:00:00.000000001",
    "10000-01-01",
    "20000-01-01",
    "294277-01-01",
    "-290308-12-21T19:59:05.224193",
    "-290308-12-21T19:59:05.224192",
    "294247-01-10T04:00:54.775807",
    "294247-01-10T04:00:54.775808",
    "294247-01-10T04:00:54.775807-01:00",
    "-290308-12-21T19:59:05.224193+01:00",
    "2024-02-29",
    "2023-02-29",
    "2024-13-01",
    "2024-00-10",
    "2024-04-31",
    "2024-06-15T24:00",
    "2024-06-15T23:60",
    "2024-06-15T23:59:60",
    "NaT",
    "nat",
    "NaN",
    "nan",
    "NAT",
    "",
]

FALLBACK_STRINGS = [
    "06/15/2024",
    "15/06/2024",
    "6/15/2024",
    "06/5/2024",
    "6/5/2024",
    "06/2024",
    "13/13/2024",
    "02/30/2024",
    "06.15.2024",
    "Jun 15 2024",
    "15 June 2024 10:20",
    "June 2024",
    "JUN 2024",
    "Jun-2024",
    "2024-Jun-15",
    "Saturday, June 15, 2024",
    "2024-06-15T10:20:30 UTC",
    "2024-06-15 10:20:30 GMT",
    "2024-06-15 10:20:30 EST",
    "2024-06-15 10:20:30 +0530",
    "2024-06-15 10:20:30.123456789 +01:00 junk",
    "2024-06-15T10:20:30.5000 PM",
    "1Q2024",
    "2024Q1",
    "2024-Q3",
    "Q3-2024",
    "4Q24",
    "24Q4",
    "2024Q5",
    "1e3",
    "999",
    "12",
    "a",
    "M",
    "abc",
    "not a date",
    "- 2024",
    "-06-15",
    "June 15 20000",
    "15 June 2024 10:20:30.123456789",
    # Microseconds that are a multiple of 1000: pandas rereads the fraction for nanoseconds.
    "15 June 2024 10:20:30.123000789",
    "15 June 2024 10:20:30.000000001",
    "15 June 2024 10:20:30.120000000",
    "15 June 2024 10:20:30.1230007891",
    "15 June 2024 10:20:30.12300078",
    "15 June 2024 10:20:30.1234567",
    "15 June 2024 10:20:30.1200",
    "15 June 2024 10:20:30.120000",
    "Monday",
]

ZONES = ["Europe/Berlin", "UTC", "Australia/Lord_Howe", "America/New_York", "Asia/Kolkata"]


def _timestamp_case() -> Case:
    case = dtu_target._case(
        "pandastime/timestamp",
        timestamp,
        "pd.Timestamp from strings (ISO 8601 and the dateutil fallback), numbers with "
        "units, datetimes and dates, with tz, fold and nanosecond.",
    )
    for s in ISO_STRINGS + FALLBACK_STRINGS:
        case.call(f"str {s!r}", CTX, s, {})
    # Quarters measured in UTF-8 bytes after the first check of the length in
    # characters, and NUL, which `strchr` takes for a delimiter.
    for s in [
        "202\uff14Q2",
        "2021Q\u00e9",
        "2021\u00e9Q",
        "\u00e9Q24",
        "1Q\u00e9\u00e9",
        "1Q-\u00e924",
        "24Q\u00e9",
        "\u00e92Q4",
        "\uff12Q24",
        "2Q\uff124",
        "13/9\x002020",
        "9\x0013\x002020",
        "13\x009\x002020",
        "1\x002\x002020",
        "12\x002020",
        "12/2020\x00",
        "\x00",
        "2020\x00",
    ]:
        case.call(f"str bytes {s!r}", CTX, s, {})
    for s in [
        "2024-06-15T10:20:30",
        "2024-10-27T02:30:00",
        "2024-03-31T02:30:00",
        "2024-06-15T10:20:30+01:00",
        "2024-06-15T10:20:30Z",
        "2024-06-15",
    ]:
        for zone in ZONES + ["+01:00", "UTC+05:30", "utc"]:
            case.call(f"str {s!r} tz {zone}", CTX, s, {"tz": zone})
    case.call("str tz None aware", CTX, "2024-06-15T10:20:30Z", {"tz": None})
    case.call("str tz int", CTX, "2024-06-15T10:20:30", {"tz": 3600})
    case.call("str nanosecond", CTX, "2024-06-15", {"nanosecond": 5})
    case.call("str fold", CTX, "2024-06-15", {"fold": 1})
    units = [None, "ns", "us", "ms", "s", "m", "h", "D", "W", "M", "Y"]
    ints = [
        0,
        1,
        -1,
        1_718_446_830,
        1_718_446_830_123,
        1_718_446_830_123_456,
        1_718_446_830_123_456_789,
        2**63 - 1,
        -(2**63) + 1,
        -(2**63),
        10**15,
        106751,
        106752,
        54,
        2**31,
    ]
    for unit in units:
        for value in ints:
            kwargs = {} if unit is None else {"unit": unit}
            case.call(f"int {value} unit {unit}", CTX, value, kwargs)
    floats = [
        0.0,
        1.5,
        -1.5,
        1718446830.123456,
        1718446830.5,
        0.1,
        1e18,
        9.3e18,
        -9.3e18,
        float("inf"),
        float("-inf"),
        float("nan"),
        2.0,
        1e-10,
        106751.5,
        1718446830123.4567,
    ]
    for unit in units:
        for f in floats:
            kwargs = {} if unit is None else {"unit": unit}
            case.call(f"float {f} unit {unit}", CTX, f, kwargs)
    case.call("int tz", CTX, 1_718_446_830, {"unit": "s", "tz": "Europe/Berlin"})
    case.call("int unit x", CTX, 5, {"unit": "x"})
    datetimes = [
        _dt(2024, 6, 15, 10, 20, 30, 123456),
        _dt(2024, 6, 15, 10, 20, 30, 123456, tz=_zi("Europe/Berlin")),
        _dt(2024, 10, 27, 2, 30, tz=_zi("Europe/Berlin")),
        _dt(2024, 10, 27, 2, 30, tz=_zi("Europe/Berlin"), fold=1),
        _dt(2024, 3, 31, 2, 30, tz=_zi("Europe/Berlin")),
        _dt(2024, 6, 15, 10, tz=_fixed(3600)),
        _dt(2024, 6, 15, 10, tz=_fixed(0)),
        _dt(2024, 6, 15, 10, tz={"type": "Timezone", "key": "Europe/Berlin"}, cls="pendulum"),
        _dt(1, 1, 1),
        _dt(9999, 12, 31, 23, 59, 59, 999999),
        _dt(1, 1, 1, tz=_fixed(3600)),
        _dt(9999, 12, 31, 23, tz=_fixed(-3600)),
        _dt(2024, 10, 27, 2, 30, fold=1),
    ]
    for i, d in enumerate(datetimes):
        case.call(f"datetime {i}", CTX, d, {})
        for tz_name in ["Europe/Berlin", "UTC", None]:
            case.call(f"datetime {i} tz {tz_name}", CTX, d, {"tz": tz_name})
        case.call(f"datetime {i} nanosecond", CTX, d, {"nanosecond": 7})
        case.call(f"datetime {i} fold 1", CTX, d, {"fold": 1})
        case.call(f"datetime {i} fold 2", CTX, d, {"fold": 2})
    for d in [
        {"kind": "date", "class": "stdlib", "fields": [2024, 6, 15]},
        {"kind": "date", "class": "stdlib", "fields": [1, 1, 1]},
    ]:
        case.call(f"date {d['fields']}", CTX, d, {})
        case.call(f"date {d['fields']} tz", CTX, d, {"tz": "Europe/Berlin"})
    case.call("None", CTX, None, {})
    case.call("NaT", CTX, NAT, {})
    case.call("Timestamp", CTX, _ts("2024-06-15T10:20:30.123456789"), {})
    case.call("Timestamp tz aware", CTX, _ts("2024-06-15T10:20:30Z"), {"tz": "UTC"})
    case.call("nanosecond 1000", CTX, _dt(2024, 6, 15), {"nanosecond": 1000})
    return case


def _now_case() -> Case:
    case = dtu_target._case(
        "pandastime/timestamp_now",
        timestamp_now,
        "Timestamp.now(tz): its body Timestamp(datetime.now(tz)) with the frozen clock.",
    )
    for zone in [
        None,
        "UTC",
        "Europe/Berlin",
        "+01:00",
        {"kind": "zone", "tz": _zi("Asia/Tokyo")},
        {"kind": "zone", "tz": _fixed(-7200)},
    ]:
        case.call(f"tz {zone}", CTX, zone)
    for now in [0, -1, 1_729_990_800_000_000, 1_729_987_200_000_000, 253_402_300_799_999_999]:
        case.call(f"now {now}", dtu_target._ctx(now=now), "Europe/Berlin")
    return case


BASE_TIMESTAMPS = [
    _ts("2024-06-15T10:20:30.123456789"),
    _ts("2024-06-15T10:20:30.123456"),
    _ts("2024-06-15T10:20:30"),
    _ts("2024-06-15T10:20:30", as_unit="s"),
    _ts("2024-06-15T10:20:30.5", as_unit="ms"),
    _ts("2024-06-15T10:20:30.123456789", tz="Europe/Berlin"),
    _ts("2024-10-27T00:30:00Z", tz="Europe/Berlin"),
    _ts("2024-10-27T01:30:00Z", tz="Europe/Berlin"),
    _ts("2024-03-31T00:30:00Z", tz="Europe/Berlin"),
    _ts("2024-04-07T01:45:00+11:00", tz="Australia/Lord_Howe"),
    _ts("2024-10-06T02:15:00+10:30", tz="Australia/Lord_Howe"),
    _ts("2024-06-15T10:20:30+01:00"),
    _ts("2024-06-15T10:20:30Z"),
    _ts("1677-09-21T00:12:43.145224193"),
    _ts("2262-04-11T23:47:16.854775807"),
    _ts("-290308-12-21T19:59:05.224193"),
    _ts("294247-01-10T04:00:54.775807"),
    _ts("0001-01-01"),
    _ts("9999-12-31T23:59:59.999999"),
    _ts("1970-01-01"),
    _ts("1969-12-31T23:59:59.999999999"),
    _ts("2024-02-29T12:00:00", tz="America/New_York"),
    _ts("10000-06-15T10:20:30"),
    _ts("0100-06-15T10:20:30", tz="UTC"),
    _ts("2024-06-15T10:20:30", tz="Asia/Kolkata"),
]


# numpy's datetime metadata as `as_unit` passes it to `np.dtype(f"M8[{unit}]")`: the
# multiplier, the divisor, the units pandas refuses and the texts of bad metadata. A zero
# divisor ("s/0") kills the interpreter with SIGFPE and has no case.
AS_UNITS = [
    *("Y", "M", "W", "D", "h", "m", "s", "ms", "us", "ns", "ps", "fs", "as", "generic"),
    *("", "3s", "0s", "-0s", "+1s", "01s", "-1s", "2147483647s", "2147483648s"),
    *("12345678901234567890s", " 3s", "\t3s", "\n3s", "\x0b3s", "1 s", " s", "s "),
    *("\u03bcs", "\u00b5s", "S", "B", "xyz", "hh", "Ms", "+s", "0x3s", "3e2s", "2.5s"),
    *("\uff11s", "[s]", "s]", "1", "3", "10", "s,", "s\x00", "\x00", "3s\x00x"),
    *("s/2", "s/1000", "s/3", "s/7", "s/-2", "s/+2", "s/+0002", "s/ 2", "s/2 ", "3s/2"),
    *("s/4294967298", "s/-0x", "s/", "/2", "s//2", "s/2/3", "s/a", "ns/1", "ns/2"),
    *("ns/1000", "us/1000", "ms/1000", "\u03bcs/2", "\u03bcs/1000", "ps/2", "fs/2"),
    *("fs/1000", "as/2", "D/24", "D/86400", "D/7", "D/1000", "2D/3", "h/60", "h/7"),
    *("h/3600", "h/7200", "m/7", "m/3600", "W/5", "W/7", "W/3", "W/11", "W/168"),
    *("W/10080", "M/2", "M/30", "Y/5", "Y/12", "Y/13", "Y/365", "Y/366", "generic/2"),
    "3generic",
    # `m/1000` is milliseconds (the second entry of the minute's multiples table).
    "m/1000",
    # A comma outside the brackets sends numpy's dtype string through `_commastring`
    # first. A unit that makes a whole compound dtype ("s],M8[ms") crashes pandas
    # (segfault), so it is not recorded.
    *("s],", "s/1],", "],", "s],i8", "s] , ", "s],M8[ms],", "s],M8[ms] ", "s],?"),
    *("s],[s]", "s], ,", "s]\u3000,", "s]\x1c,"),
    # numpy converts the items of a list in order and raises for the first it refuses.
    *("s],M8[xyz", "s],bogus[ms", "s],<>M8[ms", "s],|<M8[ms", "s],int0,M8[ms"),
    *("s],<int0,M8[ms", "s],a,M8[xyz", "s],a5,M8[xyz", "s],U536870912,M8[ms"),
    *("s],U536870911,M8[xyz", "s],f10,M8[ms", "s],f16,M8[xyz", "s],i08,M8[xyz"),
    *("s],i8x,M8[ms", "s],M8abc,M8[ms", "s],O4,M8[xyz", "s],Mx,M8[ms", "s],?1,M8[ms"),
    *("s],float64,M8[xyz", "s],datetime64[xyz", "s],timedelta64,M8[xyz", "s],e,M8[xyz"),
    *("s],S2147483648,M8[ms", "s],M,M8[xyz", "s],x,M8[ms", "s],M8[ms]  ,M8[xyz"),
]


# Years outside 1..9999 with zones that call `Timestamp.toordinal` (ZoneInfo and
# pendulum's Timezone) and zones of a fixed offset, which do not.
ORDINAL_ZONES: list[Any] = [
    "Europe/Berlin",
    "UTC",
    "+01:00",
    {"kind": "zone", "tz": _zi("UTC")},
    {"kind": "zone", "tz": _zi("Europe/Berlin")},
    {"kind": "zone", "tz": {"type": "Timezone", "key": "Europe/Berlin"}},
    {"kind": "zone", "tz": {"type": "Timezone", "key": "UTC"}},
    {"kind": "zone", "tz": {"type": "FixedTimezone", "offset": 3600}},
    {"kind": "zone", "tz": _fixed(-5400)},
]
ORDINAL_STAMPS = [
    _ts("0000-01-01"),
    _ts("0000-12-31T23:30:00"),
    _ts("-0001-06-15T12:00:00"),
    _ts(253402300800, unit="s"),
    _ts(253402297200, unit="s"),
    _ts("0001-01-01T00:30:00"),
    _ts("9999-12-31T23:30:00"),
]


# Seconds of pendulum `FixedTimezone`s: a day less a second, a day, the largest and the
# smallest offset whose nanoseconds fit int64, one beyond each.
HUGE_OFFSETS = [86399, 86400, 9223372036, 9223372037, -9223372036, -9223372037]


def _raw_ts(value: int, unit: str, tz: Any = None) -> dict[str, Any]:
    return {"kind": "RawTimestamp", "value": value, "unit": unit, "tz": tz}


def _raw_td(value: int, unit: str) -> dict[str, Any]:
    return {"kind": "RawTimedelta", "value": value, "unit": unit}


# The extreme values of every resolution: years far beyond a C int, which `datetime`
# refuses with an OverflowError rather than a ValueError.
RAW_TIMESTAMPS = [
    _raw_ts(value, unit, tz)
    for value in (2**63 - 1, -(2**63) + 1, 2**62, -(2**62), 2**40)
    for unit in ("s", "ms", "us")
    for tz in (None, "UTC", "+01:00", {"kind": "zone", "tz": _zi("Europe/Berlin")})
]


# The attributes of NaT beyond the ported methods (numpy results and deprecated names left out).
NAT_ATTRIBUTES = [
    "value",
    "tz",
    "tzinfo",
    "fold",
    "unit",
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "microsecond",
    "nanosecond",
    "quarter",
    "week",
    "day_of_year",
    "day_of_week",
    "days_in_month",
    "days",
    "seconds",
    "microseconds",
    "nanoseconds",
    "isoweekday",
    "month_name",
    "day_name",
    "total_seconds",
    "is_leap_year",
    "is_month_start",
    "is_month_end",
    "is_quarter_start",
    "is_quarter_end",
    "is_year_start",
    "is_year_end",
    "to_pydatetime",
    "now",
    "today",
    "replace",
    "isocalendar",
    "time",
    "timetz",
    "timetuple",
    "utctimetuple",
    "toordinal",
    "ctime",
    "astimezone",
    "freqstr",
    "components",
    "to_pytimedelta",
    "normalize",
    "day_of_month",
    "millisecond",
    # Class attributes of `datetime` that `NaTType` inherits.
    "min",
    "max",
]


def _method_case() -> Case:
    case = dtu_target._case(
        "pandastime/timestamp_method",
        timestamp_method,
        "Timestamp methods: tz_convert, tz_localize, floor/ceil/round, normalize, as_unit, "
        "strftime, to_pydatetime, date, timestamp, isoformat, the fields.",
    )
    freqs = [
        "1h",
        "15min",
        "5min",
        "30s",
        "1s",
        "D",
        "2D",
        "ms",
        "us",
        "ns",
        "3h",
        "7min",
        "1min",
        "13s",
        "0h",
        "1.5h",
        "h-x",
        "48h",
        "1D",
        "-3ns",
        "-3s",
        "-2h",
        "-7min",
    ]
    methods: list[tuple[str, list[Any]]] = [
        ("tz_convert", ["UTC"]),
        ("tz_convert", ["Europe/Berlin"]),
        ("tz_convert", ["Australia/Lord_Howe"]),
        ("tz_convert", ["Asia/Tokyo"]),
        ("tz_convert", ["+05:00"]),
        ("tz_convert", [None]),
        ("tz_localize", ["UTC"]),
        ("tz_localize", ["Europe/Berlin"]),
        ("tz_localize", ["Australia/Lord_Howe"]),
        ("tz_localize", [None]),
        ("tz_localize", ["Asia/Tokyo"]),
        ("tz_localize", ["Europe/Berlin", {"ambiguous": True}]),
        ("tz_localize", ["Europe/Berlin", {"ambiguous": False}]),
        ("tz_localize", ["Europe/Berlin", {"ambiguous": "NaT"}]),
        ("tz_localize", ["Europe/Berlin", {"ambiguous": "infer"}]),
        ("tz_localize", ["Europe/Berlin", {"nonexistent": "shift_forward"}]),
        ("tz_localize", ["Europe/Berlin", {"nonexistent": "shift_backward"}]),
        ("tz_localize", ["Europe/Berlin", {"nonexistent": "NaT"}]),
        ("tz_localize", ["Europe/Berlin", {"nonexistent": "bad"}]),
        ("tz_localize", ["Europe/Berlin", {"nonexistent": ["NaT"]}]),
        ("normalize", []),
        ("as_unit", ["s"]),
        ("as_unit", ["ms"]),
        ("as_unit", ["us"]),
        ("as_unit", ["ns"]),
        ("as_unit", ["D"]),
        ("as_unit", ["xyz"]),
        ("as_unit", ["s", False]),
        ("strftime", ["%Y-%m-%d %H:%M:%S.%f %z %Z"]),
        ("strftime", ["%a %b %j %U %w %%"]),
        ("strftime", ["%Y"]),
        ("isoformat", []),
        ("isoformat", [" "]),
        ("isoformat", ["T", "seconds"]),
        ("isoformat", ["T", "milliseconds"]),
        ("isoformat", ["T", "nanoseconds"]),
        ("isoformat", ["T", "hours"]),
        ("isoformat", ["T", "minutes"]),
        ("isoformat", ["T", "microseconds"]),
        ("isoformat", ["T", "bad"]),
        # `datetime.isoformat` converts `timespec` with "s", which refuses a NUL, after
        # it took `sep`; a NUL is a valid separator.
        ("isoformat", ["T", "seconds\x00"]),
        ("isoformat", ["T", "\x00"]),
        ("isoformat", ["\x00"]),
        ("isoformat", ["..", "seconds\x00"]),
        ("to_pydatetime", []),
        ("date", []),
        ("timestamp", []),
        ("weekday", []),
        ("utcoffset", []),
        ("dst", []),
        ("tzname", []),
    ]
    for i, ts in enumerate(BASE_TIMESTAMPS):
        for method, args in methods:
            case.call(f"{i} {method} {args}", CTX, ts, method, args)
        for freq in freqs:
            for method in ("floor", "ceil", "round"):
                case.call(f"{i} {method} {freq}", CTX, ts, method, [freq])
        case.call(f"{i} value", CTX, ts, "value", [])
    # NaT answers every method of Timestamp: NaT, nan, a constant or an error.
    for method, args in methods:
        case.call(f"NaT {method} {args}", CTX, NAT, method, args)
    for freq in freqs:
        for method in ("floor", "ceil", "round"):
            case.call(f"NaT {method} {freq}", CTX, NAT, method, [freq])
    for name in NAT_ATTRIBUTES:
        case.call(f"NaT attribute {name}", CTX, NAT, name, [])
    for value in [
        "2024-06-15T10:30:00",
        "2024-06-15T11:30:00",
        "2024-06-15T10:30:00.5",
        "2024-06-15T10:30:01.5",
    ]:
        for method in ("round", "floor", "ceil"):
            for freq in ("1h", "1s", "2s"):
                case.call(f"half {value} {method} {freq}", CTX, _ts(value), method, [freq])
    # Negative frequencies: the half of an odd unit rounds down (floor division).
    small = [(f"{v}ns", _ts(v, unit="ns")) for v in range(-7, 8)]
    small.append(("1234567s", _ts(1234567, unit="s")))
    for label, stamp in small:
        for freq in ("-3ns", "-1ns", "-2ns", "-7ns", "3ns", "-3s"):
            for method in ("round", "floor", "ceil"):
                case.call(f"small {label} {method} {freq}", CTX, stamp, method, [freq])
    for i in (0, 3, 6, 13, 14, 15, 16, 17):
        for unit in AS_UNITS:
            for round_ok in (True, False):
                unit_args = [unit, round_ok]
                case.call(f"{i} unit {unit_args}", CTX, BASE_TIMESTAMPS[i], "as_unit", unit_args)
    for i, naive in enumerate(ORDINAL_STAMPS):
        for j, zone in enumerate(ORDINAL_ZONES):
            case.call(f"ordinal {i} localize {j}", CTX, naive, "tz_localize", [zone])
            aware = dict(naive, kwargs=dict(naive["kwargs"], tz=zone))
            ordinal_methods: list[tuple[str, list[Any]]] = [
                ("utcoffset", []),
                ("dst", []),
                ("tzname", []),
                ("isoformat", []),
                ("strftime", ["%Y"]),
                ("round", ["h"]),
                ("floor", ["D"]),
                ("normalize", []),
                ("tz_convert", ["Asia/Tokyo"]),
                ("tz_convert", ["+02:00"]),
                ("tz_localize", [None]),
                ("as_unit", ["s"]),
                ("as_unit", ["ns"]),
            ]
            for method, args in ordinal_methods:
                if method == "normalize" and zone == ORDINAL_ZONES[3]:
                    # `normalize` takes its UTC path only for the `ZoneInfo("UTC")` that
                    # pandas cached first (`is_utc_zoneinfo`); the targets recorded before
                    # this one clear the zone cache, so the answer would depend on the
                    # order of the targets. The port takes the UTC path, as in a process
                    # with one `ZoneInfo("UTC")`.
                    continue
                case.call(f"ordinal {i} {j} {method} {args}", CTX, aware, method, args)
    # Fixed offsets beyond a day and beyond int64 nanoseconds (`get_dst_info` stores
    # the offset times 10**9 in an int64 array).
    for k, offset in enumerate(HUGE_OFFSETS):
        zone = {"kind": "zone", "tz": {"type": "FixedTimezone", "offset": offset}}
        naive = _ts("2024-01-01")
        case.call(f"huge offset {k} tz_localize", CTX, naive, "tz_localize", [zone])
        utc = dict(naive, kwargs=dict(naive["kwargs"], tz="UTC"))
        case.call(f"huge offset {k} tz_convert", CTX, utc, "tz_convert", [zone])
        aware = dict(naive, kwargs=dict(naive["kwargs"], tz=zone))
        for method in ("value", "utcoffset", "isoformat"):
            case.call(f"huge offset {k} aware {method}", CTX, aware, method, [])
    for i, raw in enumerate(RAW_TIMESTAMPS):
        raw_methods: list[tuple[str, list[Any]]] = [
            ("date", []),
            ("strftime", ["%Y-%m-%d"]),
            ("strftime", ["%z"]),
            ("isoformat", []),
            ("to_pydatetime", []),
            ("utcoffset", []),
            ("dst", []),
            ("tzname", []),
            ("timestamp", []),
            ("normalize", []),
            ("weekday", []),
        ]
        for method, args in raw_methods:
            case.call(f"raw {i} {method} {args}", CTX, raw, method, args)
        case.call(f"raw {i} value", CTX, raw, "value", [])
    # The separator goes to `datetime.isoformat`, which takes one character.
    for args in (["", "auto"], [".."], [" at "], ["\u00e9"], ["\U0001f603"], ["..", "bad"]):
        case.call(
            f"isoformat sep {args}", CTX, _ts("2024-01-02T03:04:05.123456789"), "isoformat", args
        )
    # Arguments bind as Python binds them: by keyword (`sep`, `timespec`, `round_ok`,
    # `tz`, `freq`, `format`) and by position (`ambiguous`, `nonexistent`); `unit` is
    # typed `str` in Cython, which refuses an int, a float or a bool.
    stamp = _ts("2024-01-02T03:04:05.123456789")
    for args in (
        [{"sep": ".."}],
        [{"sep": " "}],
        [{"timespec": "seconds"}],
        [" ", {"timespec": "minutes"}],
        [{"sep": "T", "timespec": "hours"}],
        [{"timespec": "bad"}],
    ):
        case.call(f"bound isoformat {args}", CTX, stamp, "isoformat", args)
        case.call(f"NaT bound isoformat {args}", CTX, NAT, "isoformat", args)
    for args in BOUND_AS_UNIT:
        case.call(f"bound as_unit {args}", CTX, _ts(1, unit="ns"), "as_unit", args)
        case.call(f"NaT bound as_unit {args}", CTX, NAT, "as_unit", args)
    case.call("bound strftime", CTX, stamp, "strftime", [{"format": "%Y %H"}])
    case.call(
        "bound tz_convert", CTX, _ts("2024-01-02", tz="UTC"), "tz_convert", [{"tz": "Asia/Tokyo"}]
    )
    for wall, args in (
        ("2024-10-27T02:30:00", ["Europe/Berlin", "NaT"]),
        ("2024-10-27T02:30:00", ["Europe/Berlin", True]),
        ("2024-10-27T02:30:00", [{"tz": "Europe/Berlin", "ambiguous": False}]),
        ("2024-03-31T02:30:00", ["Europe/Berlin", "raise", "shift_forward"]),
        ("2024-03-31T02:30:00", ["Europe/Berlin", "raise", "NaT"]),
    ):
        case.call(f"bound tz_localize {wall} {args}", CTX, _ts(wall), "tz_localize", args)
    for method in ("floor", "ceil", "round"):
        for args in (["1h", True], ["1h", "NaT"], [{"freq": "1h", "ambiguous": False}]):
            local = _ts("2024-10-27T00:30:00Z", tz="Europe/Berlin")
            case.call(f"bound {method} {args}", CTX, local, method, args)
    # A Timedelta as `nonexistent` shifts the nonexistent wall times.
    for shift in [
        _td(hours=1),
        _td(hours=-1),
        _td(minutes=30),
        _td(minutes=-30),
        _td(hours=2),
        _td(1, "ns"),
        _td(days=10**14),
        _td(0),
    ]:
        for naive in (_ts("2024-03-31T02:15:00"), _ts("2024-03-31T02:15:00", as_unit="s")):
            for zone in ("Europe/Berlin", "UTC", "Australia/Lord_Howe"):
                case.call(
                    f"localize shift {shift} {naive} {zone}",
                    CTX,
                    naive,
                    "tz_localize",
                    [zone, {"nonexistent": shift}],
                )
        aware = _ts("2024-03-31T00:55:00Z", tz="Europe/Berlin")
        for method in ("round", "ceil", "floor"):
            case.call(f"{method} shift {shift}", CTX, aware, method, ["h", {"nonexistent": shift}])
    berlin = _ts("2024-10-27T02:30:00")
    for method in ("floor", "ceil", "round"):
        dst_options: tuple[dict[str, Any], ...] = (
            {},
            {"ambiguous": True},
            {"ambiguous": False},
            {"ambiguous": "NaT"},
            {"nonexistent": "shift_forward"},
        )
        for kwargs in dst_options:
            local = _ts("2024-10-27T00:30:00Z", tz="Europe/Berlin")
            case.call(f"dst {method} {kwargs}", CTX, local, method, ["1h", kwargs])
    for wall in [
        "2024-10-27T02:30:00",
        "2024-03-31T02:30:00",
        "2024-04-07T01:45:00",
        "2024-10-06T02:15:00",
    ]:
        zone = (
            "Europe/Berlin"
            if wall.startswith("2024-10-27") or wall.startswith("2024-03")
            else "Australia/Lord_Howe"
        )
        options: tuple[dict[str, Any], ...] = (
            {},
            {"ambiguous": True},
            {"ambiguous": False},
            {"ambiguous": "NaT"},
            {"nonexistent": "shift_forward"},
            {"nonexistent": "shift_backward"},
            {"nonexistent": "NaT"},
            {"nonexistent": "raise"},
            {"ambiguous": "raise"},
            {"ambiguous": [True]},
        )
        for kwargs in options:
            case.call(
                f"localize {wall} {zone} {kwargs}", CTX, _ts(wall), "tz_localize", [zone, kwargs]
            )
    case.call("localize berlin", CTX, berlin, "tz_localize", ["Europe/Berlin"])
    return case


def _timedelta_case() -> Case:
    case = dtu_target._case(
        "pandastime/timedelta",
        timedelta,
        "pd.Timedelta from keywords, strings, ints and floats with units, timedeltas and offsets.",
    )
    no_input = {"kind": "no_input"}
    kwargs_list: list[dict[str, Any]] = [
        {"days": 1},
        {"hours": 1},
        {"minutes": 15},
        {"seconds": 30},
        {"milliseconds": 5},
        # server/dash/plan.py: `pd.Timedelta(milliseconds=step_ms)` and `step_ms / 2`.
        {"milliseconds": 900000},
        {"milliseconds": 450000.0},
        {"milliseconds": 1800000 / 7},
        {"milliseconds": 86400000 * 365},
        {"microseconds": 7},
        {"nanoseconds": 9},
        {"nanoseconds": 9000},
        {"weeks": 2, "days": 3},
        {"days": 1.5},
        {"hours": -1.25},
        {"days": 106751},
        {"days": 106752},
        {"days": 106751, "hours": 23, "minutes": 47, "seconds": 16, "nanoseconds": 854775807},
        {"days": 10**9},
        {"days": 10**14},
        {"days": 10**15},
        {"days": 10**17},
        {"seconds": {"kind": "bigint", "text": str(2**63)}},
        {"days": 1e300},
        {"days": float("inf")},
        {"days": float("nan")},
        {"microseconds": 0.5},
        {"milliseconds": 1.0000001},
        {"days": -106752},
        {"minutes": 60 * 24 * 106751 + 1},
        {"foo": 1},
        {},
        {"days": True},
    ]
    for kwargs in kwargs_list:
        case.call(f"kwargs {kwargs}", CTX, no_input, None, kwargs)
    case.call("kwargs unit Y", CTX, no_input, "Y", {"days": 1})
    strings = [
        "1 days",
        "1 day",
        "1d",
        "1D",
        "-1 days",
        "1 days 02:03:04",
        "1 days, 02:03:04",
        "-1 days +02:03:04",
        "02:03:04",
        "02:03:04.5",
        "02:03:04.123456789",
        "02:03",
        "-02:03:04",
        "1h",
        "1h30m",
        "1.5h",
        "1 hour 30 minutes",
        "15min",
        "15 min",
        "15m",
        "30s",
        "30sec",
        "5ms",
        "5us",
        "5ns",
        "5µs",
        "1W",
        "1 w",
        "P1DT2H3M4S",
        "P1DT2H3M4.5S",
        "P1DT2H3M4.123456789S",
        "-P1D",
        "PT0S",
        "P1W",
        "PT1H",
        "PT15M",
        "P1Y",
        "P",
        "PX",
        "1.5",
        "1",
        "-1",
        "1 days 1 days",
        "1y",
        "1M",
        "1Y",
        "abc",
        "",
        "NaT",
        "nan",
        "1 d -2",
        "--1d",
        "1d-",
        "1:2:3:4",
        "1:2:3.4.5",
        "1.2.3",
        ".5s",
        "5.s",
        "1e5ns",
        "1 days 25:00:00",
        "106751 days 23:47:16.854775807",
        "106751 days 23:47:16.854775808",
        "-106752 days +00:12:43.145224193",
        "-106752 days +00:12:43.145224192",
        "9223372036854775807ns",
        "9223372036854775808ns",
        "1 nanosecond",
        "2 nanos",
        "1.0000001s",
        "0.1234567s",
        "1 MS",
        "1 H",
        "1 S",
        "1 NS",
        "1.5D",
        "99999999999999999999:00:00",
    ]
    for s in strings:
        case.call(f"str {s!r}", CTX, s, None, {})
    case.call("str unit", CTX, "1 days", "s", {})
    units = [
        None,
        "ns",
        "us",
        "ms",
        "s",
        "m",
        "min",
        "h",
        "H",
        "D",
        "d",
        "W",
        "w",
        "T",
        "minutes",
        "Y",
        "M",
        "y",
        "seconds",
        "S",
        "MS",
        "bad",
    ]
    values: list[Any] = [
        0,
        1,
        -1,
        90,
        2**62,
        2**63 - 1,
        -(2**63) + 1,
        -(2**63),
        1.5,
        -1.5,
        0.1,
        1e300,
        float("inf"),
        float("nan"),
        2.0,
        1e18,
        9.3e18,
        1e-9,
        106751.99,
        0.000001,
    ]
    for unit in units:
        for value in values:
            case.call(f"{value!r} unit {unit}", CTX, value, unit, {})
    deltas = [
        {"kind": "duration", "class": "timedelta", "days": 1, "seconds": 5, "microseconds": 6},
        {"kind": "duration", "class": "timedelta", "days": -1},
        {"kind": "duration", "class": "timedelta", "days": 999999999, "seconds": 86399},
        {"kind": "duration", "class": "timedelta", "days": 106751},
        {"kind": "duration", "class": "timedelta", "days": -999999999},
    ]
    for d in deltas:
        case.call(f"timedelta {d}", CTX, d, None, {})
    for freq in ["1h", "15min", "D", "5s", "3ms", "7us", "11ns", "2D"]:
        case.call(f"offset {freq}", CTX, {"kind": "offset", "freq": freq}, None, {})
    case.call("None", CTX, None, None, {})
    case.call("NaT", CTX, NAT, None, {})
    case.call("Timedelta", CTX, _td("1 days"), None, {})
    return case


BASE_TIMEDELTAS = [
    _td("1 days 02:03:04.123456789"),
    _td("1 days 02:03:04.123456"),
    _td(days=1),
    _td(hours=1),
    _td(minutes=15),
    _td(seconds=30),
    _td(-1, "s"),
    _td("-1 days +23:59:59.999999999"),
    _td(0),
    _td(2**63 - 1),
    _td(-(2**63) + 1),
    _td(days=10**14),
    _td(days=-(10**14)),
    _td(1500, "ms"),
    _td(90, "s"),
    # The quotient of total_seconds rounds to the next or the same whole second.
    _td(8589934591999999999),
    _td(8589934591000000001),
    _td(milliseconds=4503599627370495999),
    _td(milliseconds=4503599627370495001),
]


def _timedelta_method_case() -> Case:
    case = dtu_target._case(
        "pandastime/timedelta_method",
        timedelta_method,
        "Timedelta methods: total_seconds, as_unit, floor/ceil/round, isoformat, to_pytimedelta.",
    )
    for i, td in enumerate(BASE_TIMEDELTAS):
        for method, args in [
            ("total_seconds", []),
            ("isoformat", []),
            ("as_unit", ["s"]),
            ("as_unit", ["ms"]),
            ("as_unit", ["us"]),
            ("as_unit", ["ns"]),
            ("as_unit", ["s", False]),
            ("as_unit", ["D"]),
            ("to_pytimedelta", []),
        ]:
            case.call(f"{i} {method} {args}", CTX, td, method, args)
        if i in (0, 2, 6, 9, 11, 13):
            for unit in AS_UNITS:
                for round_ok in (True, False):
                    unit_args = [unit, round_ok]
                    case.call(f"{i} unit {unit_args}", CTX, td, "as_unit", unit_args)
        for freq in ["1h", "15min", "s", "D", "ms", "ns", "7min", "-3ns", "-3s", "-2h", "-7min"]:
            for method in ("floor", "ceil", "round"):
                case.call(f"{i} {method} {freq}", CTX, td, method, [freq])
        case.call(f"{i} value", CTX, td, "value", [])
    for value in [_raw_td(10**12, "s"), _raw_td(-(10**12), "s"), _raw_td(2**62, "ms")]:
        case.call(f"raw {value} value", CTX, value, "value", [])
    for method, args in [
        ("total_seconds", []),
        ("isoformat", []),
        ("as_unit", ["s"]),
        ("as_unit", ["xyz"]),
        ("as_unit", ["s", False]),
        ("to_pytimedelta", []),
        ("floor", ["h"]),
        ("ceil", ["bad"]),
        ("round", ["D"]),
        ("value", []),
        ("days", []),
        ("seconds", []),
        ("microseconds", []),
        ("nanoseconds", []),
        ("components", []),
    ]:
        case.call(f"NaT {method} {args}", CTX, NAT, method, args)
    # Arguments bind as Python binds them; `unit` is typed `str` in Cython, which
    # refuses an int, a float or a bool.
    one = _td(1, "ns")
    for args in BOUND_AS_UNIT:
        case.call(f"bound as_unit {args}", CTX, one, "as_unit", args)
        case.call(f"NaT bound as_unit {args}", CTX, NAT, "as_unit", args)
    for method in ("floor", "ceil", "round"):
        case.call(f"bound {method}", CTX, _td(hours=1, minutes=40), method, [{"freq": "h"}])
    return case


def _offset_case() -> Case:
    case = dtu_target._case(
        "pandastime/to_offset",
        to_offset,
        "to_offset of the frequency strings EOS uses and the errors of others.",
    )
    freqs = [
        "1h",
        "15min",
        "5min",
        "60min",
        "1s",
        "30s",
        "D",
        "1D",
        "2D",
        "1d",
        "h",
        "min",
        "s",
        "ms",
        "us",
        "ns",
        "Min",
        "MIN",
        "US",
        "NS",
        "1h30min",
        "-1h30min",
        "1D1h",
        "24h",
        "48h",
        "1.5h",
        "1.5D",
        "2.0D",
        "0.5min",
        "1.5ns",
        "1e3s",
        "+3s",
        "-3s",
        "- 3s",
        "3 s",
        " 3s",
        "3s ",
        "H",
        "T",
        "S",
        "L",
        "U",
        "N",
        "m",
        "M",
        "Y",
        "Q",
        "BM",
        "sec",
        "e",
        "h-x",
        "D-x",
        "h-a-b",
        "2D-",
        "h1",
        "",
        " ",
        "1",
        "-",
        "5-",
        "0h",
        "0D",
        "99999999999999999999h",
        "4000000000000000000h",
        "200000000000000000D",
        "1h-",
        "1h,30min",
        "1h 30 min",
        "1.h",
        ".5h",
        "3hours",
        "1D-1h",
        "1h1h",
        "1s1ms",
        "1ms1us1ns",
        "100000000000D",
        # An OutOfBoundsTimedelta inside the loop: the outer ValueError wraps it.
        "1000000000000000s 5ms",
        "1000000000000000s5ms",
        "9223372036s1ns",
        "106752D1ns",
        "106752D 1h 1ns",
        "1.5s 100000000000000000D",
    ]
    for f in freqs:
        case.call(f"{f!r}", CTX, f)
    return case


# One value of each kind for the operand matrix: equal pairs across units and zones.
MATRIX: list[Any] = [
    _ts("2024-06-15T10:20:30.123456789"),
    _ts("2024-06-15T10:20:30", tz="Europe/Berlin"),
    _raw_ts(1718446830, "s"),
    _ts("2024-06-15T08:20:30", tz="UTC"),
    _td(hours=1),
    _raw_td(3600, "s"),
    _td(days=1),
    NAT,
    {"kind": "offset", "freq": "1h"},
    {"kind": "offset", "freq": "60min"},
    {"kind": "offset", "freq": "15min"},
    {"kind": "offset", "freq": "D"},
    {"kind": "offset", "freq": "2D"},
    {"kind": "DateOffset", "days": 1},
    {"kind": "DateOffset", "n": 2, "days": 5},
    0,
    2,
    -3,
    3600,
    1.5,
    0.0,
    float("nan"),
]


# Operands at the limits of the conversions, for every operator in both orders: ticks
# whose `Timedelta` overflows, days beyond a `timedelta64` in seconds or a
# `datetime.timedelta`, and offsets whose negation leaves `int64`.
# `as_unit(unit, round_ok)` of a value that does not fit seconds, by keyword and with
# arguments of the wrong type.
BOUND_AS_UNIT: list[list[Any]] = [
    ["s", {"round_ok": False}],
    [{"unit": "s"}],
    [{"unit": "s", "round_ok": False}],
    [{"round_ok": True, "unit": "ms"}],
    ["s", 0],
    ["s", 1],
    [3],
    [3, False],
    [1.5],
    [True],
]

LIMITS: list[Any] = [
    {"kind": "offset", "freq": "1ns"},
    {"kind": "offset", "freq": "-9223372036854775808ns"},
    {"kind": "offset", "freq": "-9223372036854775808s"},
    {"kind": "offset", "freq": "4000000000000000000h"},
    {"kind": "offset", "freq": "-4000000000000000000h"},
    {"kind": "offset", "freq": "D"},
    {"kind": "offset", "freq": "106751991167300D"},
    {"kind": "offset", "freq": "106751991167301D"},
    {"kind": "offset", "freq": "999999999D"},
    {"kind": "offset", "freq": "1000000000D"},
    {"kind": "offset", "freq": "-1000000000D"},
    {"kind": "DateOffset", "n": -(2**63), "days": 1},
    {"kind": "DateOffset", "days": 0},
    _td(2**63 - 1, "ns"),
    _td(-(2**63) + 1, "ns"),
    _td(hours=1),
    _td(days=999999999),
    NAT,
    _ts("2024-01-01"),
    2,
    1.5,
    # `np.timedelta64(-2**63, "D")` is NaT; a valid tick whose sum with a day overflows.
    {"kind": "Day", "n": -(2**63)},
    {"kind": "offset", "freq": "9000000000000000000s"},
    {"kind": "offset", "freq": "100000000000000D"},
]


def _is_number(value: Any) -> bool:
    return isinstance(value, (int, float))


def _is_nan(value: Any) -> bool:
    return isinstance(value, float) and math.isnan(value)


def _binary_case() -> Case:
    case = dtu_target._case(
        "pandastime/binary",
        binary,
        "Arithmetic and comparison of Timestamp, Timedelta, NaT and offsets.",
    )
    ts_values = BASE_TIMESTAMPS[:14] + [_ts("2024-06-15T10:20:30.123456789", tz="UTC")]
    td_values = BASE_TIMEDELTAS[:12]
    offsets: list[dict[str, Any]] = [
        {"kind": "offset", "freq": f} for f in ["1h", "15min", "D", "2D", "1s", "ns"]
    ]
    offsets += [
        {"kind": "DateOffset", "days": 1},
        {"kind": "DateOffset", "days": -3},
        {"kind": "DateOffset", "n": 2, "days": 5},
        {"kind": "DateOffset", "days": 10**6},
    ]
    for i, ts in enumerate(ts_values):
        for j, td in enumerate(td_values):
            case.call(f"ts{i} add td{j}", CTX, ts, "add", td)
            case.call(f"ts{i} sub td{j}", CTX, ts, "sub", td)
        for j, off in enumerate(offsets):
            case.call(f"ts{i} add off{j}", CTX, ts, "add", off)
            case.call(f"ts{i} sub off{j}", CTX, ts, "sub", off)
        for j, other in enumerate(ts_values):
            for op in ("sub", "eq", "lt", "ge", "hash_eq"):
                case.call(f"ts{i} {op} ts{j}", CTX, ts, op, other)
        case.call(f"ts{i} add NaT", CTX, ts, "add", NAT)
        case.call(f"ts{i} eq NaT", CTX, ts, "eq", NAT)
        case.call(f"ts{i} ne NaT", CTX, ts, "ne", NAT)
        case.call(f"ts{i} lt NaT", CTX, ts, "lt", NAT)
    for i, a in enumerate(td_values):
        for j, b in enumerate(td_values):
            for op in ("add", "sub", "truediv", "floordiv", "eq", "lt", "le", "gt", "hash_eq"):
                case.call(f"td{i} {op} td{j}", CTX, a, op, b)
        for k in [
            0,
            1,
            -1,
            2,
            3,
            1000,
            2**62,
            1.5,
            -0.5,
            0.0,
            1e300,
            float("inf"),
            float("nan"),
            2.0,
            1e-300,
            1e20,
        ]:
            for op in ("mul", "truediv", "floordiv"):
                case.call(f"td{i} {op} {k!r}", CTX, a, op, k)
        case.call(f"td{i} add NaT", CTX, a, "add", NAT)
        case.call(f"td{i} truediv NaT", CTX, a, "truediv", NAT)
        case.call(f"td{i} eq NaT", CTX, a, "eq", NAT)
        case.call(f"td{i} ne NaT", CTX, a, "ne", NAT)
    for i, naive in enumerate(ORDINAL_STAMPS):
        for j, zone in enumerate(ORDINAL_ZONES):
            aware = dict(naive, kwargs=dict(naive["kwargs"], tz=zone))
            for td in [_td(1, "s"), _td(1, "ns"), _td(days=-1), _td(days=1)]:
                case.call(f"ordinal {i} {j} add {td}", CTX, aware, "add", td)
                case.call(f"ordinal {i} {j} sub {td}", CTX, aware, "sub", td)
            case.call(f"ordinal {i} {j} sub ts", CTX, aware, "sub", _ts("2000-01-01", tz="UTC"))
            case.call(f"ordinal {i} {j} eq ts", CTX, aware, "eq", _ts("2000-01-01", tz="UTC"))
    # Every pair of kinds: NaT on either side, numbers, ticks, Day and DateOffset.
    for i, a in enumerate(MATRIX):
        for j, b in enumerate(MATRIX):
            if _is_number(a) and _is_number(b):
                continue
            for op in _BINARY:
                if op == "hash_eq" and (_is_nan(a) or _is_nan(b)):
                    continue
                case.call(f"m{i} {op} m{j}", CTX, a, op, b)
    # Operands at the limits: ticks whose timedelta overflows or whose negation does,
    # Day on both sides of the int64 seconds and of the `datetime.timedelta` days,
    # a DateOffset whose negation overflows, the largest timedeltas.
    for i, a in enumerate(LIMITS):
        for j, b in enumerate(LIMITS):
            if _is_number(a) and _is_number(b):
                continue
            for op in _BINARY:
                if op == "hash_eq":
                    continue
                case.call(f"lim{i} {op} lim{j}", CTX, a, op, b)
    # Hashes shared across kinds: an aware datetime hashes as the timedelta since
    # 0001-01-01 UTC, a value with nanoseconds as its `_value`, an integral float as an int.
    hashed: list[tuple[Any, Any]] = [
        (_ts("1970-01-01", tz="UTC"), _td(days=719163)),
        (_ts("1970-01-01T01:00", tz="Europe/Berlin"), _td(days=719163)),
        (
            _ts("2024-06-15T08:20:30.5", tz="UTC"),
            _td(days=739052, seconds=30030, microseconds=500000),
        ),
        (_ts(5, unit="ns"), 5),
        (_td(5, "ns"), 5),
        (_td(5, "ns"), 5.0),
        (_ts(-1, unit="ns"), -1),
        (_ts(-1, unit="ns"), -2),
        (_td(-1, "ns"), -1.0),
        (NAT, -(2**63) + 1),
        # hash(NaT) is NPY_NAT itself, not hash(NPY_NAT) == -4.
        (NAT, -4),
        (_td(0), 0),
        (_ts(2**61 + 4, unit="ns"), 3),
        (_ts(2**61 + 4, unit="ns"), 5),
        (_td(1500000, "ns"), 0.5),
        (_td(1, "s"), 1.5),
        # A tuple hashes the hash of each field, and hash(-1) == hash(-2) == -2: the
        # timedelta of (-1, 0, 0) days collides with (-2, 0, 0), whatever the seed.
        (_td(days=-1), _td(days=-2)),
        (_td(days=-1), _td(days=-3)),
        (_td(days=-1, seconds=1), _td(days=-2, seconds=1)),
        (_ts("0001-01-01", tz="UTC"), _ts("0001-01-02", tz="UTC")),
        ({"kind": "offset", "freq": "-1D"}, {"kind": "offset", "freq": "-2D"}),
        ({"kind": "offset", "freq": "-1h"}, {"kind": "offset", "freq": "-2h"}),
        ({"kind": "offset", "freq": "-1D"}, {"kind": "offset", "freq": "-3D"}),
        ({"kind": "DateOffset", "days": -1}, {"kind": "DateOffset", "days": -2}),
        ({"kind": "DateOffset", "n": -1, "days": 1}, {"kind": "DateOffset", "n": -2, "days": 1}),
        # hash(2**61) == hash(1): the modulus of int hashes is 2**61 - 1.
        ({"kind": "Day", "n": 1}, {"kind": "Day", "n": 2**61}),
        # The hash of a timedelta or an aware datetime is a number that an int can have.
        (_td(days=5), -711707770805717579),
        (_ts(1, unit="s", tz="UTC"), 1237931821517701412),
        (_td(days=5), 5),
        # A subnormal float: frexp's exponent of 5e-324 is -1073 (`_Py_HashDouble`).
        (5e-324, _ts(16777216, unit="ns")),
        (1e-310, 0),
    ]
    for i, (stamp, other) in enumerate(hashed):
        case.call(f"hash {i} hash_eq", CTX, stamp, "hash_eq", other)
        # Equal hashes are no equality: `==` compares the values.
        if not (isinstance(stamp, (int, float)) and isinstance(other, (int, float))):
            for op in ("eq", "ne"):
                case.call(f"hash {i} {op}", CTX, stamp, op, other)
    near = [
        _ts("2262-04-11T23:47:16.854775807"),
        _ts("1677-09-21T00:12:43.145224193"),
        _ts("294247-01-10T04:00:54.775807"),
        _ts("-290308-12-21T19:59:05.224193"),
        _ts(-(2**62), unit="ns"),
        _ts(2**62, unit="ns"),
    ]
    for i, a in enumerate(near):
        for j, b in enumerate(near):
            case.call(f"near{i} sub near{j}", CTX, a, "sub", b)
        for td in [_td(1, "ns"), _td(-1, "ns"), _td(1, "us"), _td(days=1), _td(days=-1)]:
            case.call(f"near{i} add {td}", CTX, a, "add", td)
            case.call(f"near{i} sub {td}", CTX, a, "sub", td)
    return case


def _unary_case() -> Case:
    case = dtu_target._case("pandastime/unary", unary, "-td and abs(td), and -offset.")
    for i, td in enumerate(BASE_TIMEDELTAS):
        case.call(f"neg td{i}", CTX, td, "neg")
        case.call(f"abs td{i}", CTX, td, "abs")
    for f in ["1h", "15min", "D", "2D"]:
        case.call(f"neg {f}", CTX, {"kind": "offset", "freq": f}, "neg")
    case.call("neg DateOffset", CTX, {"kind": "DateOffset", "days": 2}, "neg")
    for i, value in enumerate(MATRIX):
        if not _is_number(value):
            for op in _UNARY:
                case.call(f"{op} m{i}", CTX, value, op)
    return case


def _round_nsint64_case() -> Case:
    case = dtu_target._case(
        "pandastime/round_nsint64",
        round_nsint64,
        "fields.round_nsint64 of one value: zero, negative and extreme units.",
    )
    lo, hi = -(2**63), 2**63 - 1
    values = [lo, lo + 1, lo + 2, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, hi - 1, hi]
    units = [0, 1, -1, 2, -2, 3, -3, 4, -4, 7, -7, 1000, -1000, lo, lo + 1, hi]
    for mode in _ROUND_MODES:
        for unit in units:
            for value in values:
                case.call(f"{mode} {value} {unit}", CTX, value, mode, unit)
    return case


SWEEP_SIZE = 600


def _full_mantissa(rng: Any, low: float, high: float) -> Any:
    """Random floats of either sign and a full mantissa, magnitudes 10**low to 10**high."""
    sign = rng.choice([-1.0, 1.0], SWEEP_SIZE)
    return sign * rng.uniform(1.0, 10.0, SWEEP_SIZE) * 10.0 ** rng.uniform(low, high, SWEEP_SIZE)


def _sweep_case() -> Case:
    case = dtu_target._case(
        "pandastime/sweep",
        sweep,
        f"Seeded sweeps (seed {SEED}) of {SWEEP_SIZE} values each: Timestamp(float, unit=) "
        "and Timedelta(float, unit=) with floats of a full mantissa, timestamp() and "
        "total_seconds() of random int64 values in every unit, Timedelta * float and "
        "Timedelta / float.",
    )
    for stream, unit in enumerate(["D", "h", "m", "s", "ms", "us", "ns"]):
        rng = np.random.default_rng([SEED, stream])
        # Magnitudes from far below one unit to beyond the range of the unit.
        values = _full_mantissa(rng, -12.0, 20.0)
        case.sweep(
            f"timestamp_float {unit}", ("values",), CTX, "timestamp_float", unit, values, None
        )
        values = _full_mantissa(rng, -12.0, 20.0)
        case.sweep(
            f"timedelta_float {unit}", ("values",), CTX, "timedelta_float", unit, values, None
        )
    for stream, unit in enumerate(["s", "ms", "us", "ns"], start=7):
        rng = np.random.default_rng([SEED, stream])
        values = rng.integers(-(2**63) + 1, 2**63 - 1, SWEEP_SIZE, dtype=np.int64)
        values[: SWEEP_SIZE // 2] //= 10 ** rng.integers(0, 18, SWEEP_SIZE // 2)
        case.sweep(f"timestamp {unit}", ("values",), CTX, "timestamp", unit, values, None)
        values = rng.integers(-(2**63) + 1, 2**63 - 1, SWEEP_SIZE, dtype=np.int64)
        values[: SWEEP_SIZE // 2] //= 10 ** rng.integers(0, 18, SWEEP_SIZE // 2)
        case.sweep(f"total_seconds {unit}", ("values",), CTX, "total_seconds", unit, values, None)
    for i, td in enumerate(BASE_TIMEDELTAS[:12] + [_raw_td(90, "s")]):
        rng = np.random.default_rng([SEED, 11 + i])
        values = _full_mantissa(rng, -20.0, 20.0)
        case.sweep(f"td_mul td{i}", ("values",), CTX, "td_mul", "", values, td)
        values = _full_mantissa(rng, -20.0, 20.0)
        case.sweep(f"td_div td{i}", ("values",), CTX, "td_div", "", values, td)
    return case


def _check_versions() -> None:
    for name, version in VERSIONS.items():
        installed = importlib.metadata.version(name)
        if installed != version:
            raise RuntimeError(f"{name} {installed} is installed, the cases need {version}")


def record() -> list[Case]:
    """Record the cases of the pandas date and time scalars."""
    _check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        if zoneinfo.ZoneInfo("UTC") is not zoneinfo.ZoneInfo("UTC"):
            raise RuntimeError("the ZoneInfo cache is off: zone identity checks would differ")
        return [
            _timestamp_case(),
            _now_case(),
            _method_case(),
            _timedelta_case(),
            _timedelta_method_case(),
            _offset_case(),
            _binary_case(),
            _unary_case(),
            _round_nsint64_case(),
            _sweep_case(),
        ]
