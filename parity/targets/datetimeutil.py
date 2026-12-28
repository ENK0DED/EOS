"""Golden cases of ``akkudoktoreos.utils.datetimeutil`` and the date-time arithmetic of EOS.

The codec does not carry date-times, so every case calls a wrapper of this module that
takes *descriptors* (plain dicts, see ``decode``) and returns one (see ``encode``):
date-times as their fields, fold, zone and epoch microseconds, durations as their
timedelta fields plus pendulum's years and months, zones by class and key or offset.

Every call also gets a context ``ctx``: the local zone of pendulum
(``pendulum.set_local_timezone``) and a frozen clock (``now``, microseconds since
1970-01-01 UTC). Optional keys model the process the call runs in:

- ``start``: the clock when the process started (default ``START``): dateutil's default
  parser fixes the year of its century window then (``parserinfo._year``, the year of
  ``time.localtime()`` at import);
- ``tz``: ``TZ`` of the C library (default ``UTC``, pinned), applied with ``time.tzset()``
  and ``TZDIR`` set to the ``tzdata`` package;
- ``step``: the clock advances by this many microseconds at every read; the call then
  records how often it read the clock as ``ctx["reads"]`` (an argument it changed);
- ``files``: files (name: hex of the bytes) the recorder writes into a new directory
  for the call; ``{files}`` in ``tz`` stands for that directory.

``local`` ``None`` leaves pendulum's local zone to its detection
(``_get_unix_timezone``, which reads ``TZ``), run anew for every call as in a new process.

pendulum's zone cache is kept as a normal process keeps it (``Timezone("UTC") is
pendulum.UTC``). All cases use the zone data of the Python package ``tzdata``
(``zoneinfo.reset_tzpath(to=[])``), the data the Rust crate compiles in, never the host's
``/usr/share/zoneinfo``.

Kinds of cases:

- labelled calls with the inputs of ``tests/test_datetimeutil.py`` (read from the
  ``parametrize`` marks) and inputs that hit the other branches,
- sweeps: random instants 1970-2100 in all zones, every transition of selected zones,
  wall times in DST gaps and folds, leap days, week, month and year boundaries, every
  format token, and locations for ``to_timezone`` (numpy ``default_rng(SEED)``).
"""

import contextlib
import datetime
import importlib
import importlib.metadata
import importlib.resources
import importlib.util
import itertools
import os
import re
import sys
import sysconfig
import tempfile
import time
import types
import zoneinfo
from pathlib import Path
from typing import Any, Callable, Iterator, Optional

import numpy as np
import pendulum
import pendulum.parsing
from dateutil.parser import _parser as dateutil_parser  # type: ignore[import-untyped]
from pendulum.tz.timezone import FixedTimezone, Timezone
from pydantic_core import TzInfo
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.utils import datetimeutil as dtu
from parity.case import Case

SEED = 20261212

# The module (``pendulum.tz.local_timezone`` is also the name of a function of
# ``pendulum.tz``, which ``import ... as`` would bind).
pendulum_local_timezone: Any = importlib.import_module("pendulum.tz.local_timezone")

# The libraries whose behaviour the cases record. The recorder refuses other versions.
VERSIONS = {
    "pendulum": "3.3.0",
    "tzdata": "2026.3",
    "python-dateutil": "2.9.0.post0",
    "tzfpy": "2.2.0",
    "pydantic-extra-types": "2.11.2",
}

# The frozen clock of most calls: 2024-06-15 10:20:30.123456 UTC.
NOW = 1_718_446_830_123_456
# The clock when the modelled process started (``ctx["start"]`` overrides it).
START = NOW
EPOCH = datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc)
REAL_DATETIME = datetime.datetime


def _ctx(
    local: Optional[str] = "UTC",
    now: int = NOW,
    *,
    start: Optional[int] = None,
    tz: Optional[str] = None,
    step: Optional[int] = None,
    files: Optional[dict[str, str]] = None,
) -> dict[str, Any]:
    ctx: dict[str, Any] = {"local": local, "now": now}
    for key, value in (("start", start), ("tz", tz), ("step", step), ("files", files)):
        if value is not None:
            ctx[key] = value
    return ctx


# ---------------------------------------------------------------- pinned state


def _frozen_utc(now_us: int) -> datetime.datetime:
    return REAL_DATETIME(1970, 1, 1) + datetime.timedelta(microseconds=now_us)


class _FrozenMeta(type):
    """Lets ``isinstance(x, frozen)`` accept every real ``datetime``."""

    def __instancecheck__(cls, obj: Any) -> bool:
        return isinstance(obj, REAL_DATETIME)

    def __subclasscheck__(cls, sub: type) -> bool:
        return issubclass(sub, REAL_DATETIME)


class _FrozenDatetime(REAL_DATETIME, metaclass=_FrozenMeta):
    """``datetime.datetime`` whose ``now()`` returns the frozen (or advancing) clock."""

    now_us = NOW
    step_us = 0
    reads = 0
    c_utc = True

    @classmethod
    def now(cls, tz: Optional[datetime.tzinfo] = None) -> datetime.datetime:  # type: ignore[override]
        now_us = cls.now_us + cls.step_us * cls.reads
        cls.reads += 1
        if tz is None and cls.c_utc:
            return _frozen_utc(now_us)  # TZ=UTC: the local wall time is UTC
        if tz is None:
            # The local wall time of the C library (datetime_from_timet_and_us).
            local = REAL_DATETIME.fromtimestamp(now_us // 1_000_000)
            return local.replace(microsecond=now_us % 1_000_000)
        utc = _frozen_utc(now_us)
        return tz.fromutc(utc.replace(tzinfo=tz))


def _frozen_pendulum_now(cls: type, tz: Any = None) -> pendulum.DateTime:
    """``pendulum.DateTime.now`` with the frozen clock (same code as pendulum 3.3.0)."""
    if tz is None or tz == "local":
        dt = _FrozenDatetime.now(pendulum.local_timezone())
    elif tz is pendulum.UTC or tz == "UTC":
        dt = _FrozenDatetime.now(pendulum.UTC)
    else:
        dt = _FrozenDatetime.now(pendulum.UTC)
        tz = pendulum._safe_timezone(tz)
        dt = dt.astimezone(tz)
    return cls(
        dt.year,
        dt.month,
        dt.day,
        dt.hour,
        dt.minute,
        dt.second,
        dt.microsecond,
        tzinfo=dt.tzinfo,
        fold=dt.fold,
    )


@contextlib.contextmanager
def _bundled_zone_data() -> Iterator[None]:
    """Use only the zone data of the package ``tzdata`` while recording."""
    # pendulum's cache stays: it holds pendulum.UTC from the import, as in every process.
    zoneinfo.reset_tzpath(to=[])
    zoneinfo.ZoneInfo.clear_cache()
    try:
        yield
    finally:
        zoneinfo.reset_tzpath()
        zoneinfo.ZoneInfo.clear_cache()


@contextlib.contextmanager
def _frozen_clock() -> Iterator[None]:
    """Patch every clock the reference reads with ``_FrozenDatetime``."""
    proxy = types.SimpleNamespace(**vars(datetime))
    proxy.datetime = _FrozenDatetime
    saved = (
        pendulum.DateTime.__dict__["now"],
        dateutil_parser.datetime,
        pendulum.parsing.datetime,
        dateutil_parser.DEFAULTPARSER.info._year,
        dateutil_parser.DEFAULTPARSER.info._century,
    )
    pendulum.DateTime.now = classmethod(_frozen_pendulum_now)  # type: ignore[method-assign,assignment]
    dateutil_parser.datetime = proxy
    pendulum.parsing.datetime = _FrozenDatetime  # type: ignore[misc]
    try:
        yield
    finally:
        pendulum.DateTime.now = saved[0]  # type: ignore[method-assign]
        dateutil_parser.datetime = saved[1]
        pendulum.parsing.datetime = saved[2]  # type: ignore[misc]
        dateutil_parser.DEFAULTPARSER.info._year = saved[3]
        dateutil_parser.DEFAULTPARSER.info._century = saved[4]


@contextlib.contextmanager
def frozen_process(now_us: int) -> Iterator[None]:
    """The clocks of a whole ``TZ=UTC`` process, frozen at ``now_us``.

    For recorders that run a whole application in the process (``parity.rest``):
    ``pendulum.DateTime.now`` and the parsers of pendulum and dateutil read ``now_us``
    and never advance, dateutil's parser has the year of a process started then, and
    zone data comes from the package ``tzdata`` only, not from the host.

    Raises:
        RuntimeError: If the process is not a ``TZ=UTC`` process.
    """
    if not _process_is_utc():
        raise RuntimeError("frozen_process needs a TZ=UTC process")
    _FrozenDatetime.now_us = now_us
    _FrozenDatetime.step_us = 0
    _FrozenDatetime.reads = 0
    _FrozenDatetime.c_utc = True
    year = time.localtime(now_us // 1_000_000).tm_year
    with _bundled_zone_data(), _frozen_clock():
        info = dateutil_parser.DEFAULTPARSER.info
        info._year, info._century = year, year // 100 * 100
        yield


def set_frozen_now(now_us: int) -> None:
    """Move the clock of ``frozen_process`` to ``now_us``; it stays frozen there.

    dateutil's parser keeps the year of the process start, as a process that ran on.
    """
    _FrozenDatetime.now_us = now_us
    _FrozenDatetime.reads = 0


TimeModule = tuple[tuple[str, str], int, int, int]


def _time_module_at(start_s: int) -> TimeModule:
    """``init_timezone`` of ``Modules/timemodule.c`` with the clock at ``start_s``.

    ``time.tzset()`` computes ``tzname``, ``timezone``, ``altzone`` and ``daylight`` from
    the wall clock; a process started at ``start_s`` has them from January and July of
    its year.
    """
    year = (365 * 24 + 6) * 3600
    # C division truncates toward zero.
    quotient = abs(start_s) // year
    t = (quotient if start_s >= 0 else -quotient) * year
    jan, jul = time.localtime(t), time.localtime(t + year // 2)
    jan_name = jan.tm_zone.encode()[:9].decode()
    jul_name = jul.tm_zone.encode()[:9].decode()
    jan_zone, jul_zone = -jan.tm_gmtoff, -jul.tm_gmtoff
    if not (-48 * 3600 <= jan_zone <= 48 * 3600 and -48 * 3600 <= jul_zone <= 48 * 3600):
        raise RuntimeError("invalid GMT offset")
    daylight = int(jan_zone != jul_zone)
    if jan_zone < jul_zone:
        # DST is reversed in the southern hemisphere.
        return (jul_name, jan_name), jul_zone, jan_zone, daylight
    return (jan_name, jul_name), jan_zone, jul_zone, daylight


def _process_is_utc() -> bool:
    """Return whether the C library and the ``time`` module are those of ``TZ=UTC``."""
    fields: TimeModule = (time.tzname, time.timezone, time.altzone, time.daylight)
    return os.environ.get("TZ") == "UTC" and fields == (("UTC", "UTC"), 0, 0, 0)


@contextlib.contextmanager
def _c_library_zone(tz: str, start_s: int) -> Iterator[None]:
    """``TZ`` of the C library for a block (``TZDIR``: the ``tzdata`` package).

    The fields of the ``time`` module are those of a process started at ``start_s``.
    ``TZ``, ``TZDIR`` and the fields are restored afterwards, also when the setup fails.
    ``TZ=UTC`` leaves a process alone that already is a UTC process (the runner pins
    it, see ``parity/README.md``); any other process gets the zone like other values.
    """
    if tz == "UTC" and _process_is_utc():
        yield
        return
    saved_environ = {name: os.environ.get(name) for name in ("TZ", "TZDIR")}
    saved_fields: TimeModule = (time.tzname, time.timezone, time.altzone, time.daylight)
    try:
        os.environ["TZ"] = tz
        os.environ["TZDIR"] = str(importlib.resources.files("tzdata") / "zoneinfo")
        time.tzset()
        time.tzname, time.timezone, time.altzone, time.daylight = _time_module_at(start_s)
        yield
    finally:
        for name, value in saved_environ.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        time.tzset()
        time.tzname, time.timezone, time.altzone, time.daylight = saved_fields


@contextlib.contextmanager
def _context(ctx: dict[str, Any]) -> Iterator[None]:
    """Apply the context of one call: local zone, clock and the modelled process."""
    _FrozenDatetime.now_us = ctx["now"]
    _FrozenDatetime.step_us = ctx.get("step", 0)
    _FrozenDatetime.reads = 0
    _FrozenDatetime.c_utc = ctx.get("tz", "UTC") == "UTC"
    start_s = ctx.get("start", START) // 1_000_000
    with contextlib.ExitStack() as stack:
        tz = ctx.get("tz", "UTC")
        if "files" in ctx:
            folder = stack.enter_context(tempfile.TemporaryDirectory())
            for name, data in ctx["files"].items():
                (Path(folder) / name).write_bytes(bytes.fromhex(data))
            tz = tz.replace("{files}", folder)
        stack.enter_context(_c_library_zone(tz, start_s))
        # dateutil's parser of a process started at ``start`` (parserinfo.__init__).
        year = time.localtime(start_s).tm_year
        info = dateutil_parser.DEFAULTPARSER.info
        info._year, info._century = year, year // 100 * 100
        if ctx["local"] is not None:
            pendulum.set_local_timezone(pendulum.timezone(ctx["local"]))
        # The detected zone of a new process.
        pendulum_local_timezone._local_timezone = None
        try:
            yield
        finally:
            pendulum.set_local_timezone()
            pendulum_local_timezone._local_timezone = None
            if "step" in ctx:
                ctx["reads"] = _FrozenDatetime.reads


# ---------------------------------------------------------------- descriptors


def _decode_tz(desc: Any) -> Optional[datetime.tzinfo]:
    if desc is None:
        return None
    if isinstance(desc, datetime.tzinfo):
        # A zone object a target resolved before the call (one object for several values).
        return desc
    kind = desc["type"]
    if kind == "local":
        return pendulum.local_timezone()
    if kind == "Timezone":
        return pendulum.timezone(desc["key"]) if desc["key"] != "UTC" else Timezone("UTC")
    if kind == "ZoneInfo":
        return zoneinfo.ZoneInfo(desc["key"])
    if kind == "FixedTimezone":
        return FixedTimezone(desc["offset"], desc.get("name"))
    if kind == "timezone":
        offset = datetime.timedelta(microseconds=desc["offset_us"])
        if desc.get("name") is None:
            return datetime.timezone(offset)
        return datetime.timezone(offset, desc["name"])
    if kind == "TzInfo":
        # `TzInfo(0)` is a singleton, every other call a new object.
        return TzInfo(desc["seconds"])
    raise ValueError(f"unknown zone descriptor {desc}")


_DATETIME_CLASSES: dict[str, type] = {
    "stdlib": datetime.datetime,
    "pendulum": pendulum.DateTime,
    "pydantic": pendulum_dt.DateTime,
}
_DATE_CLASSES: dict[str, type] = {
    "stdlib": datetime.date,
    "pendulum": pendulum.Date,
    "pydantic": pendulum_dt.Date,
}
_TIME_CLASSES: dict[str, type] = {
    "stdlib": datetime.time,
    "pendulum": pendulum.Time,
    "eos": dtu.Time,
}


def decode(desc: Any) -> Any:
    """Build the Python value of an input descriptor; other values are used as they are."""
    if isinstance(desc, list):
        return [decode(item) for item in desc]
    if not isinstance(desc, dict) or "kind" not in desc:
        return desc
    kind = desc["kind"]
    if kind == "tuple":
        return tuple(decode(item) for item in desc["items"])
    if kind == "datetime":
        cls = _DATETIME_CLASSES[desc["class"]]
        return cls(*desc["fields"], tzinfo=_decode_tz(desc.get("tz")), fold=desc.get("fold", 0))
    if kind == "date":
        return _DATE_CLASSES[desc["class"]](*desc["fields"])
    if kind == "time":
        cls = _TIME_CLASSES[desc["class"]]
        tz = _decode_tz(desc.get("tz"))
        if cls is dtu.Time:
            return dtu.Time._create_from_pendulum_time(
                pendulum.Time(*desc["fields"]).replace(tzinfo=tz)
            )
        return cls(*desc["fields"], tzinfo=tz)
    if kind == "duration":
        if desc["class"] == "timedelta":
            return datetime.timedelta(
                days=desc.get("days", 0),
                seconds=desc.get("seconds", 0),
                microseconds=desc.get("microseconds", 0),
            )
        cls = pendulum.Duration if desc["class"] == "pendulum" else pendulum_dt.Duration
        return cls(
            days=desc.get("days", 0),
            seconds=desc.get("seconds", 0),
            microseconds=desc.get("microseconds", 0),
            milliseconds=desc.get("milliseconds", 0),
            minutes=desc.get("minutes", 0),
            hours=desc.get("hours", 0),
            weeks=desc.get("weeks", 0),
            years=desc.get("years", 0),
            months=desc.get("months", 0),
        )
    if kind == "zone":
        return _decode_tz(desc["tz"])
    if kind == "interval":
        return pendulum.interval(
            decode(desc["start"]), decode(desc["end"]), absolute=desc.get("absolute", False)
        )
    raise ValueError(f"unknown descriptor {desc}")


def _encode_tz(tz: Optional[datetime.tzinfo]) -> Optional[dict[str, Any]]:
    if tz is None:
        return None
    if isinstance(tz, Timezone):
        return {"type": "Timezone", "key": tz.key}
    if isinstance(tz, zoneinfo.ZoneInfo):
        return {"type": "ZoneInfo", "key": tz.key}
    if isinstance(tz, FixedTimezone):
        return {"type": "FixedTimezone", "offset": tz.offset, "name": tz.name}
    if isinstance(tz, datetime.timezone):
        offset = tz.utcoffset(None)
        return {
            "type": "timezone",
            "offset_us": _us(offset),
            "name": tz.tzname(None),
        }
    if isinstance(tz, TzInfo):
        core_offset = tz.utcoffset(None)
        seconds = int(core_offset.total_seconds()) if core_offset is not None else 0
        return {"type": "TzInfo", "seconds": seconds}
    return {"type": type(tz).__name__, "repr": repr(tz)}


def _class_of(value: Any, classes: dict[str, type]) -> str:
    for name, cls in reversed(list(classes.items())):
        if type(value) is cls:
            return name
    if isinstance(value, _FrozenDatetime):
        return "stdlib"
    return type(value).__module__ + "." + type(value).__qualname__


def _us(delta: Optional[datetime.timedelta]) -> int:
    """Whole microseconds of a timedelta (also of a pendulum Duration)."""
    if delta is None:
        raise ValueError("an aware value has no UTC offset")
    return (delta.days * 86400 + delta.seconds) * 1_000_000 + delta.microseconds


def _wall_us(value: datetime.datetime) -> int:
    """Microseconds since 1970-01-01 of the wall-clock fields."""
    fields = REAL_DATETIME(
        value.year,
        value.month,
        value.day,
        value.hour,
        value.minute,
        value.second,
        value.microsecond,
    )
    return _us(fields - REAL_DATETIME(1970, 1, 1))


def _encode_datetime(value: datetime.datetime) -> dict[str, Any]:
    node: dict[str, Any] = {
        "kind": "datetime",
        "class": _class_of(value, _DATETIME_CLASSES),
        "fields": [
            value.year,
            value.month,
            value.day,
            value.hour,
            value.minute,
            value.second,
            value.microsecond,
        ],
        "fold": value.fold,
        "tz": _encode_tz(value.tzinfo),
    }
    offset = value.utcoffset()
    if offset is not None:
        node["offset_us"] = _us(offset)
        node["epoch_us"] = _wall_us(value) - _us(offset)
        node["tzname"] = value.tzname()
        dst = value.dst()
        node["dst_us"] = None if dst is None else _us(dst)
    return node


def _encode_duration(value: datetime.timedelta) -> dict[str, Any]:
    node: dict[str, Any] = {
        "kind": "duration",
        "class": "timedelta",
        "days": value.days,
        "seconds": value.seconds,
        "microseconds": value.microseconds,
    }
    if isinstance(value, pendulum.Interval):
        node["class"] = "interval"
        node["start"] = encode(value.start)
        node["end"] = encode(value.end)
        node["invert"] = value.invert
    elif isinstance(value, pendulum.Duration):
        node["class"] = "pydantic" if isinstance(value, pendulum_dt.Duration) else "pendulum"
    if isinstance(value, pendulum.Duration):
        node["years"] = value.years
        node["months"] = value.months
        node["words"] = value.in_words()
    return node


def encode(value: Any) -> Any:
    """Return the descriptor of a result."""
    if isinstance(value, datetime.datetime):
        return _encode_datetime(value)
    if isinstance(value, datetime.date):
        return {
            "kind": "date",
            "class": _class_of(value, _DATE_CLASSES),
            "fields": [value.year, value.month, value.day],
        }
    if isinstance(value, datetime.time):
        node: dict[str, Any] = {
            "kind": "time",
            "class": _class_of(value, _TIME_CLASSES),
            "fields": [value.hour, value.minute, value.second, value.microsecond],
            "fold": value.fold,
            "tz": _encode_tz(value.tzinfo),
        }
        return node
    if isinstance(value, datetime.timedelta):
        return _encode_duration(value)
    if isinstance(value, datetime.tzinfo):
        return {"kind": "zone", "tz": _encode_tz(value)}
    if isinstance(value, dtu.DatetimesComparisonResult):
        return {
            "kind": "comparison",
            "equal": value.equal,
            "same_instant": value.same_instant,
            "time_diff": value.time_diff,
            "timezone_diff": value.timezone_diff,
            "dst_diff": value.dst_diff,
            "approximately_equal": value.approximately_equal,
            "ge": value.ge,
            "gt": value.gt,
            "le": value.le,
            "lt": value.lt,
            "repr": repr(value),
        }
    if isinstance(value, tuple):
        return {"kind": "tuple", "items": [encode(item) for item in value]}
    if isinstance(value, list):
        return [encode(item) for item in value]
    return value


def describe(value: Any) -> Any:
    """Return the descriptor of an input value (the inverse of ``decode``).

    A pandas ``Timestamp`` becomes the ``datetime`` of the same fields and tzinfo:
    ``to_timezone`` only reads ``tzinfo`` and ``utcoffset()`` of it.
    """
    if type(value).__name__ == "Timestamp" and hasattr(value, "to_pydatetime"):
        value = value.to_pydatetime()
    return encode(value)


# ---------------------------------------------------------------- wrappers


class _DescriptorCase(Case):
    """A case whose arguments are descriptors, each recorded as an object of its own.

    The wrappers build new reference objects from every descriptor (``decode``), so a
    descriptor the cases pass twice (the zone of both operands, a value and its
    argument, the zone of both ends of an interval) is never one object to the
    reference. Every dict and list of the arguments is rebuilt, so the recorder sees no
    alias between them: it would ask the replay to account for an identity the reference
    does not see. Arrays are passed as they are.
    """

    def call(self, label: str, *args: Any, **kwargs: Any) -> Any:
        """Record a call with fresh dicts and lists in its arguments, see the class."""

        def own(value: Any) -> Any:
            if isinstance(value, dict):
                return {key: own(item) for key, item in value.items()}
            if isinstance(value, list):
                return [own(item) for item in value]
            if isinstance(value, tuple):
                return tuple(own(item) for item in value)
            return value

        return super().call(
            label,
            *(own(value) for value in args),
            **{name: own(value) for name, value in kwargs.items()},
        )


def _case(name: str, function: Callable[..., Any], description: str) -> Case:
    """Return a case that records the causes of exceptions: the port models every chain."""
    return _DescriptorCase(name, function, description, causes=True)


class _NoAttribute(Exception):
    """A method that ``operation`` looked up is missing: ``AttributeError(message)``."""

    def __init__(self, message: str) -> None:
        super().__init__(message)
        self.message = message


def _method(target: Any, name: str) -> Any:
    """Return ``getattr(target, name)``.

    The harness takes an ``AttributeError`` raised in the code of a target for a mistake
    of the target. A missing method of the value is the answer of Python to the caller
    (a stdlib ``datetime`` has no ``to_time_string``), so it is recorded as the result
    ``{"kind": "no_attribute", "message": ...}`` instead (see ``_call``). Only a lookup that
    fails here: an ``AttributeError`` from inside a property is an exception as before.
    """
    try:
        return getattr(target, name)
    except AttributeError as error:
        traceback = error.__traceback__
        if traceback is not None and traceback.tb_next is None:
            raise _NoAttribute(str(error)) from None
        raise


def _call(ctx: dict[str, Any], function: Callable[[], Any]) -> Any:
    with _context(ctx):
        try:
            return encode(function())
        except _NoAttribute as missing:
            return {"kind": "no_attribute", "message": missing.message}


def to_datetime(
    ctx: dict[str, Any],
    date_input: Any = None,
    as_string: Any = None,
    in_timezone: Any = None,
    to_naiv: Any = None,
    to_maxtime: Any = None,
) -> Any:
    """``datetimeutil.to_datetime`` on decoded arguments."""
    return _call(
        ctx,
        lambda: dtu.to_datetime(
            decode(date_input),
            as_string=as_string,
            in_timezone=decode(in_timezone),
            to_naiv=to_naiv,
            to_maxtime=to_maxtime,
        ),
    )


def to_wall_datetime(ctx: dict[str, Any], value: Any, in_timezone: Any = None) -> Any:
    """``datetimeutil.to_wall_datetime`` on decoded arguments."""
    return _call(ctx, lambda: dtu.to_wall_datetime(decode(value), in_timezone=decode(in_timezone)))


def to_time(
    ctx: dict[str, Any],
    value: Any,
    in_timezone: Any = None,
    to_naive: bool = False,
    as_string: Any = None,
) -> Any:
    """``datetimeutil.to_time`` on decoded arguments."""
    return _call(
        ctx,
        lambda: dtu.to_time(
            decode(value), in_timezone=decode(in_timezone), to_naive=to_naive, as_string=as_string
        ),
    )


def to_duration(ctx: dict[str, Any], input_value: Any, as_string: Any = None) -> Any:
    """``datetimeutil.to_duration`` on decoded arguments."""
    return _call(ctx, lambda: dtu.to_duration(decode(input_value), as_string=as_string))


def to_timezone(
    ctx: dict[str, Any],
    utc_offset: Any = None,
    location: Any = None,
    as_string: Any = False,
    date_time: Any = None,
) -> Any:
    """``datetimeutil.to_timezone`` on decoded arguments."""
    return _call(
        ctx,
        lambda: dtu.to_timezone(
            utc_offset=utc_offset,
            location=decode(location),
            as_string=as_string,
            date_time=decode(date_time),
        ),
    )


def compare_datetimes(ctx: dict[str, Any], dt1: Any, dt2: Any, tolerance: Any = None) -> Any:
    """``datetimeutil.compare_datetimes`` on decoded arguments."""
    return _call(ctx, lambda: dtu.compare_datetimes(decode(dt1), decode(dt2), decode(tolerance)))


def hours_in_day(ctx: dict[str, Any], dt: Any = None) -> Any:
    """``datetimeutil.hours_in_day``."""
    return _call(ctx, lambda: dtu.hours_in_day(decode(dt)))


def start_of_day(ctx: dict[str, Any], moment: Any) -> Any:
    """``datetimeutil.start_of_day``."""
    return _call(ctx, lambda: dtu.start_of_day(decode(moment)))


def to_iso_date(ctx: dict[str, Any], value: Any) -> Any:
    """``datetimeutil.to_iso_date``."""
    return _call(ctx, lambda: dtu.to_iso_date(decode(value)))


def to_aware_iso_datetime(ctx: dict[str, Any], value: Any, in_timezone: str) -> Any:
    """``datetimeutil.to_aware_iso_datetime``."""
    return _call(ctx, lambda: dtu.to_aware_iso_datetime(decode(value), in_timezone=in_timezone))


def duration_to_iso8601(ctx: dict[str, Any], duration: Any) -> Any:
    """``datetimeutil.duration_to_iso8601``."""
    return _call(ctx, lambda: dtu.duration_to_iso8601(decode(duration)))


def parse_time_string(ctx: dict[str, Any], time_str: str) -> Any:
    """``datetimeutil._parse_time_string``."""
    return _call(ctx, lambda: dtu._parse_time_string(time_str))


def parse_iso_instant(ctx: dict[str, Any], value: str) -> Any:
    """``datetimeutil._parse_iso_instant``."""
    return _call(ctx, lambda: dtu._parse_iso_instant(value))


def timezone_names(ctx: dict[str, Any], name: Any) -> Any:
    """``_canonicalize_tz_name`` and ``_is_timezone_name`` of one name."""

    def both() -> Any:
        canonical = dtu._canonicalize_tz_name(name) if isinstance(name, str) else None
        return {"canonical": canonical, "is_name": dtu._is_timezone_name(name)}

    return _call(ctx, both)


def time_validate(ctx: dict[str, Any], value: Any) -> Any:
    """``Time._validate`` (the pydantic validator of ``Time``)."""
    return _call(ctx, lambda: dtu.Time._validate(decode(value)))


def time_serialize(ctx: dict[str, Any], value: Any) -> Any:
    """``Time._serialize`` (the pydantic serializer of ``Time``)."""
    return _call(ctx, lambda: dtu.Time._serialize(decode(value)))


def time_method(ctx: dict[str, Any], value: Any, method: str, args: list[Any]) -> Any:
    """A method of ``datetimeutil.Time``: ``value.<method>(*args)``."""

    def run() -> Any:
        target = decode(value)
        decoded = [decode(a) for a in args]
        if method == "new":
            return dtu.Time(*decoded[:-1], tzinfo=decoded[-1])
        if method == "repr":
            return repr(target)
        if method == "str":
            return str(target)
        if method == "eq":
            return target == decoded[0]
        if method == "hash":
            return [target == decoded[0], hash(target) == hash(decoded[0])]
        if method == "parse":
            return dtu.Time.parse(decoded[0])
        if method == "now":
            return dtu.Time.now(decoded[0])
        return getattr(target, method)(*decoded)

    return _call(ctx, run)


def from_format(ctx: dict[str, Any], string: str, fmt: str) -> Any:
    """``pendulum.from_format(string, fmt)``: ``to_datetime`` reads strings with it."""
    return _call(ctx, lambda: pendulum.from_format(string, fmt))


def datetime_method(ctx: dict[str, Any], value: Any, method: str, args: list[Any]) -> Any:
    """A pendulum ``DateTime`` operation EOS uses: ``value.<method>(*args)`` and operators."""

    def run() -> Any:
        target = decode(value)
        decoded = [decode(a) for a in args]
        if method == "add":
            return target.add(**decoded[0])
        if method == "subtract":
            return target.subtract(**decoded[0])
        if method == "plus":
            return target + decoded[0]
        if method == "minus":
            return target - decoded[0]
        if method == "eq":
            return target == decoded[0]
        if method == "lt":
            return target < decoded[0]
        if method == "str":
            return str(target)
        if method == "repr":
            return repr(target)
        if method in ("int_timestamp", "timezone_name", "offset", "float_timestamp"):
            return getattr(target, method)
        if method == "total_seconds":
            return target.total_seconds()
        return getattr(target, method)(*decoded)

    return _call(ctx, run)


def operation(ctx: dict[str, Any], value: Any, op: str, args: list[Any]) -> Any:
    """An operation EOS callers use on a date, date-time, time or duration.

    ``plus``, ``minus``, ``mul``, ``truediv``, ``floordiv``, ``eq`` and ``lt`` are the
    operators (an int quotient beyond 64 bits becomes ``{"kind": "bigint"}``); ``hash``
    gives ``[value == other, hash(value) == hash(other)]``; ``add``, ``subtract`` and
    ``replace`` take keyword arguments; other names are methods.
    """

    def run() -> Any:
        target = decode(value)
        decoded = [decode(a) for a in args]
        if op == "plus":
            return target + decoded[0]
        if op == "minus":
            return target - decoded[0]
        if op == "mul":
            return target * decoded[0]
        if op == "truediv":
            return target / decoded[0]
        if op == "floordiv":
            quotient = target // decoded[0]
            if isinstance(quotient, int) and not -(2**63) <= quotient < 2**63:
                return {"kind": "bigint", "text": str(quotient)}
            return quotient
        if op == "eq":
            return target == decoded[0]
        if op == "lt":
            return target < decoded[0]
        if op == "hash":
            return [target == decoded[0], hash(target) == hash(decoded[0])]
        if op in ("add", "subtract", "replace"):
            return _method(target, op)(**decoded[0])
        return _method(target, op)(*decoded)

    return _call(ctx, run)


def zone_sweep(
    ctx: dict[str, Any], zones: list[str], epoch_s: np.ndarray, walls: np.ndarray
) -> Any:
    """Instants and wall times of zones, both directions, as arrays (one row per zone).

    ``epoch_s``: UTC instants; for each the local wall time (seconds since 1970 of the wall
    fields), fold, UTC offset and DST offset of ``pendulum.from_timestamp(t, tz)``.
    ``walls``: wall times (seconds since 1970 of the fields); for each the instant, wall
    time and fold of ``pendulum.datetime(..., tz=zone)`` (fold=1 normalization of gaps)
    and of the same with ``fold=0``.
    """

    def row(zone: str, row_epoch: np.ndarray, row_walls: np.ndarray) -> list[list[int]]:
        tz = pendulum.timezone(zone)
        out: list[list[int]] = [[] for _ in range(10)]
        for t in row_epoch:
            dt = pendulum.from_timestamp(int(t), tz=tz)
            out[0].append(_wall_us(dt) // 1_000_000)
            out[1].append(dt.fold)
            out[2].append(_us(dt.utcoffset()) // 1_000_000)
            out[3].append(_us(dt.dst()) // 1_000_000)
        for w in row_walls:
            fields = REAL_DATETIME(1970, 1, 1) + datetime.timedelta(seconds=int(w))
            for column, fold in ((4, 1), (7, 0)):
                dt = pendulum.datetime(*fields.timetuple()[:6], tz=tz, fold=fold)
                out[column].append(dt.int_timestamp)
                out[column + 1].append(_wall_us(dt) // 1_000_000)
                out[column + 2].append(dt.fold)
        return out

    with _context(ctx):
        rows = [row(z, e, w) for z, e, w in zip(zones, epoch_s, walls, strict=True)]
    names = (
        "wall",
        "fold",
        "offset",
        "dst",
        "create_ts",
        "create_wall",
        "create_fold",
        "create0_ts",
        "create0_wall",
        "create0_fold",
    )
    types = (
        np.int64,
        np.int8,
        np.int32,
        np.int32,
        np.int64,
        np.int64,
        np.int8,
        np.int64,
        np.int64,
        np.int8,
    )
    return {
        name: np.array([r[i] for r in rows], dtype=dtype)
        for i, (name, dtype) in enumerate(zip(names, types, strict=True))
    }


def location_sweep(ctx: dict[str, Any], lat: np.ndarray, lon: np.ndarray) -> Any:
    """``to_timezone(location=(lat, lon), as_string=True)`` for each point.

    Returns the index of the name in the sorted list ``names`` (-1 for an error, whose
    message is in ``errors``).
    """
    names: dict[str, int] = {}
    index: list[int] = []
    errors: dict[str, str] = {}
    with _context(ctx):
        for i, (a, b) in enumerate(zip(lat, lon, strict=True)):
            try:
                name = dtu.to_timezone(location=(float(a), float(b)), as_string=True)
            except ValueError as e:
                errors[str(i)] = str(e)
                index.append(-1)
                continue
            index.append(names.setdefault(name, len(names)))
    return {"names": list(names), "index": np.array(index, dtype=np.int32), "errors": errors}


# ---------------------------------------------------------------- inputs


def _tz(key: str) -> dict[str, Any]:
    return {"type": "Timezone", "key": key}


def _dt(
    fields: tuple[int, ...],
    tz: Optional[dict[str, Any]] = None,
    cls: str = "pendulum",
    fold: int = 0,
) -> dict[str, Any]:
    return {"kind": "datetime", "class": cls, "fields": list(fields), "fold": fold, "tz": tz}


def _zone(key: str) -> dict[str, Any]:
    return {"kind": "zone", "tz": _tz(key)}


def _test_module() -> types.ModuleType:
    """Import ``tests/test_datetimeutil.py`` (after pinning, so its values use them)."""
    path = Path(__file__).resolve().parents[2] / "tests" / "test_datetimeutil.py"
    spec = importlib.util.spec_from_file_location("_parity_test_datetimeutil", path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot import {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _marks(function: Any) -> list[dict[str, Any]]:
    """Return the parameter sets of all ``parametrize`` marks of a test, combined."""
    sets: list[list[dict[str, Any]]] = []
    for mark in getattr(function, "pytestmark", []):
        if mark.name != "parametrize":
            continue
        names, values = mark.args[0], mark.args[1]
        if isinstance(names, str):
            names = [n.strip() for n in names.split(",")]
        rows = []
        for value in values:
            if type(value).__name__ == "ParameterSet":
                value = value.values
            if len(names) == 1:
                value = (value,)
            rows.append(dict(zip(names, value, strict=True)))
        sets.append(rows)
    combined = []
    for product in itertools.product(*sets):
        merged: dict[str, Any] = {}
        for part in product:
            merged.update(part)
        combined.append(merged)
    return combined


def _check_versions() -> None:
    for name, version in VERSIONS.items():
        installed = importlib.metadata.version(name)
        if installed != version:
            raise RuntimeError(f"{name} {installed} is installed, the cases need {version}")


# ---------------------------------------------------------------- cases

# Zones with special rules: negative DST (Dublin), 30 minute DST (Lord Howe), skipped
# midnight (Santiago), a skipped day (Apia), odd offsets (Kathmandu, St Johns, Chatham),
# no DST any more (Moscow), the southern hemisphere (Sydney), the US.
SPECIAL_ZONES = (
    "Europe/Berlin",
    "Europe/Dublin",
    "Europe/London",
    "Europe/Moscow",
    "America/New_York",
    "America/Santiago",
    "America/St_Johns",
    "Australia/Lord_Howe",
    "Australia/Sydney",
    "Pacific/Apia",
    "Pacific/Chatham",
    "Asia/Kathmandu",
)

FORMAT_TOKENS = (
    "YYYY",
    "YY",
    "Y",
    "Q",
    "Qo",
    "MMMM",
    "MMM",
    "MM",
    "M",
    "Mo",
    "DDDD",
    "DDD",
    "DDDo",
    "DD",
    "D",
    "Do",
    "dddd",
    "ddd",
    "dd",
    "d",
    "do",
    "E",
    "W",
    "Wo",
    "HH",
    "H",
    "hh",
    "h",
    "mm",
    "m",
    "ss",
    "s",
    "S",
    "SS",
    "SSS",
    "SSSS",
    "SSSSS",
    "SSSSSS",
    "A",
    "a",
    "X",
    "x",
    "ZZ",
    "Z",
    "z",
    "zz",
    "LT",
    "LTS",
    "L",
    "LL",
    "LLL",
    "LLLL",
    "[YYYY] YYYY",
    "x [z] Z",
)


def _seconds(value: datetime.datetime) -> int:
    return _us(value - EPOCH) // 1_000_000


def _to_datetime_case(tests: types.ModuleType) -> Case:
    value: Any
    case = _case(
        "datetimeutil/to_datetime",
        to_datetime,
        "akkudoktoreos.utils.datetimeutil:to_datetime. Inputs of tests/test_datetimeutil.py "
        "(their parametrize marks; the local zone of the test as ctx.local, Atlantic/Canary "
        "where the test leaves it to set_other_timezone), every input class and string "
        "format, timestamps in and out of range, every format token of as_string, and wall "
        "times in DST gaps and folds of zones with special rules.",
    )
    for row in _marks(tests.test_to_datetime):
        local = row["local_timezone"] or "Atlantic/Canary"
        case.call(
            f"test_to_datetime {row['test_case']}",
            _ctx(local),
            describe(row["date_input"]),
            row["as_string"],
            describe(row["in_timezone"]),
            row["to_naiv"],
            row["to_maxtime"],
        )
    for row in _marks(tests.test_to_datetime_naive_precision_uses_target_timezone):
        tz = row["in_timezone"]
        local = "Europe/Berlin" if tz is None else "UTC"
        value = f"2026-{row['month']:02d}-15{row['separator']}23:45{row['suffix']}"
        label = "object" if isinstance(tz, Timezone) else tz
        case.call(f"naive precision {value!r} in {label}", _ctx(local), value, None, describe(tz))
    for row in _marks(tests.test_to_datetime_naive_fractional_seconds_are_preserved):
        value = f"2026-{row['month']:02d}-15{row['separator']}23:45:00.{row['fraction']}"
        tz = row["in_timezone"]
        case.call(f"naive fraction {value!r} in {tz}", _ctx("Europe/Berlin"), value, None, tz)
    for row in _marks(tests.test_to_datetime_explicit_offset_preserves_instant):
        value = (
            f"2026-{row['month']:02d}-15{row['separator']}23:45{row['precision']}{row['offset']}"
        )
        case.call(f"explicit offset {value!r}", _ctx(), value, None, "Europe/Berlin")
    for row in _marks(tests.test_to_datetime_iso_instant_matches_generic_parser):
        value, tz = row["value"], row["in_timezone"]
        case.call(f"iso instant {value!r} in {tz}", _ctx(), value, None, tz)
        case.call(f"iso instant {value!r} in {tz}, naive", _ctx(), value, None, tz, True)
    for row in _marks(tests.test_to_datetime_iso_instant_out_of_range_raises):
        case.call(f"iso instant out of range {row['value']!r}", _ctx(), row["value"], None, "UTC")
    for row in _marks(tests.test_to_datetime_unix_timestamp_keeps_utc_instant):
        value = row["value"]
        case.call(f"unix timestamp {value!r}", _ctx(), value, None, "Europe/Berlin")

    # Input classes.
    berlin = _tz("Europe/Berlin")
    objects = {
        "pendulum aware": _dt((2024, 3, 31, 2, 30), berlin),
        "pendulum aware fold 1": _dt((2024, 10, 27, 2, 30), berlin, fold=1),
        "pendulum naive": _dt((2024, 3, 31, 2, 30)),
        "pydantic aware": _dt((2024, 10, 27, 2, 30), berlin, "pydantic"),
        "pydantic naive": _dt((2024, 10, 27, 2, 30), None, "pydantic"),
        "pydantic fixed": _dt(
            (2024, 1, 1, 12), {"type": "FixedTimezone", "offset": 5400}, "pydantic"
        ),
        "stdlib naive": _dt((2024, 3, 31, 2, 30), None, "stdlib"),
        "stdlib zoneinfo": _dt(
            (2024, 10, 27, 2, 30), {"type": "ZoneInfo", "key": "Europe/Berlin"}, "stdlib", 1
        ),
        "stdlib utc": _dt((2024, 6, 1, 12), {"type": "timezone", "offset_us": 0}, "stdlib"),
        "stdlib offset": _dt(
            (2024, 6, 1, 12), {"type": "timezone", "offset_us": -16200000000}, "stdlib"
        ),
        "stdlib named offset": _dt(
            (2024, 6, 1, 12), {"type": "timezone", "offset_us": 3600000000, "name": "CET"}, "stdlib"
        ),
        "stdlib date": {"kind": "date", "class": "stdlib", "fields": [2024, 3, 31]},
        "pendulum date": {"kind": "date", "class": "pendulum", "fields": [2024, 10, 27]},
        "pydantic date": {"kind": "date", "class": "pydantic", "fields": [2024, 3, 31]},
        "pydantic date leap": {"kind": "date", "class": "pydantic", "fields": [2024, 2, 29]},
        "stdlib time": {"kind": "time", "class": "stdlib", "fields": [12, 0, 0, 0]},
        "duration": {"kind": "duration", "class": "pendulum", "days": 1},
        "list": [2024, 1, 1],
        "dict": {"year": 2024},
    }
    for name, value in objects.items():
        for tz in (None, "Europe/Berlin", "America/Santiago"):
            for maxtime in (False, True):
                case.call(
                    f"{name}, in {tz}, maxtime {maxtime}",
                    _ctx("Asia/Tokyo"),
                    value,
                    None,
                    tz,
                    None,
                    maxtime,
                )
    case.call("pendulum aware, to naive", _ctx(), objects["pendulum aware"], None, "UTC", True)
    case.call("pydantic aware, as string", _ctx(), objects["pydantic aware"], True, "UTC")
    for value in (
        0,
        1,
        -1,
        1698784800,
        2**31,
        -62135596800,
        -62135596801,
        253402300799,
        253402300800,
        1.5,
        -1.5,
        1e-7,
        -5e-7,
        1698784800.123456,
        1e12,
        1e17,
        1e300,
        -1e300,
        float("nan"),
        float("inf"),
        float("-inf"),
        True,
        False,
    ):
        case.call(f"timestamp {value!r}", _ctx(), value, None, "Europe/Berlin")
    # `pendulum.timezone(int)` is `fixed_timezone(int)`: `timedelta(seconds=offset)` raises
    # beyond a C int of days, and the trace messages format the date-time, whose
    # `utcoffset()` raises for an offset of a day or more.
    for offset in (0, 3600, -3600, 86399, -86399, 86400, -86400, 432000, 2**31, 2**62, -(2**63)):
        values = (
            "2024-01-01",
            "2024-01-01T10:00:00+02:00",
            "12:30",
            0,
            "garbage",
            [2024],
            "1.1.2024",
        )
        for value in values:
            case.call(f"int zone {offset}, {value!r}", _ctx(), value, None, offset)
        for value in ("2024-01-01", 0):
            case.call(f"int zone {offset}, {value!r} naive", _ctx(), value, None, offset, True)
            case.call(f"int zone {offset}, {value!r} as YYYY", _ctx(), value, "YYYY", offset)

    # Strings: the formats tried in order, the special values and the parsers after them.
    strings = (
        "2024-10-13",
        "13/10/24",
        "13/10/2024",
        "10-13-2024",
        "1.7.2024",
        "2024.10.13",
        "13 Oct 2024",
        "13 October 2024",
        "13 oct 2024",
        "2024-10-13 15:30:00",
        "2024-10-13T15:30:00",
        "2024-02-29",
        "2023-02-29",
        "2024-13-01",
        "31/12/99",
        "1/1/24",
        "2024-10-13 15:30",
        "2024-10-13T15:30:00.5",
        "2024-10-13T15:30:00,5",
        "2024-10-13 15:30:00.123456789",
        "2024-10-13T15:30:00+02:00",
        "2024-10-13T15:30:00-0130",
        "2024-10-13T15:30:00 +02:00",
        "2024-10-13T15:30Z",
        "2024-10-13T15Z",
        "20241013",
        "20241013T153000",
        "2024-W41",
        "2024-W41-7",
        "2024W417",
        "2024-287",
        "2024287",
        "2024-10",
        "202410",
        "2024",
        "15:30",
        "T15:30",
        "15:30:45.5",
        "P1D",
        "PT1H",
        "P1Y2M3DT4H5M6S",
        "2024-10-13/2024-10-14",
        "2024-10-13T00:00/P1D",
        "P1D/2024-10-14",
        "now",
        "today",
        "infinity",
        "INFINITY",
        "Infinity",
        "-infinity",
        "1698784800",
        "1698784800.5",
        "1e9",
        "  1698784800  ",
        "1_000",
        "nan",
        "inf",
        "-inf",
        "abc",
        "",
        " ",
        "Oct 13 2024",
        "October 13, 2024 3pm",
        "13.10.2024 15:30",
        "Sun, 13 Oct 2024 15:30:00 +0200",
        "Sun Oct 13 15:30:00 2024",
        "2024/10/13",
        "2024:10:13",
        "2024-10-13 3:30 PM",
        "2024-10-13 15:30:00 CET",
        "2024-10-13 15:30:00 UTC",
        "2024-10-13 15:30:00 EST",
        "10/13/2024",
        "13-10-2024",
        "24-10-13",
        "0001-01-01",
        "9999-12-31",
        "9999-12-31T23:59:59",
        "0000-01-01",
        "2024-10-13T24:00:00",
        "2024-10-13T15:60:00",
        "2024-03-31 02:30:00",
        "2024-10-27 02:30:00",
        "1 hour",
        "tomorrow",
        "2024-10-13 Europe/Berlin",
        "2024-10-13T15:30:00+24:00",
        "2024-10-13T15:30:00+23:59",
    )
    for value in strings:
        for tz in (None, "Europe/Berlin"):
            case.call(f"string {value!r} in {tz}", _ctx("America/New_York"), value, None, tz)
    # Zones of in_timezone.
    for tz in (
        "utc",
        "UTC",
        "Etc/UTC",
        "Z",
        "Mars/Base",
        "+02:00",
        "",
        "local",
        "europe/berlin",
        "Europe//Berlin",
        "/etc/localtime",
        "../etc",
        "Europe",
        "zone.tab",
    ):
        case.call(f"in_timezone {tz!r}", _ctx(), "2024-10-13T15:30:00", None, tz)
    case.call("in_timezone object", _ctx(), "2024-10-13T15:30:00", None, _zone("Asia/Tokyo"))
    # Offsets with seconds, as Berlin had before 1893.
    for value in (
        "1880-01-01T00:53:28+00:53:28",
        "1880-01-01T00:53:28.5-00:53:28",
        "1880-01-01T00:53:28+23:59:59",
        "1880-01-01T00:53:28+00:53:60",
        "1880-01-01T00:53:28+24:00:00",
    ):
        case.call(f"offset with seconds {value}", _ctx("America/New_York"), value, None, "UTC")
    # as_string.
    for as_string in (True, False, "UTC", "utc", "Utc", "YYYY-MM-DD HH:mm:ss", "", "iso"):
        for value in ("2024-10-13T15:30:00.5", "2024-01-01"):
            for tz in ("UTC", "Europe/Berlin"):
                case.call(f"as_string {as_string!r} {value} in {tz}", _ctx(), value, as_string, tz)
    for token in FORMAT_TOKENS:
        value, tz = "2024-02-29T00:05:07.123456Z", "UTC"
        case.call(f"format {token!r} {value} in {tz}", _ctx(), value, token, tz)
    for value, tz in (
        ("2024-02-29T00:05:07.123456Z", "UTC"),
        ("2024-12-31T13:45:59.5+00:00", "Asia/Kathmandu"),
        ("2027-01-03T23:00:00-05:00", "America/St_Johns"),
        ("1999-10-31T12:00:00Z", "Europe/Dublin"),
        ("2024-07-04T00:00:00.000001Z", "Pacific/Chatham"),
    ):
        fmt = "|".join(FORMAT_TOKENS)
        case.call(f"format all tokens {value} in {tz}", _ctx(), value, fmt, tz)
    # Wall times around transitions.
    for zone in SPECIAL_ZONES:
        for trans in _transitions(zone, 2010, 2030)[:2]:
            for shift in (-3600, -1, 0, 1, 1800, 3600):
                wall = datetime.datetime.fromtimestamp(trans + shift, datetime.timezone.utc)
                for offset in sorted({_offset_at(zone, trans - 1), _offset_at(zone, trans)}):
                    local = (wall + datetime.timedelta(seconds=offset)).replace(tzinfo=None)
                    value = local.isoformat(sep=" ")
                    label = f"wall {value} in {zone}"
                    if any(c["label"] == label for c in case._calls):
                        continue
                    case.call(label, _ctx(zone), value, None, None)
    for key in ("UTC\x00x", "\x00", "Europe/\x00Berlin", "Europe\x00/Berlin", "Nope\x00/x/y"):
        case.call(f"in_timezone with NUL {key!r}", _ctx(), 0, None, key)
    return case


def _offset_at(zone: str, t: int) -> int:
    dt = datetime.datetime.fromtimestamp(t, zoneinfo.ZoneInfo(zone))
    return _us(dt.utcoffset()) // 1_000_000


def _transitions(zone: str, first_year: int, last_year: int) -> list[int]:
    """UTC instants (seconds) where the offset or the DST offset of ``zone`` changes."""
    tz = zoneinfo.ZoneInfo(zone)
    start = _seconds(datetime.datetime(first_year, 1, 1, tzinfo=datetime.timezone.utc))
    end = _seconds(datetime.datetime(last_year + 1, 1, 1, tzinfo=datetime.timezone.utc))

    def state(t: int) -> tuple[Any, ...]:
        dt = datetime.datetime.fromtimestamp(t, tz)
        return (dt.utcoffset(), dt.dst(), dt.tzname())

    found = []
    step = 6 * 3600
    t = start
    previous = state(t)
    while t < end:
        current = state(t + step)
        if current != previous:
            lo, hi = t, t + step
            while hi - lo > 1:
                mid = (lo + hi) // 2
                if state(mid) == previous:
                    lo = mid
                else:
                    hi = mid
            found.append(hi)
        previous = current
        t += step
    return found


def _to_time_case(tests: types.ModuleType) -> Case:
    tz: Any
    case = _case(
        "datetimeutil/to_time",
        to_time,
        "akkudoktoreos.utils.datetimeutil:to_time with the inputs of tests/test_datetimeutil.py "
        "and every input type, zone argument, to_naive and as_string.",
    )
    berlin = _tz("Europe/Berlin")
    values: dict[str, Any] = {}
    for row in _marks(tests.TestTimeParsing.test_parse_time_string_valid):
        values[row["input_str"]] = row["input_str"]
    for row in _marks(tests.TestTimeParsing.test_parse_time_string_invalid):
        values[row["input_str"]] = row["input_str"]
    for text in (
        "2026-01-15T23:45",
        "2026-01-15 23:45:10Z",
        "2026-07-15T23:45+05:00",
        "T10:00",
        "10:00:00Z",
        "noon",
        "10:00 pm",
        "1:2:3",
        "25",
        "-1",
        "12.75",
        "3.14159",
        "1.2.3",
        "23:59:59.9999999",
        "14:30 Europe/Berlinx",
        "14:30 utc+2",
        "14:30 UTC+02:00",
        "14:30 GMT-1",
        "14:30 CET",
        "14:30 IST",
        "14:30 America/Argentina/Buenos_Aires",
        "0:00",
        "08:00:00.000001+01:00",
        "  14:30  ",
        "2:30 pm",
        "14H30",
        "2026-03-29T02:30",
        "2026-10-25T02:30",
    ):
        values[text] = text
    values.update(
        {
            "int 0": 0,
            "int 23": 23,
            "int 24": 24,
            "int -1": -1,
            "float 14.5": 14.5,
            "float 23.999999": 23.999999,
            "float 0.1": 0.1,
            "float 24.0": 24.0,
            "float -0.5": -0.5,
            "tuple ()": {"kind": "tuple", "items": []},
            "tuple (14,)": {"kind": "tuple", "items": [14]},
            "tuple (14, 30)": {"kind": "tuple", "items": [14, 30]},
            "tuple (14, 30, 15)": {"kind": "tuple", "items": [14, 30, 15]},
            "tuple (14, 30, 15, 5, 9)": {"kind": "tuple", "items": [14, 30, 15, 5, 9]},
            "tuple (25,)": {"kind": "tuple", "items": [25]},
            # pendulum.time raises TypeError or OverflowError for these items, so to_time
            # raises "Invalid time value: ... of type" from them.
            "tuple ('a',)": {"kind": "tuple", "items": ["a"]},
            "tuple (1.5,)": {"kind": "tuple", "items": [1.5]},
            "tuple (14, None)": {"kind": "tuple", "items": [14, None]},
            "tuple (14, 'x')": {"kind": "tuple", "items": [14, "x"]},
            "tuple (True,)": {"kind": "tuple", "items": [True]},
            "tuple (2**40,)": {"kind": "tuple", "items": [2**40]},
            "tuple (14, -(2**63))": {"kind": "tuple", "items": [14, -(2**63)]},
            "stdlib time": {"kind": "time", "class": "stdlib", "fields": [14, 30, 0, 5]},
            "stdlib time aware": {
                "kind": "time",
                "class": "stdlib",
                "fields": [14, 30, 0, 0],
                "tz": {"type": "timezone", "offset_us": 3600000000},
            },
            "pendulum time": {"kind": "time", "class": "pendulum", "fields": [14, 30, 0, 0]},
            "pendulum time berlin": {
                "kind": "time",
                "class": "pendulum",
                "fields": [14, 30, 0, 0],
                "tz": berlin,
            },
            "pendulum time fixed": {
                "kind": "time",
                "class": "pendulum",
                "fields": [14, 30, 0, 0],
                "tz": {"type": "FixedTimezone", "offset": 3600},
            },
            "eos time": {"kind": "time", "class": "eos", "fields": [8, 15, 0, 0]},
            "eos time utc": {
                "kind": "time",
                "class": "eos",
                "fields": [8, 15, 0, 0],
                "tz": _tz("UTC"),
            },
            "pendulum datetime": _dt((2024, 6, 1, 14, 30), berlin),
            "pendulum datetime naive": _dt((2024, 6, 1, 14, 30)),
            "stdlib datetime naive": _dt((2024, 6, 1, 14, 30), None, "stdlib"),
            "stdlib datetime zoneinfo": _dt(
                (2024, 6, 1, 14, 30), {"type": "ZoneInfo", "key": "Asia/Tokyo"}, "stdlib"
            ),
            "stdlib datetime utc": _dt(
                (2024, 6, 1, 14, 30), {"type": "timezone", "offset_us": 0}, "stdlib"
            ),
            "stdlib datetime offset": _dt(
                (2024, 6, 1, 14, 30), {"type": "timezone", "offset_us": 7200000000}, "stdlib"
            ),
            "stdlib datetime named": _dt(
                (2024, 6, 1, 14, 30),
                {"type": "timezone", "offset_us": 19800000000, "name": "IST"},
                "stdlib",
            ),
            "pendulum date": {"kind": "date", "class": "pendulum", "fields": [2024, 6, 1]},
            "none": None,
            "list": [14, 30],
        }
    )
    for name, value in values.items():
        for tz in (None, "Europe/Berlin", "UTC"):
            case.call(f"{name!s} in {tz}", _ctx("America/New_York"), value, tz)
    for name in (
        "14:30",
        "2:30 PM EST",
        "pendulum time berlin",
        "stdlib datetime offset",
        "int 23",
    ):
        value = values[name]
        case.call(f"{name} naive", _ctx("Asia/Tokyo"), value, "Asia/Tokyo", True)
        for as_string in (True, "HH:mm", "h:mm A ZZ", "HH:mm:ss.SSSSSS Z z", ""):
            case.call(
                f"{name} as_string {as_string!r}",
                _ctx("Asia/Tokyo"),
                value,
                "Asia/Tokyo",
                False,
                as_string,
            )
            case.call(
                f"{name} naive as_string {as_string!r}",
                _ctx("Asia/Tokyo"),
                value,
                "Asia/Tokyo",
                True,
                as_string,
            )
    for tz in (
        "Mars/Base",
        "utc",
        _zone("Asia/Tokyo"),
        {"kind": "zone", "tz": {"type": "FixedTimezone", "offset": 3600}},
        5,
    ):
        case.call(f"zone {tz!r}", _ctx(), "14:30", tz)
    for local in ("UTC", "America/New_York", "Europe/Berlin", "Australia/Lord_Howe"):
        for text in ("2026-01-15T23:45", "2026-07-15T23:45Z", "14:30 PST"):
            case.call(f"{text} local {local}", _ctx(local), text)
    case.call(
        "clock on a DST day",
        _ctx("Europe/Berlin", 1711846800000000),
        "2:30 PM EST",
        "Europe/Berlin",
    )
    case.call(
        "clock on a fall-back day",
        _ctx("Europe/Berlin", 1729994400000000),
        "02:30 UTC",
        "Europe/Berlin",
    )
    return case


def _to_duration_case(tests: types.ModuleType) -> Case:
    as_string: Any
    case = _case(
        "datetimeutil/to_duration",
        to_duration,
        "akkudoktoreos.utils.datetimeutil:to_duration with the inputs of "
        "tests/test_datetimeutil.py and every input type and as_string option. Strings that "
        "pendulum or dateutil parse depend on the clock (ctx.now).",
    )
    values: dict[str, Any] = {}
    for test in (
        "test_to_duration_valid",
        "test_as_string_true_iso8601",
        "test_as_string_pandas",
        "test_invalid_inputs_raise",
    ):
        for row in _marks(getattr(tests.TestToDuration, test)):
            value = row["input_value"]
            values[repr(value)] = (
                describe(value)
                if not isinstance(value, (list, tuple, dict))
                else (
                    {"kind": "tuple", "items": list(value)} if isinstance(value, tuple) else value
                )
            )
    for text in (
        "90 seconds",
        "75 seconds",
        "15 minutes",
        "7200 seconds",
        "30 minutes",
        "5 minutes",
        "1 hour 1 hour",
        "900.0 seconds",
        "1.5 hours",
        "2 Days",
        "1 DAY",
        "10",
        "2024",
        "0",
        "1 hour ago",
        "PT15M",
        "P1DT2H",
        "P1Y",
        "P1M",
        "P2W",
        "PT0.5S",
        "P1.5D",
        "PT1.25H",
        "2024-01-01",
        "12:00",
        "14:30:15.5",
        "noon",
        "seconds",
        "1 days",
        "3 weeks",
        "1 minute 30 seconds",
        "  2 hours  ",
        "a" * 400,
        "b" * 350,
        "1 hour " * 40,
        "-1 hour",
        "1e3 seconds",
        "now",
        "2024-06-15T10:00:00Z",
        "99999999999999999999 hours",
        "3000000000 hours",
        "-3000000000 minutes",
        "1" * 100 + " hours",
        "0.999999999999999999999999999999 hours",
        "2024-01-01/2024-01-02",
        "2024-03-31/2024-01-01",
        "2024-01-31/2024-03-01",
        "2020-02-29/2024-02-28",
        "2024-01-01/2023-12-31",
        "12:00/14:00",
        "T12:00/T13:00",
        "12:00/2024-01-01",
        "2024-01-01/12:00",
        "12:00/PT1H",
        "PT1H/12:00",
        "2024-01-01T10:00/12:00",
        "2024-01-01/P1Y",
        "P1M/2024-01-01",
        "2024-01-01T00:00Z/P1M",
        "2024-01-01T00:00/2024-01-01T00:00Z",
        # Every unit, separators and what is left over.
        "1 week 1 day",
        "2 weeks, 3 days and 4 hrs",
        "1 hr 5 mins 7 secs",
        "3h20m10s",
        "1.5h",
        "0.1 h 0.2 h 0.3 h 1.7 s",
        "1 min 1 sec",
        "2 Weeks",
        "and",
        "",
        "   ",
        "+90",
        "-90",
        "-90.5",
        "+ 90",
        "90.",
        ".5 hours",
        "5. hours",
        "1..5 hours",
        "5 hours.",
        "1 hour; 5 minutes",
        "1 hour 5",
        "hours 5",
        "5 fortnights",
        "5 h\u00bd",
        "1_0 hours",
        "\u0663 hours",
        "inf hours",
        "nan hours",
        "T02:30",
        "2:30",
        "123:30",
        "02:60",
        "02:30:15,25",
        "02:30:60",
        "\u0660\u0662:30",
        "P1D/2024-01-01",
        "Pfoo",
        "p1d",
        "P",
        "PT",
    ):
        values[repr(text)] = text
    values.update(
        {
            "int 0": 0,
            "int -60": -60,
            "float 0.5": 0.5,
            "float 1e-7": 1e-7,
            "float nan": float("nan"),
            "float inf": float("inf"),
            "bool": True,
            "int big": 10**15,
            "timedelta": {
                "kind": "duration",
                "class": "timedelta",
                "days": 1,
                "seconds": 5,
                "microseconds": 7,
            },
            "timedelta negative": {
                "kind": "duration",
                "class": "timedelta",
                "days": -1,
                "seconds": 86399,
            },
            "duration months": {
                "kind": "duration",
                "class": "pendulum",
                "days": 3,
                "months": 2,
                "years": 1,
            },
            "pydantic duration": {"kind": "duration", "class": "pydantic", "seconds": 5400},
            "list floats": [0.5, 1.5, 2.5, 3.5],
            "list fractional day": [1.5, 0, 0, 0],
            "list negative fractional day": [-0.75, 0, 0, 0],
            "list str seconds": [1, 2, 3, "4"],
            "list str days": ["1", 0, 0, 0],
            "list None days": [None, 0, 0, 0],
            "list None hours": [0, None, 0, 0],
            "list str minutes": [0, 0, "x", 0],
            "list list days": [[1], 0, 0, 0],
            "list tuple days": [{"kind": "tuple", "items": [1]}, 0, 0, 0],
            "list bool": [True, False, True, 0],
            # timedelta.__new__ converts each component before it checks the next.
            "list inf seconds None minutes": [0, 0, None, float("inf")],
            "list nan seconds None minutes": [0, 0, None, float("nan")],
            "list inf hours None minutes": [0, float("inf"), None, 0],
            "list inf days None minutes": [float("inf"), 0, None, 0],
            "list inf minutes None hours": [0, None, float("inf"), 0],
            "list inf days": [float("inf"), 0, 0, 0],
            "list inf seconds str hours": [0, "x", 0, float("inf")],
            "list nan days str seconds": [float("nan"), 1, 2, "3"],
            "list datetime days": [_dt((2024, 1, 1), _tz("UTC")), 0, 0, 0],
            "list timedelta hours": [
                0,
                {"kind": "duration", "class": "timedelta", "days": 1},
                0,
                0,
            ],
            "list None everywhere": [None, None, None, None],
            "list five": [1, 2, 3, 4, 5],
            "tuple negative": {"kind": "tuple", "items": [0, -1, 0, 0]},
        }
    )
    for name, value in values.items():
        for as_string in (None, True, "human", "pandas", "{S} {M} {H} {f}"):
            case.call(f"{name} as {as_string!r}", _ctx(), value, as_string)
    for as_string in (False, 123, "", "{x}", "{S:>5}", "{{S}}", "Total: {S}s"):
        case.call(f"as_string {as_string!r}", _ctx(), "5 minutes", as_string)
    for now in (1711846800000000, 1729994400000000, 1709164800000000):
        case.call(f"'1 hour' at clock {now}", _ctx("UTC", now), "1 hour", None)
        case.call(f"'2 hours' at clock {now}", _ctx("UTC", now), "2 hours", True)
    return case


FORMAT_NAMES = (
    "S",
    "M",
    "H",
    "f",
    "",
    "0",
    "1",
    "x",
    "S ",
    "\u0663",
    "99999999999999999999",
    "S]",
    "S.real",
    "S.imag",
    "S.numerator",
    "S.denominator",
    "S.__doc__",
    "f.__doc__",
    "S.__class__",
    "f.__class__",
    "S.__class__.__name__",
    "S.__class__.__qualname__",
    "S.__class__.__module__",
    "S.__class__.__doc__",
    "S.__class__.zz",
    "S.__class__.mro",
    "S.__class__[0]",
    "S.zz",
    "f.zz",
    "S.bit_length.__name__",
    "S.bit_length.__qualname__",
    "S.bit_length.__self__",
    "S.bit_length.__module__",
    "S.bit_length.__objclass__",
    "S.bit_length.zz",
    "S.bit_length[0]",
    "S.__add__.__qualname__",
    "S.__add__.__self__",
    "S.__add__.__module__",
    "S.__add__.zz",
    "S.__add__[x]",
    "S.__str__.__qualname__",
    "S.__init__.__qualname__",
    "S.from_bytes.__self__",
    "S.__new__.__self__.__name__",
    "f.maketrans.__self__",
    "f.upper.__qualname__",
    "f.__getattribute__.__qualname__",
    "f[0]",
    "f[3]",
    "f[99]",
    "f[a]",
    "f[]",
    "f[\u0663]",
    "f[99999999999999999999]",
    "f[0]x",
    "f[0",
    "f[0][0]",
    "f[0].upper.__name__",
    "S[0]",
    "S[a]",
    "S.",
    "S..real",
    "S.real.",
    "S.real.real",
    "f.__class__.__name__",
)
FORMAT_CONVERSIONS = ("", "", "", "!r", "!s", "!a", "!x", "! ", "!\u20ac", "!", "!r!")
FORMAT_FILLS = ("", "", "", " ", "*", "0", "\u00e9", "<", "=")
FORMAT_ALIGNS = ("", "", "<", ">", "=", "^")
FORMAT_SIGNS = ("", "", "", "+", "-", " ")
FORMAT_WIDTHS = (
    "",
    "",
    "",
    "0",
    "1",
    "5",
    "8",
    "12",
    "05",
    "010",
    "\u0665",
    "{M}",
    "99999999999999999999",
)
FORMAT_GROUPS = ("", "", "", ",", "_", ",_", "_,")
FORMAT_PRECISIONS = ("", "", "", ".0", ".1", ".2", ".6", ".15", ".", ".{H}", ".3000000000")
FORMAT_TYPES = (
    "",
    "",
    "b",
    "c",
    "d",
    "e",
    "E",
    "f",
    "F",
    "g",
    "G",
    "n",
    "o",
    "s",
    "x",
    "X",
    "%",
    "\u00e9",
    "r",
    "y",
    " ",
    "ss",
)
FORMAT_LITERALS = ("", "", "", "x", " ", "{{", "}}", "}", "{", "\u00e9", "Total: ", "{}", "{0}")
FORMAT_INPUTS = (300, 0, -5400, 1, 59, 3600, 86399, 1114112, 10**12, 86399999999999, 1.5, "1 day")
FORMAT_SMALL_INPUTS = (300, 0, -5400, 59, 3600, 7200)


def _format_string(rng: np.random.Generator) -> str:
    """One format string for ``to_duration``, drawn from the parts of the mini-language."""

    def pick(options: tuple[str, ...]) -> str:
        return options[int(rng.integers(len(options)))]

    text = pick(FORMAT_LITERALS)
    for _ in range(int(rng.integers(1, 3))):
        spec = (
            pick(FORMAT_FILLS) + pick(FORMAT_ALIGNS) if rng.random() < 0.5 else pick(FORMAT_ALIGNS)
        )
        spec += pick(FORMAT_SIGNS) + ("z" if rng.random() < 0.1 else "")
        spec += ("#" if rng.random() < 0.2 else "") + pick(FORMAT_WIDTHS) + pick(FORMAT_GROUPS)
        spec += pick(FORMAT_PRECISIONS) + pick(FORMAT_TYPES)
        if rng.random() < 0.05:
            spec += "{S:{M}}"
        field = "{" + pick(FORMAT_NAMES) + pick(FORMAT_CONVERSIONS)
        if spec or rng.random() < 0.2:
            field += ":" + spec
        field += "}" if rng.random() < 0.97 else ""
        text += field + pick(FORMAT_LITERALS)
    return text


def _valid_format_string(rng: np.random.Generator) -> str:
    """A format string whose fields are mostly valid: the parts fit the type of the value."""

    def pick(options: tuple[str, ...]) -> str:
        return options[int(rng.integers(len(options)))]

    text = pick(("", "", "Total: ", "x", "{{", "\u00e9 "))
    for _ in range(int(rng.integers(1, 4))):
        is_int = rng.random() < 0.75
        name = pick(("S", "M", "H", "S.real", "S.numerator")) if is_int else pick(("f", "f[0]"))
        fill_align = pick(("", "", "<", ">", "^", "=", "*<", "*^", "0=", "\u00e9>", "0>", " ^"))
        if not is_int:
            fill_align = fill_align.replace("=", "<")
        spec = fill_align
        if is_int:
            kind = pick(("", "d", "b", "o", "x", "X", "n", "c", "e", "E", "f", "F", "g", "G", "%"))
            if kind != "c":
                spec += pick(("", "", "+", "-", " "))
            if kind in "bodxXefgEFG%" and kind and rng.random() < 0.3:
                spec += "#"
            spec += pick(("", "", "0", "1", "6", "9", "13", "020", "{H}"))
            if kind in ("", "d", "e", "f", "g", "E", "F", "G", "%"):
                spec += pick(("", "", ",", "_"))
            elif kind in "boxX":
                spec += pick(("", "", "_"))
            if kind in "efgEFG%" and kind:
                spec += pick(("", ".0", ".1", ".3", ".10", ".17"))
            spec += kind
        else:
            spec += pick(("", "", "1", "8", "20", "{H}")) + pick(("", "", ".0", ".3", ".{H}"))
            spec += pick(("", "s"))
        conversion = pick(("", "", "", "", "!s", "!r", "!a"))
        if conversion and is_int:
            spec = spec.rstrip("bcdoxXneEfFgG%")
            spec = spec.replace("=", "<").replace("#", "").replace(",", "").replace("_", "")
            spec = spec.replace("+", "").replace("-", "").lstrip(" ")
        text += "{" + name + conversion + (":" + spec if spec else "") + "}"
        text += pick(("", " ", "s", "}}", " / "))
    return text


def _to_duration_format_case() -> Case:
    case = _case(
        "datetimeutil/to_duration_format",
        to_duration,
        "akkudoktoreos.utils.datetimeutil:to_duration with as_string a format string: "
        f"3000 strings drawn with numpy default_rng({SEED} + 7) from the parts of str.format "
        "(field names, lookups, conversions, fill, align, sign, z, #, width, grouping, "
        "precision, type, nested fields), 2000 strings whose parts fit the type of the value, "
        "and a fixed list. Strings whose result shows a "
        "memory address (str() of a bound method) are left out.",
    )
    rng = np.random.default_rng(SEED + 7)
    fixed = [
        "{S:010,d}",
        "{H:010,d}",
        "{f:08}",
        "{",
        "}",
        "{S!}",
        "{S!}}",
        "{S!r",
        "{S!",
        "{S:{M:{H}}}",
        "{S:,n}",
        "{S:.2c}",
        "{S:z}",
        "{f:z}",
        "{S:zf}",
        "{S:c}",
        "{S:%}",
        "{S:#.0f}",
        "{S:#g}",
        "{S:.0g}",
        "{S:e}",
        "{S:010,.1f}",
        "{S:_x}",
        "{S:,x}",
        "{S:_c}",
        "{S:,_}",
        "{S:_,}",
        "{f:<5.2}",
        "{}{}",
        "{}{0}",
        "{0}{}",
        "{S:{}}",
        "{S:{0}}",
        "{x[}",
        "{f:=}",
        "{f: }",
        "{S:\u0665>\u0663}",
        "{S:{{}}}",
        "{S:}}}",
        "{S:a{M}b}",
    ]
    strings: list[str] = []
    while len(strings) < 5000:
        text = _format_string(rng) if len(strings) < 3000 else _valid_format_string(rng)
        if text not in strings and text not in fixed:
            strings.append(text)
    count = 0
    for index, text in enumerate(fixed + strings):
        # A nested field as width or precision stays small: the result has that many characters.
        pool = (
            FORMAT_SMALL_INPUTS if any(f in text for f in ("{M}", "{H}", "{S:{")) else FORMAT_INPUTS
        )
        inputs = pool if index < len(fixed) else (pool[index % len(pool)],)
        for value in inputs:
            try:
                result = to_duration(_ctx(), value, text)
            except Exception:  # noqa: BLE001 - exceptions are recorded by the case
                result = None
            if isinstance(result, str) and (
                " at 0x" in result
                or not result.isprintable()
                and any(0xD800 <= ord(c) <= 0xDFFF for c in result)
            ):
                continue
            case.call(f"{count} {value!r} as {text!r}", _ctx(), value, text)
            count += 1
    # A NUL as conversion is parse_field's "no conversion". A width near 2**63 raises
    # MemoryError from the size of the result alone (a separator as well, but CPython
    # counts its 2**61 groups first, which does not end in a test).
    for value, text in (
        (0, "{S!\x00}"),
        (1, "{S!\x00:02d}"),
        (1, "{S!\x00x}"),
        (1, "{S!\x00!r}"),
        (1, "{S:09223372036854775807d}"),
        (1, "{S:9223372036854775807d}"),
        (1, "{S:>9223372036854775807}"),
        (1, "{S:x>4611686018427387904}"),
        (1, "{f:09223372036854775807}"),
        (1, "{S:09223372036854775808d}"),
        (1, "{S:0=9223372036854775807x}"),
    ):
        case.call(f"{value!r} as {text!r}", _ctx(), value, text)
    return case


def _to_timezone_case(tests: types.ModuleType) -> Case:
    case = _case(
        "datetimeutil/to_timezone",
        to_timezone,
        "akkudoktoreos.utils.datetimeutil:to_timezone: UTC offsets, locations (tzfpy 2.2.0), "
        "date-times of each tzinfo class (pandas Timestamps of tests/test_datetimeutil.py as "
        "the datetime they hold) and the local zone.",
    )
    offsets: list[Any] = []
    for test in ("test_to_timezone_utc_offset", "test_to_timezone_utc_offset_without_zone"):
        offsets += [row["utc_offset"] for row in _marks(getattr(tests.TestToTimezone, test))]
    offsets += [0.0, -0.0, 1, 1.0, 24, -24, 24.5, 12, -14, 13, 0.5, "2", None, float("nan"), True]
    for offset in offsets:
        for as_string in (True, False):
            case.call(f"offset {offset!r} {as_string}", _ctx(), offset, None, as_string)
    for lat, lon in (
        (40.7128, -74.0060),
        (52.52, 13.405),
        (100.0, 200.0),
        (0.0, 0.0),
        (90.0, 0.0),
        (-90.0, 180.0),
        (51.4779, -0.0015),
        (48.2, 16.37),
        (35.0, 139.0),
        (float("nan"), 0.0),
    ):
        for as_string in (True, False):
            case.call(
                f"location {lat}, {lon} {as_string}",
                _ctx(),
                None,
                {"kind": "tuple", "items": [lat, lon]},
                as_string,
            )
    case.call("location of three", _ctx(), None, {"kind": "tuple", "items": [1.0, 2.0, 3.0]}, True)
    dts: dict[str, Any] = {}
    for test in ("test_to_timezone_date_time", "test_to_timezone_date_time_without_zone"):
        for i, row in enumerate(_marks(getattr(tests.TestToTimezone, test))):
            dts[f"{test} {i}"] = describe(row["date_time"])
    dts.update(
        {
            "fixed": _dt((2024, 1, 1), {"type": "FixedTimezone", "offset": 7200}),
            "fixed named": _dt(
                (2024, 1, 1), {"type": "FixedTimezone", "offset": 7200, "name": "Europe/Berlin"}
            ),
            "fixed half": _dt((2024, 1, 1), {"type": "FixedTimezone", "offset": 1800}),
            "utc": _dt((2024, 1, 1), _tz("UTC")),
            "etc gmt": _dt((2024, 1, 1), _tz("Etc/GMT")),
            "zulu": _dt((2024, 1, 1), {"type": "ZoneInfo", "key": "Zulu"}),
            "named timezone": _dt(
                (2024, 1, 1), {"type": "timezone", "offset_us": 0, "name": "Asia/Tokyo"}, "stdlib"
            ),
            "naive": _dt((2024, 1, 1)),
        }
    )
    for name, value in dts.items():
        for as_string in (True, False):
            case.call(f"date_time {name} {as_string}", _ctx(), None, None, as_string, value)
    for local in ("UTC", "Etc/GMT", "GMT", "Europe/Berlin", "Etc/Zulu"):
        for as_string in (True, False):
            case.call(f"local {local} {as_string}", _ctx(local), None, None, as_string)
    return case


def _wall_case() -> Case:
    case = _case(
        "datetimeutil/to_wall_datetime",
        to_wall_datetime,
        "akkudoktoreos.utils.datetimeutil:to_wall_datetime: datetime objects of every class "
        "with and without zone, dates, strings and numbers.",
    )
    fixed = {"type": "FixedTimezone", "offset": 3600}
    values: dict[str, Any] = {
        "text": "2026-01-15T07:00",
        "text with offset": "2026-01-15T07:00:00+05:00",
        "timestamp": 1768460400,
        "bad text": "soon",
        "list": [1],
    }
    for cls in ("stdlib", "pendulum", "pydantic"):
        values[f"{cls} naive"] = _dt((2026, 1, 15, 7), None, cls)
        values[f"{cls} naive in a gap"] = _dt((2026, 3, 29, 2, 30, 0, 5), None, cls)
        values[f"{cls} naive repeated"] = _dt((2026, 10, 25, 2, 30), None, cls, 1)
        values[f"{cls} aware"] = _dt(
            (2026, 1, 15, 7),
            {"type": "ZoneInfo", "key": "Asia/Tokyo"} if cls == "stdlib" else fixed,
            cls,
        )
        values[f"{cls} date"] = {"kind": "date", "class": cls, "fields": [2026, 7, 1]}
    for label, value in values.items():
        for zone in (None, "Europe/Berlin", "UTC"):
            case.call(f"{label} in {zone}", _ctx("America/New_York"), value, zone)
    case.call("zone object", _ctx(), values["stdlib naive"], _zone("Asia/Tokyo"))
    case.call("bad zone", _ctx(), values["stdlib naive"], "Mars/Base")
    return case


def _compare_case(tests: types.ModuleType) -> Case:
    case = _case(
        "datetimeutil/compare_datetimes",
        compare_datetimes,
        "akkudoktoreos.utils.datetimeutil:compare_datetimes with the inputs of "
        "tests/test_datetimeutil.py, folds, naive values and tolerances.",
    )
    pairs: list[tuple[str, Any, Any]] = []
    for test in (
        "test_compare_datetimes_equal",
        "test_compare_datetimes_lt",
        "test_compare_datetimes_gt",
    ):
        for i, row in enumerate(_marks(getattr(tests, test))):
            pairs.append((f"{test} {i}", describe(row["dt1"]), describe(row["dt2"])))
    ny = _tz("America/New_York")
    pairs += [
        ("fold 0 vs fold 1", _dt((2024, 11, 3, 1, 30), ny), _dt((2024, 11, 3, 1, 30), ny, fold=1)),
        ("gap", _dt((2024, 3, 10, 2, 30), ny), _dt((2024, 3, 10, 7, 30), _tz("UTC"))),
        (
            "zoneinfo vs pendulum",
            _dt((2024, 11, 3, 1, 30), {"type": "ZoneInfo", "key": "America/New_York"}, "stdlib", 1),
            _dt((2024, 11, 3, 6, 30), _tz("UTC")),
        ),
        (
            "fixed vs zone",
            _dt((2024, 6, 1, 12), {"type": "FixedTimezone", "offset": 7200}),
            _dt((2024, 6, 1, 12), _tz("Europe/Berlin")),
        ),
        ("naive vs aware", _dt((2024, 6, 1, 12)), _dt((2024, 6, 1, 12), _tz("UTC"))),
        ("naive vs naive", _dt((2024, 6, 1, 12)), _dt((2024, 6, 1, 13))),
        (
            "microseconds",
            _dt((2024, 6, 1, 12, 0, 0, 999999), _tz("UTC")),
            _dt((2024, 6, 1, 12, 0, 1), _tz("UTC")),
        ),
        (
            "before 1970",
            _dt((1969, 12, 31, 23, 59, 59, 500000), _tz("UTC")),
            _dt((1970, 1, 1), _tz("UTC")),
        ),
    ]
    for label, a, b in pairs:
        for tolerance in (
            None,
            0,
            3600,
            -1,
            1.9,
            {"kind": "duration", "class": "pendulum", "seconds": 7200},
            # Python ints have no limit: tolerances beyond 64 bits.
            "9" * 100,
            "-" + "9" * 40,
            1e25,
            -1e25,
        ):
            case.call(f"{label}, tolerance {tolerance!r}", _ctx(), a, b, tolerance)
            case.call(f"{label} reversed, tolerance {tolerance!r}", _ctx(), b, a, tolerance)
    # int() reads the C string up to a NUL, checks it for junk, then the number of digits,
    # then whether the NUL ended the text.
    label, a, b = pairs[0]
    for digits, rest in (
        (4301, "x"),
        (4301, "\x00"),
        (4301, "\x00x"),
        (4300, "\x00"),
        (1, "\x00"),
        (4301, " "),
        (4301, "_"),
    ):
        tolerance = "9" * digits + rest
        case.call(f"{label}, tolerance '9' * {digits} + {rest!r}", _ctx(), a, b, tolerance)
    return case


def _small_cases(tests: types.ModuleType) -> list[Case]:
    hours = _case(
        "datetimeutil/hours_in_day",
        hours_in_day,
        "akkudoktoreos.utils.datetimeutil:hours_in_day on days with and without DST changes.",
    )
    for row in _marks(tests.test_hours_in_day):
        local = row["local_timezone"]
        with _context(_ctx(local)):
            value = describe(dtu.to_datetime(row["date"], in_timezone=row["in_timezone"]))
        hours.call(f"test_hours_in_day {row['date']} local {local}", _ctx(local), value)
    for zone in SPECIAL_ZONES:
        for trans in _transitions(zone, 2011, 2025)[:6]:
            day = datetime.datetime.fromtimestamp(trans, zoneinfo.ZoneInfo(zone))
            value = _dt((day.year, day.month, day.day, 12), _tz(zone))
            hours.call(f"{zone} {day.date()}", _ctx(zone), value)
    hours.call("now", _ctx("Europe/Berlin", 1711846800000000))
    hours.call("naive", _ctx(), _dt((2024, 3, 31)))
    hours.call("fixed", _ctx(), _dt((2024, 3, 31), {"type": "FixedTimezone", "offset": 3600}))

    start = _case(
        "datetimeutil/start_of_day",
        start_of_day,
        "akkudoktoreos.utils.datetimeutil:start_of_day, also where midnight is skipped or repeated.",
    )
    for zone in SPECIAL_ZONES:
        for trans in _transitions(zone, 2011, 2025)[:6]:
            day = datetime.datetime.fromtimestamp(trans, zoneinfo.ZoneInfo(zone))
            for hour in (0, 1, 12, 23):
                start.call(
                    f"{zone} {day.date()} {hour}h",
                    _ctx(),
                    _dt((day.year, day.month, day.day, hour, 15), _tz(zone)),
                )
    start.call("naive", _ctx(), _dt((2024, 3, 31, 12)))
    start.call("fixed", _ctx(), _dt((2024, 3, 31, 12), {"type": "FixedTimezone", "offset": -3600}))

    iso_date = _case(
        "datetimeutil/to_iso_date", to_iso_date, "akkudoktoreos.utils.datetimeutil:to_iso_date."
    )
    for value in (
        "2024-02-29",
        "2023-02-29",
        "20240229",
        "2024-W09-4",
        "2024-060",
        "2024-02-29T00:00",
        "2024-2-29",
        "",
        " 2024-02-29",
        "２０２４-02-29",
        "0000-01-01",
        "9999-12-31",
        {"kind": "date", "class": "stdlib", "fields": [2024, 2, 29]},
        {"kind": "date", "class": "pydantic", "fields": [2024, 2, 29]},
        _dt((2024, 2, 29), None, "stdlib"),
        _dt((2024, 2, 29), _tz("UTC")),
        5,
    ):
        iso_date.call(f"{value!r}", _ctx(), value)

    aware = _case(
        "datetimeutil/to_aware_iso_datetime",
        to_aware_iso_datetime,
        "akkudoktoreos.utils.datetimeutil:to_aware_iso_datetime.",
    )
    for value in (
        "2024-10-27T00:30:00Z",
        "2024-10-27T02:30:00+01:00",
        "2024-10-27T02:30:00",
        "2024-10-27 02:30:00.5+0100",
        "2024-10-27T02:30Z",
        "2024-10-27",
        "20241027T003000Z",
        "2024-10-27T02:30:00+01:00:30",
        "2024-10-27T02:30:00Z+01:00",
        "bad",
        _dt((2024, 10, 27, 2, 30), _tz("Europe/Berlin"), fold=1),
        _dt((2024, 10, 27, 2, 30), None, "stdlib"),
        _dt((2024, 10, 27, 2, 30), {"type": "timezone", "offset_us": 3600000000}, "stdlib"),
    ):
        for tz in ("Europe/Berlin", "UTC", "Mars/Base"):
            aware.call(f"{value!r} in {tz}", _ctx(), value, tz)

    iso = _case(
        "datetimeutil/duration_to_iso8601",
        duration_to_iso8601,
        "akkudoktoreos.utils.datetimeutil:duration_to_iso8601.",
    )
    for seconds in (
        0,
        1,
        59,
        60,
        61,
        3600,
        3661,
        86400,
        90061,
        -1,
        -86401,
        0.5,
        1e-6,
        86399.999999,
        10**9,
    ):
        iso.call(
            f"seconds {seconds!r}",
            _ctx(),
            {"kind": "duration", "class": "pendulum", "seconds": seconds},
        )
    iso.call("months", _ctx(), {"kind": "duration", "class": "pendulum", "months": 2, "days": 1})
    iso.call(
        "timedelta", _ctx(), {"kind": "duration", "class": "timedelta", "days": 2, "seconds": 7}
    )

    parse = _case(
        "datetimeutil/parse_time_string",
        parse_time_string,
        "akkudoktoreos.utils.datetimeutil:_parse_time_string with the inputs of tests/test_datetimeutil.py and more.",
    )
    texts: list[Any] = []
    for test in (
        "test_parse_time_string_valid",
        "test_parse_time_string_invalid",
        "test_parse_time_string_with_timezone",
        "test_roundtrip_to_string",
    ):
        for row in _marks(getattr(tests.TestTimeParsing, test)):
            texts.append(row.get("input_str", row.get("time_str")))
    texts += [
        "  14:30  ",
        "2:30 pm",
        "14H30",
        "08:00:00.000001+01:00",
        "12:00 AM UTC",
        "0:00 AM",
        "13:00 PM",
        "12 PM",
        "0PM",
        "14:30:60",
        "14:30:45.1234567",
        "14.",
        ".5",
        "1.5.5",
        "14 30 45 99",
        "14-30-61",
        "14 3a",
        "1",
        "123",
        "12345",
        "1234567",
        "٣:٣٠",
        "14:30 Z",
        "14:30 utc",
        "14:30 UTC+5",
        "14:30 UTC+05:30",
        "14:30 GMT+1",
        "14:30 +2400",
        "14:30 +05:30:00",
        "14:30 Europe/Paris",
        "14:30 Etc/GMT+1",
        "14:30 abcd",
        "14:30 ABCDE",
        "14:30 america/new_york",
        "14:30 America/Argentina/Buenos_Aires",
        "UTC",
        "14:30UTC",
        "2:30PM",
        "2 : 30",
        "14:3",
        "1:30:00 PM PDT",
        "23.9999999999",
        "23.5 UTC",
        "-1.5",
        "14:30 +0530",
        "14:30 -08",
        "14:30 MSK",
        "24:00:00",
        "23:59:60",
        "23:59:59.999999",
        "24:00",
        "24H00",
        "2400",
        "240000",
        "24",
        "960",
    ]
    for text in dict.fromkeys(texts):
        parse.call(repr(text), _ctx("Europe/Berlin"), text)

    instant = _case(
        "datetimeutil/parse_iso_instant",
        parse_iso_instant,
        "akkudoktoreos.utils.datetimeutil:_parse_iso_instant.",
    )
    for text in (
        "2024-10-13T15:30:00Z",
        "2024-10-13T15:30:00.250+02:00",
        "20241013T153000Z",
        "2024-10-13T15:30:00.1234567Z",
        "2024-10-13T15:30:00+24:00",
        "2024-10-13T15:30:00+23:59",
        "2024-10-13T15:30:00-00:00",
        "2024-13-13T15:30:00Z",
        "2024-02-30T15:30:00Z",
        "2024-10-13T24:00:00Z",
        "2024-10-13T15:30:60Z",
        "0000-01-01T00:00:00Z",
        "9999-12-31T23:59:59.999999-01:00",
        "0001-01-01T00:00:00+01:00",
        "2024-10-13t15:30:00z",
        "2024-10-13T15:30:00+0200",
        "20241013T153000+0200",
        "2024-10-13T15:30Z",
        "２０２４-10-13T15:30:00Z",
        " 2024-10-13T15:30:00Z",
        "2024-10-13T15:30:00.Z",
        "2024-10-27T02:30:00+01:00",
        "2024-10-27T00:30:00Z",
    ):
        instant.call(repr(text), _ctx(), text)

    names = _case(
        "datetimeutil/timezone_names",
        timezone_names,
        "akkudoktoreos.utils.datetimeutil:_canonicalize_tz_name and _is_timezone_name.",
    )
    for name in (
        "UTC",
        "utc",
        "GMT",
        "z",
        "Z",
        "Etc/UTC",
        "etc/gmt+0",
        "Etc/GMT0",
        "Etc/Greenwich",
        "Etc/Universal",
        "etc/zulu",
        "Etc/GMT+1",
        "Europe/Berlin",
        "europe/berlin",
        "Mars/Base",
        "",
        None,
        5,
        "Europe",
        "zone.tab",
        "/etc/localtime",
        "../x",
        "Europe//Berlin",
        "UCT",
        "Factory",
        "posixrules",
        "EST5EDT",
        "localtime",
        "right/UTC",
        "Africa/__init__.py",
    ):
        names.call(repr(name), _ctx(), name)
    return [hours, start, iso_date, aware, iso, parse, instant, names]


def _time_cases(tests: types.ModuleType) -> list[Case]:
    args: Any
    validate = _case(
        "datetimeutil/time_validate",
        time_validate,
        "akkudoktoreos.utils.datetimeutil:Time._validate (the pydantic validator).",
    )
    utc = _tz("UTC")
    eos = lambda f, tz=None: {"kind": "time", "class": "eos", "fields": list(f), "tz": tz}  # noqa: E731
    for name, value in {
        "string": "14:30",
        "string tz": "14:30 Europe/Berlin",
        "string offset": "08:00:00.5+01:00",
        "bad": "noonish",
        "none": None,
        "int": 9,
        "float": 9.75,
        "eos": eos((8, 0, 0, 0)),
        "pendulum": {"kind": "time", "class": "pendulum", "fields": [8, 0, 0, 0], "tz": utc},
        "stdlib": {"kind": "time", "class": "stdlib", "fields": [8, 0, 0, 0]},
        "datetime": _dt((2024, 1, 1, 8), _tz("Asia/Tokyo")),
        "tuple": {"kind": "tuple", "items": [8, 30]},
        "dict": {"hour": 8},
    }.items():
        for local in ("UTC", "Europe/Berlin"):
            validate.call(f"{name} local {local}", _ctx(local), value)

    serialize = _case(
        "datetimeutil/time_serialize",
        time_serialize,
        "akkudoktoreos.utils.datetimeutil:Time._serialize (the pydantic serializer).",
    )
    for name, value in {
        "naive": eos((8, 5, 3, 7)),
        "utc": eos((8, 5, 3, 0), utc),
        "etc utc": eos((8, 5, 3, 0), _tz("Etc/UTC")),
        "berlin": eos((23, 59, 59, 999999), _tz("Europe/Berlin")),
        "fixed": eos((8, 0, 0, 0), {"type": "FixedTimezone", "offset": 3600}),
        "fixed negative": eos((8, 0, 0, 0), {"type": "FixedTimezone", "offset": -34200}),
        "fixed named": eos((8, 0, 0, 0), {"type": "FixedTimezone", "offset": 3600, "name": "CET"}),
        "timezone": eos((8, 0, 0, 0), {"type": "timezone", "offset_us": 3600000000}),
        "none": None,
        # Outside the annotation: Python calls value.format, which only pendulum has.
        "stdlib naive": {"kind": "time", "class": "stdlib", "fields": [2, 30, 10, 123]},
        "stdlib utc": {"kind": "time", "class": "stdlib", "fields": [2, 30, 10, 123], "tz": utc},
        "pendulum naive": {"kind": "time", "class": "pendulum", "fields": [1, 2, 3, 4]},
        "pendulum utc": {"kind": "time", "class": "pendulum", "fields": [1, 2, 0, 0], "tz": utc},
    }.items():
        serialize.call(name, _ctx(), value)

    method = _case(
        "datetimeutil/time_method",
        time_method,
        "Methods of akkudoktoreos.utils.datetimeutil:Time: the constructor, repr, str, ==, hash, "
        "in_timezone, to_utc, to_local, replace_timezone, format_user_friendly, now, parse, "
        "is_naive, is_aware.",
    )
    values = {
        "naive": eos((14, 30, 15, 0)),
        "utc": eos((14, 30, 15, 0), utc),
        "berlin": eos((23, 30, 0, 0), _tz("Europe/Berlin")),
        "tokyo": eos((0, 30, 0, 5), _tz("Asia/Tokyo")),
    }
    for name, value in values.items():
        for local in ("UTC", "America/New_York"):
            for m, args in (
                ("repr", []),
                ("str", []),
                ("to_utc", []),
                ("to_local", []),
                ("is_naive", []),
                ("is_aware", []),
                ("in_timezone", ["Europe/Berlin"]),
                ("in_timezone", [_zone("Asia/Kathmandu")]),
                ("replace_timezone", ["Asia/Tokyo"]),
                ("replace_timezone", [None]),
                ("format_user_friendly", []),
                ("format_user_friendly", [True]),
                ("format_user_friendly", [True, False]),
                ("format_user_friendly", [False, True]),
                ("eq", [values["utc"]]),
                ("eq", [values["naive"]]),
                ("eq", [values["berlin"]]),
                ("eq", [{"kind": "time", "class": "pendulum", "fields": [14, 30, 15, 0]}]),
                ("eq", ["14:30"]),
                ("hash", [values["utc"]]),
                ("hash", [values["naive"]]),
                ("hash", [values["berlin"]]),
                ("hash", [values["tokyo"]]),
                ("hash", [eos((16, 30, 15, 0), _tz("Europe/Berlin"))]),
                ("hash", [eos((20, 15, 15, 0), _tz("Asia/Kathmandu"))]),
                # Otherwise equal to "utc": only the second, only the microsecond.
                ("hash", [eos((14, 30, 16, 0), utc)]),
                ("hash", [eos((14, 30, 15, 1), utc)]),
            ):
                method.call(f"{name} {m} {args!r} local {local}", _ctx(local), value, m, args)
    # in_timezone arguments outside the annotation: pendulum._safe_timezone, then replace.
    zone_arg: Any
    for zone_arg in (
        None,
        1,
        1.5,
        -3.5,
        True,
        False,
        float("nan"),
        float("inf"),
        30,
        [],
        {"kind": "tuple", "items": []},
        {},
        "local",
        "",
        "UTC",
        _dt((2024, 1, 1), None, "stdlib"),
        {"kind": "date", "class": "stdlib", "fields": [2024, 1, 1]},
        {"kind": "time", "class": "stdlib", "fields": [1, 0, 0, 0]},
        {"kind": "duration", "class": "timedelta", "days": 1},
        {"kind": "zone", "tz": {"type": "timezone", "offset_us": 0, "name": "UTC"}},
        {"kind": "zone", "tz": {"type": "timezone", "offset_us": 7_200_000_000, "name": "X"}},
    ):
        for name in ("naive", "utc", "berlin"):
            method.call(
                f"{name} in_timezone {zone_arg!r}", _ctx(), values[name], "in_timezone", [zone_arg]
            )
    for args in (
        [14, 30, None],
        [14, 30, "Europe/Berlin"],
        [14, 30, 0, 0, _zone("Asia/Tokyo")],
        [14, 30, {"kind": "zone", "tz": {"type": "ZoneInfo", "key": "Asia/Tokyo"}}],
        [14, 30, {"kind": "zone", "tz": {"type": "FixedTimezone", "offset": 3600}}],
        [14, 30, {"kind": "zone", "tz": {"type": "timezone", "offset_us": 0}}],
        [eos((9, 0, 0, 0), utc), None],
        [25, 0, None],
        [14, 30, "Mars/Base"],
    ):
        method.call(f"new {args!r}", _ctx(), None, "new", args)
    for args in (["14:30"], ["2:30 PM EST"], ["bad"]):
        method.call(f"parse {args!r}", _ctx(), None, "parse", args)
    for args in ([None], ["Europe/Berlin"], [_zone("Asia/Tokyo")]):
        method.call(f"now {args!r}", _ctx("Europe/Berlin"), None, "now", args)
    return [validate, serialize, method]


def _datetime_method_case() -> Case:
    case = _case(
        "datetimeutil/datetime_method",
        datetime_method,
        "pendulum 3.3.0 DateTime operations EOS uses: add and subtract across DST, start_of and "
        "end_of every unit, diff and subtraction (Interval), adding durations, in_timezone, "
        "naive, format, to_iso8601_string, timestamps, offsets, comparisons, str and repr.",
    )
    values = {}
    values["Europe/Berlin gap"] = _dt((2024, 3, 31, 2, 30), _tz("Europe/Berlin"))
    values["Europe/Berlin fold"] = _dt((2024, 10, 27, 2, 30), _tz("Europe/Berlin"), fold=1)
    values["Europe/Berlin leap"] = _dt((2024, 2, 29, 23, 59, 59, 999999), _tz("Europe/Berlin"))
    values["America/Santiago gap"] = _dt((2024, 9, 7, 23, 30), _tz("America/Santiago"))
    values["Australia/Lord_Howe fold"] = _dt(
        (2024, 4, 7, 1, 45), _tz("Australia/Lord_Howe"), fold=1
    )
    values["Europe/Dublin fold"] = _dt((2024, 10, 27, 1, 30), _tz("Europe/Dublin"), fold=1)
    values["UTC leap"] = _dt((2024, 2, 29, 23, 59, 59, 999999), _tz("UTC"))
    values["fixed"] = _dt((2024, 1, 31, 12), {"type": "FixedTimezone", "offset": -18000})
    values["naive"] = _dt((2024, 1, 31, 12))
    values["stdlib tz"] = _dt((2024, 1, 31, 12), {"type": "ZoneInfo", "key": "Europe/Berlin"})
    values["min"] = _dt((1, 1, 1), _tz("UTC"))
    values["max"] = _dt((9999, 12, 31, 23, 59, 59, 999999), _tz("UTC"))
    ops: list[tuple[str, list[Any]]] = []
    for units in (
        {"hours": 1},
        {"days": 1},
        {"weeks": 1},
        {"months": 1},
        {"years": 1},
        {"minutes": 90},
        {"seconds": 3600.5},
        {"microseconds": 1},
        {"months": -13},
        {"years": 1, "months": 1, "days": 1, "hours": 1},
        {"seconds": -0.0000015},
        {"minutes": 1e6},
        {"years": 8000},
    ):
        ops += [("add", [units]), ("subtract", [units])]
    for unit in (
        "second",
        "minute",
        "hour",
        "day",
        "week",
        "month",
        "year",
        "decade",
        "century",
        "quarter",
    ):
        ops += [("start_of", [unit]), ("end_of", [unit])]
    ops += [
        ("plus", [{"kind": "duration", "class": "timedelta", "seconds": 5400}]),
        ("plus", [{"kind": "duration", "class": "pendulum", "days": 1, "seconds": 1}]),
        ("plus", [{"kind": "duration", "class": "pendulum", "months": 1}]),
        ("minus", [{"kind": "duration", "class": "pendulum", "seconds": 3600}]),
        ("minus", [{"kind": "duration", "class": "timedelta", "days": 1}]),
        ("minus", [_dt((2024, 3, 30, 12), _tz("Europe/Berlin"))]),
        ("minus", [_dt((2023, 1, 31, 23, 59), _tz("UTC"))]),
        ("minus", [_dt((2025, 12, 31, 12), _tz("Asia/Tokyo"))]),
        ("minus", [_dt((2024, 1, 31, 12), None, "stdlib")]),
        ("diff", [_dt((2024, 11, 1), _tz("Europe/Berlin"))]),
        ("diff", [_dt((2020, 2, 29, 13), _tz("UTC")), False]),
        ("in_timezone", ["Asia/Kathmandu"]),
        ("in_timezone", ["UTC"]),
        ("in_timezone", [_zone("Europe/Berlin")]),
        ("in_timezone", [5]),
        ("in_timezone", [-3.5]),
        ("naive", []),
        ("to_iso8601_string", []),
        ("isoformat", []),
        ("int_timestamp", []),
        ("float_timestamp", []),
        ("timestamp", []),
        ("offset", []),
        ("timezone_name", []),
        ("is_dst", []),
        ("utcoffset", []),
        ("dst", []),
        ("tzname", []),
        ("str", []),
        ("repr", []),
        ("date", []),
        ("time", []),
        ("eq", [_dt((2024, 10, 27, 1, 30), _tz("UTC"))]),
        ("eq", [_dt((2024, 10, 27, 2, 30), _tz("Europe/Berlin"))]),
        ("lt", [_dt((2024, 10, 27, 1, 30), _tz("UTC"))]),
        ("format", ["YYYY-MM-DD HH:mm:ss.SSSSSS ZZ z"]),
        ("format", ["dddd, Do MMMM YYYY, h:mm a"]),
        ("replace", [None]),
    ]
    calendar_ops = {"add", "subtract", "start_of", "end_of"}
    calendar_only = {"Europe/Berlin leap", "America/Santiago gap", "Europe/Dublin fold", "UTC leap"}
    for name, value in values.items():
        for op, args in ops:
            if op == "replace" or (name in calendar_only and op not in calendar_ops):
                continue
            case.call(f"{name} {op} {args!r}", _ctx(), value, op, args)
    # Durations with fields at 64 bits (see _operations_case).
    for name, duration in (
        ("milliseconds 10**16", {"kind": "duration", "class": "pendulum", "milliseconds": 10**16}),
        (
            "months -2**63",
            {
                "kind": "duration",
                "class": "pendulum",
                "years": 758085372892173354,
                "months": -(2**63),
                "days": 30,
            },
        ),
    ):
        for start in (_dt((2000, 1, 1)), _dt((2000, 1, 1), _tz("UTC"))):
            label = f"{start['tz']} plus duration {name}"
            case.call(label, _ctx(), start, "plus", [duration])
    # The signature microseconds 10**19 of milliseconds=10**16, cancelled by the seconds or
    # minutes so the sum is in range: add_duration carries them into seconds, minutes,
    # hours and days, after it chose elapsed time (no days, weeks, months or years) over
    # the calendar. Across the Berlin DST change the two give other instants.
    for zone in ("Europe/Berlin", "UTC", None):
        start = _dt((2024, 3, 30, 12), _tz(zone) if zone else None)
        for text, seconds in (
            ("-10**13", -(10**13)),
            ("-10**13+86400", -(10**13) + 86400),
            ("-10**13+86401", -(10**13) + 86401),
            ("-10**13+86400.0", -(10**13) + 86400.0),
            ("1.0", 1.0),
        ):
            duration = {
                "kind": "duration",
                "class": "pendulum",
                "milliseconds": 10**16,
                "seconds": seconds,
            }
            label = f"{zone} plus milliseconds 10**16 seconds {text}"
            case.call(label, _ctx(), start, "plus", [duration])
    intmax = 2**63 - 1
    cancelled = {
        "kind": "duration",
        "class": "pendulum",
        "milliseconds": 10**16,
        "seconds": intmax,
        "minutes": -(intmax + 10**13) // 60,
    }
    case.call(
        "UTC plus milliseconds 10**16 seconds 2**63-1 minutes cancelling",
        _ctx(),
        _dt((2024, 1, 1), _tz("UTC")),
        "plus",
        [cancelled],
    )
    _mixed_class_calls(case)
    return case


def _mixed_class_calls(case: Case) -> None:
    """Subtraction, diff and comparisons of date-times of different classes.

    pendulum's ``DateTime.__sub__`` and ``__rsub__`` convert an operand that is not an
    instance of the class of the other one: a naive one with ``pendulum.naive`` (fold 1),
    an aware one with ``instance`` of that class, which normalizes a nonexistent time. A
    plain pendulum operand of a pydantic-extra-types left side is converted, a pydantic
    operand of a pendulum left side is not (a subclass instance).
    """
    berlin = _tz("Europe/Berlin")
    kiritimati = _tz("Pacific/Kiritimati")
    groups: dict[str, list[tuple[tuple[int, ...], Optional[dict[str, Any]], int]]] = {
        "Berlin": [
            ((2024, 3, 31, 2, 45), berlin, 0),
            ((2024, 3, 31, 2, 15), berlin, 1),
            ((2024, 3, 31, 3, 45), berlin, 0),
            ((2024, 10, 27, 2, 30), berlin, 0),
            ((2024, 10, 27, 2, 30), berlin, 1),
        ],
        "Kiritimati": [
            ((1994, 12, 31, 22, 59, 59), kiritimati, 1),
            ((1994, 12, 31, 1, 0, 59, 1), kiritimati, 0),
            ((1995, 1, 1, 0, 30), kiritimati, 0),
        ],
        "naive": [
            ((2024, 3, 31, 2, 45), None, 0),
            ((2024, 10, 27, 2, 30), None, 1),
            ((2024, 10, 27, 2, 30), None, 0),
        ],
    }
    classes = ("stdlib", "pendulum", "pydantic")
    for group, values in groups.items():
        for i, (fields_a, tz_a, fold_a) in enumerate(values):
            for j, (fields_b, tz_b, fold_b) in enumerate(values):
                if i == j:
                    continue
                for cls_a in classes:
                    for cls_b in classes:
                        a = _dt(fields_a, tz_a, cls_a, fold_a)
                        b = _dt(fields_b, tz_b, cls_b, fold_b)
                        label = f"mixed {group} {i} {cls_a} {j} {cls_b}"
                        ops = (
                            ("minus", "eq", "lt")
                            if cls_a == "stdlib"
                            else ("minus", "diff", "eq", "lt")
                        )
                        for op in ops:
                            case.call(f"{label} {op}", _ctx(), a, op, [b])
    for cls_a in classes:
        for cls_b in classes:
            a = _dt((2024, 3, 31, 2, 45), berlin, cls_a)
            b = _dt((2024, 3, 31, 2, 45), None, cls_b)
            case.call(f"mixed aware {cls_a} naive {cls_b} minus", _ctx(), a, "minus", [b])
            case.call(f"mixed naive {cls_b} aware {cls_a} minus", _ctx(), b, "minus", [a])


FROM_FORMAT_TOKENS = (
    "Mo MMMM MMM MM M Do DDDo DDDD DDD DD D dddd ddd dd do d eo e EEEE EEE EE E wo ww w Wo WW W "
    "Qo Q YYYY YY Y ggggg gggg gg GGGGG GGGG GG a A hh h HH H kk k mm m ss s SSSSSSS SSSSSS "
    "SSSSS SSSS SSS SS S x X zz z ZZ Z LTS LT LLLL LLL LL L"
).split()
FROM_FORMAT_READ = (
    "YYYY YY Q MMMM MMM MM M Do DDDD DDD DD D dddd ddd dd d E HH H hh h mm m ss s "
    "SSSSSS SSSSS SSSS SSS SS S a A X x ZZ Z z"
).split()
FROM_FORMAT_LITERALS = (
    "-",
    " ",
    ":",
    "/",
    ".",
    "T",
    ",",
    "[",
    "]",
    "\\",
    "[]",
    "|",
    "(",
    "\n",
    "p",
    "o",
)


def _from_format_case() -> Case:
    case = _case(
        "datetimeutil/from_format",
        from_format,
        "pendulum 3.3.0 from_format (English locale, tz UTC): a fixed list, then 1500 formats "
        f"drawn with numpy default_rng({SEED} + 9) from the tokens pendulum reads, "
        "all tokens of _TOKENS (also those it refuses) and literal text with brackets, backslashes and a newline. Each is "
        "read on what pendulum's format writes for four date-times, on that text with a digit "
        "changed and on a drawn string.",
    )
    rng = np.random.default_rng(SEED + 9)
    fixed: list[tuple[str, str]] = [
        ("2024-01-01 03", "YYYY-MM-DD hh"),
        ("2024-01-01 13", "YYYY-MM-DD hh"),
        ("2024", "Y"),
        ("2024-01-01 03 pm", "YYYY-MM-DD hh a"),
        ("2024-01-01 12 am", "YYYY-MM-DD hh a"),
        ("2024-01-01 03 PM", "YYYY-MM-DD hh A"),
        ("2024-01-01 13:00 pm", "YYYY-MM-DD HH:mm a"),
        ("2024-01-01 13 pm", "YYYY-MM-DD HH a"),
        ("2024-01-01 14 pm", "YYYY-MM-DD HH a"),
        ("pm", "a"),
        ("2024-01-01 example", "YYYY-MM-DD [example]"),
        ("2024-01-01 x", "YYYY-MM-DD [x]"),
        ("2024", "[]YYYY"),
        ("\\2024", "[]YYYY"),
        ("2024 2024", "YYYY YYYY"),
        ("2024\n2024", "YYYY\nYYYY"),
        ("1700000000", "X"),
        ("1700000000.5", "X"),
        ("-1700000000.25", "X"),
        ("1700000000123", "x"),
        ("0.000001", "X"),
        ("99999999999999999999", "X"),
        ("-99999999999999999999", "X"),
        ("1" * 400, "X"),
        ("12345678901234567.5", "X"),
        ("3", "Q"),
        ("0", "Q"),
        ("2024 4", "YYYY Q"),
        ("2024 060", "YYYY DDDD"),
        ("2023 366", "YYYY DDD"),
        ("2024 0", "YYYY DDD"),
        ("Monday", "dddd"),
        ("2024-06 Sun", "YYYY-MM ddd"),
        ("7", "E"),
        ("0", "E"),
        ("9", "d"),
        ("12th March 2024", "Do MMMM YYYY"),
        ("+05:30", "Z"),
        ("+0530", "Z"),
        ("Z", "Z"),
        ("+05", "ZZ"),
        ("+99:99", "Z"),
        ("Europe/Berlin", "z"),
        ("Mars/Base", "z"),
        ("123456789", "SSSSSS"),
        ("9" * 30, "SSSS"),
        ("1", "S"),
        ("24", "Mo"),
        ("1", "e"),
        ("1", "k"),
        ("10", "SSSSSSS"),
        ("x", "LT"),
        ("2024-01-01", "YYYY-MM-DD"),
        ("\u0662\u0660\u0662\u0664", "YYYY"),
        ("24", "YY"),
        ("69", "YY"),
        (" 5", "DD"),
        (" ", "D"),
        ("", "["),
        ("x", "["),
        ("", "\\"),
        ("12", "MM\\]"),
        ("1-2", "M-D"),
        ("2024-01-01T10:20:30", "YYYY-MM-DDTHH:mm:ss"),
    ]
    samples = [
        pendulum.datetime(2024, 6, 15, 10, 20, 30, 123456),
        pendulum.datetime(1999, 12, 31, 23, 59, 59, 999999, tz="Europe/Berlin"),
        pendulum.datetime(2024, 2, 29, 0, 5, 7, 80, tz="Asia/Kathmandu"),
        pendulum.datetime(1, 1, 1),
    ]
    formats: list[str] = []
    while len(formats) < 1500:
        parts = rng.integers(1, 6)
        text = ""
        for _ in range(parts):
            draw = rng.random()
            if draw < 0.5:
                text += FROM_FORMAT_READ[rng.integers(len(FROM_FORMAT_READ))]
            elif draw < 0.65:
                text += FROM_FORMAT_TOKENS[rng.integers(len(FROM_FORMAT_TOKENS))]
            else:
                text += FROM_FORMAT_LITERALS[rng.integers(len(FROM_FORMAT_LITERALS))]
        if text not in formats:
            formats.append(text)

    def mutate(text: str) -> str:
        digits = [i for i, c in enumerate(text) if c.isdigit()]
        if not digits:
            return text + "1"
        i = digits[rng.integers(len(digits))]
        return text[:i] + str(rng.integers(10)) + text[i + 1 :]

    calls: list[tuple[str, str]] = list(fixed)
    for fmt in formats:
        texts: list[str] = []
        for sample in samples:
            with contextlib.suppress(Exception):  # pendulum's format refuses some tokens
                texts.append(sample.format(fmt))
        if texts:
            texts.append(mutate(texts[0]))
        texts.append("".join(str(rng.integers(10)) for _ in range(rng.integers(1, 9))))
        for text in dict.fromkeys(texts):
            calls.append((text, fmt))
    for index, (text, fmt) in enumerate(calls):
        case.call(f"{index} {text!r} as {fmt!r}", _ctx(), text, fmt)
    return case


def _datetime_limits_case() -> Case:
    case = _case(
        "datetimeutil/datetime_method_limits",
        datetime_method,
        "pendulum 3.3.0 DateTime.add and subtract at the limits of 64-bit ints and floats "
        "(the OverflowError texts of the compiled is_leap, of timedelta and of the date "
        "range), fractional days and weeks, adding durations of fractional days, and next "
        "and previous with every day of the week, None, invalid days and keep_time.",
    )
    big, small = 2**63 - 1, -(2**63)
    values = {
        "UTC": _dt((2024, 1, 1), _tz("UTC")),
        "Europe/Berlin": _dt((2024, 3, 30, 2, 30), _tz("Europe/Berlin")),
        "naive": _dt((2024, 1, 31, 12)),
        "max": _dt((9999, 12, 30), _tz("UTC")),
        "min": _dt((1, 1, 2), _tz("UTC")),
    }
    ops: list[tuple[str, list[Any]]] = []
    for units in (
        {"years": big},
        {"years": small},
        {"years": 2**31},
        {"years": -(2**31)},
        {"years": 2**31 - 2025},
        {"years": -2024},
        {"months": big},
        {"months": small},
        {"months": 12 * 2**31},
        {"weeks": big},
        {"weeks": small},
        {"days": big},
        {"days": small},
        {"days": 999999999},
        {"hours": big},
        {"hours": small},
        {"minutes": big},
        {"minutes": small},
        {"seconds": big},
        {"seconds": small},
        {"microseconds": big},
        {"microseconds": small},
        {"days": big, "seconds": float("nan")},
        {"days": 1e300},
        {"days": float("nan")},
        {"days": float("inf")},
        {"days": -float("inf")},
        {"seconds": float("nan")},
        {"hours": 1e300},
        {"weeks": 0.5},
        {"weeks": -0.25},
        {"days": 1.5},
        {"days": -0.75},
        {"days": 1e-7},
        {"days": 0.0},
        {"weeks": 1e17},
        {"years": 1, "days": 0.5},
    ):
        ops += [("add", [units]), ("subtract", [units])]
    for duration in (
        {"days": 1.5},
        {"days": -0.75},
        {"weeks": 0.5},
        {"weeks": 1.25, "days": -0.5},
        {"days": 1, "hours": 0.5},
    ):
        ops.append(("plus", [{"kind": "duration", "class": "pendulum", **duration}]))
        ops.append(("minus", [{"kind": "duration", "class": "pendulum", **duration}]))
    for method in ("next", "previous"):
        for day in (None, -1, 0, 1, 3, 6, 7, big):
            ops += [(method, [day]), (method, [day, True])]
    for name, value in values.items():
        for op, args in ops:
            case.call(f"{name} {op} {args!r}", _ctx(), value, op, args)
    return case


STRFTIME_CONVERSIONS = "aAbBcCdDeFgGhHIjklmMnpPrRStTuUVwWxXyYzZ%+EOfiJKLNoqQv:1 \t"
STRFTIME_PREFIXES = (
    "",
    "_",
    "-",
    "0",
    "^",
    "#",
    "^#",
    "5",
    "_5",
    "-5",
    "05",
    "^10",
    "#3",
    "E",
    "O",
    "_E",
    "^O",
    "0E",
    "-0_",
)
STRFTIME_LITERALS = ("-", " ", ":", "T", "é", "€", "日本", "😀", "\0", "%%", "%", "abc", "\n")


def _utcoffset_text(offset: Optional[datetime.timedelta], sep: str) -> str:
    """``format_utcoffset`` of ``_datetimemodule.c``."""
    if offset is None:
        return ""
    sign = "+"
    if offset.days < 0:
        sign = "-"
        offset = -offset
    hours, rest = divmod(offset.seconds, 3600)
    minutes, seconds = divmod(rest, 60)
    if offset.microseconds:
        return f"{sign}{hours:02d}{sep}{minutes:02d}{sep}{seconds:02d}.{offset.microseconds:06d}"
    if seconds:
        return f"{sign}{hours:02d}{sep}{minutes:02d}{sep}{seconds:02d}"
    return f"{sign}{hours:02d}{sep}{minutes:02d}"


def _wrapped_format(value: Any, fmt: str) -> str:
    """The format that ``wrap_strftime`` passes to ``time.strftime``."""
    aware = isinstance(value, (datetime.datetime, datetime.time))
    out, start, i = [], 0, 0
    while True:
        i = fmt.find("%", i)
        if i < 0 or i + 1 >= len(fmt):
            break
        end, ch = i, fmt[i + 1]
        i += 2
        if ch == "z":
            text = _utcoffset_text(value.utcoffset() if aware else None, "")
        elif ch == ":" and fmt[i : i + 1] == "z":
            i += 1
            text = _utcoffset_text(value.utcoffset() if aware else None, ":")
        elif ch == "Z":
            text = ((value.tzname() if aware else None) or "").replace("%", "%%")
        elif ch == "f":
            text = f"{getattr(value, 'microsecond', 0):06d}"
        else:
            continue
        out += [fmt[start:end], text]
        start = i
    return "".join(out) + fmt[start:]


def _strftime_ported(value: Any, fmt: str) -> bool:
    """False when glibc would read state the port does not hold.

    That is ``%s`` (``mktime`` in the process zone) and a ``%Z`` that reaches glibc on a
    value whose ``dst()`` is not None (glibc's ``tzname`` of its last ``localtime``).
    """
    isdst = isinstance(value, datetime.datetime) and value.dst() is not None
    text = _wrapped_format(value, fmt)
    i = 0
    while i < len(text):
        if text[i] != "%":
            i += 1
            continue
        j = i + 1
        run_end = j
        while run_end < len(text) and "\x00" < text[run_end] < "\x80":
            run_end += 1
        while j < run_end and text[j] in "_-0^#":
            j += 1
        while j < run_end and text[j].isdigit():
            j += 1
        if j < run_end and text[j] in "EO":
            j += 1
        conv = text[j] if j < run_end else ""
        if conv == "s" or (conv == "Z" and isdst):
            return False
        i = j + 1
    return True


def _strftime_format(rng: np.random.Generator) -> str:
    """A random format: directives with flags and widths, literals, huge widths."""
    parts = []
    for _ in range(int(rng.integers(1, 6))):
        pick = rng.random()
        if pick < 0.6:
            prefix = STRFTIME_PREFIXES[int(rng.integers(len(STRFTIME_PREFIXES)))]
            conv = STRFTIME_CONVERSIONS[int(rng.integers(len(STRFTIME_CONVERSIONS)))]
            parts.append("%" + prefix + conv)
        elif pick < 0.67:
            width = ("300", "1000", "99999", "2147483647", "2147483648")[int(rng.integers(5))]
            parts.append("%" + width + "AYdj"[int(rng.integers(4))])
        else:
            parts.append(STRFTIME_LITERALS[int(rng.integers(len(STRFTIME_LITERALS)))])
    return "".join(parts)


def _operations_case() -> Case:
    rng = np.random.default_rng(SEED + 24)
    case = _case(
        "datetimeutil/operation",
        operation,
        "Operations of EOS callers: strftime of dates, date-times and times (every glibc "
        "conversion with flags, widths and modifiers, then 250 random formats), the to_*_string "
        "methods, date add, subtract, replace, arithmetic, diff, order and hash, time "
        "arithmetic and order, and duration products, quotients and in_* totals.",
    )
    berlin = _tz("Europe/Berlin")
    percent_zone = {"type": "timezone", "offset_us": 19_800_000_000, "name": "x%Y%s%"}
    odd_zone = {"type": "timezone", "offset_us": -(3 * 3600 + 7) * 1_000_000 - 5, "name": "Zürich"}

    def date(fields: tuple[int, int, int], cls: str = "pendulum") -> dict[str, Any]:
        return {"kind": "date", "class": cls, "fields": list(fields)}

    def time(
        fields: tuple[int, ...], tz: Optional[dict[str, Any]] = None, cls: str = "pendulum"
    ) -> dict[str, Any]:
        return {"kind": "time", "class": cls, "fields": list(fields), "tz": tz}

    def duration(cls: str = "pendulum", **fields: Any) -> dict[str, Any]:
        return {"kind": "duration", "class": cls, **fields}

    datetimes = {
        "naive stdlib": _dt((2024, 1, 7, 13, 5, 9, 123), None, "stdlib"),
        "naive pendulum": _dt((1, 1, 1), None),
        "Berlin summer": _dt((2024, 7, 1, 0, 30, 0, 500000), berlin),
        "Berlin winter pydantic": _dt((2021, 1, 3, 23, 59, 59), berlin, "pydantic"),
        "Berlin fold": _dt((2024, 10, 27, 2, 30), berlin, fold=1),
        "UTC max": _dt((9999, 12, 31, 23, 59, 59, 999999), _tz("UTC")),
        "percent zone": _dt((2020, 12, 31, 12), percent_zone, "stdlib"),
        "odd offset": _dt((1999, 12, 31, 0, 0, 1, 7), odd_zone),
        "fixed": _dt((2024, 2, 29, 6), {"type": "FixedTimezone", "offset": -18000}),
    }
    dates = {
        "stdlib": date((2024, 1, 31), "stdlib"),
        "pendulum": date((2024, 1, 31)),
        "pydantic leap": date((2024, 2, 29), "pydantic"),
        "min": date((1, 1, 1)),
        "max": date((9999, 12, 31)),
        "iso week edge": date((2021, 1, 3)),
        "stdlib year end": date((2020, 12, 31), "stdlib"),
    }
    times = {
        "stdlib": time((1, 2, 3, 4), None, "stdlib"),
        "pendulum": time((23, 59, 59, 999999)),
        "aware": time((12, 0, 0, 0), {"type": "FixedTimezone", "offset": 3600}),
        "eos": time((0, 0, 0, 1), None, "eos"),
        "eos aware": time((7, 30, 0, 0), berlin, "eos"),
        "stdlib aware": time((1, 2, 3, 0), percent_zone, "stdlib"),
    }

    def call(label: str, value: Any, op: str, args: list[Any]) -> None:
        case.call(label, _ctx(), value, op, args)

    # strftime: every conversion with every prefix on a few values, random formats on all.
    every = [f"%{p}{c}" for c in STRFTIME_CONVERSIONS for p in STRFTIME_PREFIXES]
    every += ["%", "%%", "%:z", "%:", "%-%Z", "%_%z", "%E", "%5", "%Z%Z", "%f%f", "x%"]
    targets = {
        **{f"datetime {k}": v for k, v in datetimes.items()},
        **{f"date {k}": v for k, v in dates.items()},
        **{f"time {k}": v for k, v in times.items()},
    }
    sweep = ("datetime naive stdlib", "datetime Berlin summer", "date min", "time aware")
    formats = [_strftime_format(rng) for _ in range(250)]
    for name, desc in targets.items():
        value = decode(desc)
        chosen = list(dict.fromkeys((every if name in sweep else []) + formats))
        for fmt in chosen:
            if _strftime_ported(value, fmt):
                call(f"{name} strftime {fmt!r}", desc, "strftime", [fmt])

    # The to_*_string methods and hash of date-times.
    strings = (
        "time datetime day_datetime atom w3c cookie rfc822 rfc850 rfc1036 rfc1123 rfc2822 "
        "rss rfc3339 date formatted_date"
    ).split()
    others = [
        _dt((2024, 7, 1, 0, 30, 0, 500000), berlin),
        _dt((2024, 6, 30, 22, 30, 0, 500000), _tz("UTC"), "stdlib"),
        _dt((2024, 7, 1, 0, 30, 0, 500000), None, "stdlib"),
        _dt((2024, 10, 27, 1, 30), _tz("UTC")),
        _dt((2024, 10, 27, 2, 30), berlin),
    ]
    for name, desc in datetimes.items():
        for method in strings:
            call(f"{name} to_{method}_string", desc, f"to_{method}_string", [])
        for k, other in enumerate(others):
            call(f"{name} hash {k}", desc, "hash", [other])

    # Dates.
    date_units: list[dict[str, Any]] = [
        {"days": 1},
        {"months": 1},
        {"years": 1},
        {"weeks": 1, "days": -3},
        {"months": -13},
        {"years": -2024},
        {"days": 1.5},
        {"weeks": 0.5},
        {"years": 10000},
        {"days": 10**9},
        {"years": 2**40},
    ]
    deltas = [
        duration("timedelta", days=1),
        duration("timedelta", seconds=86399),
        duration("timedelta", days=-1, seconds=1),
        duration(months=1, days=3),
        duration(years=1, weeks=2, days=10, hours=30),
        duration("pydantic", days=-40),
        duration("timedelta", days=999999999),
        {"kind": "interval", "start": _dt((2024, 1, 1)), "end": _dt((2024, 3, 5, 12))},
        {"kind": "interval", "start": date((2024, 3, 5)), "end": date((2023, 1, 1))},
    ]
    other_dates = [
        date((2024, 1, 31), "stdlib"),
        date((2024, 1, 31)),
        date((2024, 1, 31), "pydantic"),
        date((2023, 12, 31)),
        date((2025, 3, 1), "stdlib"),
    ]
    replaces: list[dict[str, Any]] = [
        {},
        {"day": 29},
        {"month": 2, "day": 30},
        {"year": 0},
        {"year": 2023, "month": 12},
        # Beyond a C int: Argument Clinic's message for datetime.date.replace,
        # PyArg_ParseTuple's for pendulum (its replace calls the constructor).
        {"year": 2**63 - 1},
        {"month": -(2**63)},
        {"day": 2**31},
        {"year": 2**31 - 1},
    ]
    for name, desc in dates.items():
        for units in date_units:
            call(f"date {name} add {units}", desc, "add", [units])
            call(f"date {name} subtract {units}", desc, "subtract", [units])
        for delta in deltas:
            call(f"date {name} plus {delta}", desc, "plus", [delta])
            call(f"date {name} minus {delta}", desc, "minus", [delta])
        for other in other_dates:
            call(f"date {name} minus {other}", desc, "minus", [other])
            call(f"date {name} diff {other}", desc, "diff", [other])
            call(f"date {name} diff {other} False", desc, "diff", [other, False])
            for op in ("eq", "lt", "hash"):
                call(f"date {name} {op} {other}", desc, op, [other])
        for fields in replaces:
            call(f"date {name} replace {fields}", desc, "replace", [fields])
        for method in (
            "to_date_string",
            "to_formatted_date_string",
            "weekday",
            "isoweekday",
            "toordinal",
        ):
            call(f"date {name} {method}", desc, method, [])

    # Times.
    time_units: list[dict[str, Any]] = [
        {"hours": 1},
        {"minutes": 90},
        {"seconds": 59.5},
        {"microseconds": 1},
        {"hours": 25},
        {"hours": -1, "minutes": 1},
        {"seconds": 1e-7},
    ]
    time_deltas = [
        duration("timedelta", seconds=5),
        duration("timedelta", seconds=86399, microseconds=999999),
        duration("timedelta", days=1),
        duration(seconds=5),
        duration(months=1),
        duration("timedelta", days=-1, seconds=86395),
    ]
    for name, desc in times.items():
        for units in time_units:
            call(f"time {name} add {units}", desc, "add", [units])
            call(f"time {name} subtract {units}", desc, "subtract", [units])
        for delta in time_deltas:
            call(f"time {name} plus {delta}", desc, "plus", [delta])
            call(f"time {name} minus {delta}", desc, "minus", [delta])
        for other_name, other in times.items():
            call(f"time {name} minus time {other_name}", desc, "minus", [other])
            call(f"time {name} lt {other_name}", desc, "lt", [other])

    # Durations.
    durations = {
        "120 s": duration(seconds=120),
        "mixed": duration(years=1, months=2, days=3, hours=4, microseconds=7),
        "negative": duration(days=-3, seconds=-7),
        "pydantic": duration("pydantic", weeks=3, minutes=-1),
        "timedelta 7 s": duration("timedelta", seconds=7),
        "timedelta -1 day": duration("timedelta", days=-1),
        "largest": duration(days=999999999),
        # The timedelta part is 0 days, _days is -365 * 10**15: products need 128 bits.
        "cancelled years": duration(years=10**15, days=-365 * 10**15),
        "interval": {
            "kind": "interval",
            "start": _dt((2024, 1, 1), _tz("UTC")),
            "end": _dt((2024, 1, 3, 1), _tz("UTC")),
        },
        "interval inverted": {
            "kind": "interval",
            "start": _dt((2024, 3, 31, 3), berlin),
            "end": _dt((2023, 10, 29, 2, 30), berlin),
        },
        "interval absolute": {
            "kind": "interval",
            "start": _dt((2024, 3, 31, 3), berlin),
            "end": _dt((2023, 10, 29, 2, 30), berlin),
            "absolute": True,
        },
        "date interval": {
            "kind": "interval",
            "start": date((2020, 2, 29)),
            "end": date((2024, 2, 28)),
        },
    }
    numbers: list[Any] = [
        2,
        3,
        -7,
        0,
        1,
        2**62,
        -(2**63),
        0.5,
        -1.5,
        1e-300,
        1e300,
        0.0,
        -0.0,
        float("nan"),
        float("inf"),
        1 / 3,
    ]
    divisors = [
        duration(seconds=7),
        duration("timedelta", seconds=-3),
        duration(seconds=0),
        duration(years=1),
        {"kind": "interval", "start": _dt((2024, 1, 1)), "end": _dt((2024, 1, 2))},
    ]
    for name, desc in durations.items():
        for number in numbers:
            # Years beyond 64 bits with a timedelta part in range: NotImplementedError.
            if name != "cancelled years" or number not in (2**62, -(2**63)):
                call(f"duration {name} mul {number!r}", desc, "mul", [number])
            call(f"duration {name} truediv {number!r}", desc, "truediv", [number])
            if isinstance(number, int):
                call(f"duration {name} floordiv {number!r}", desc, "floordiv", [number])
        for other in divisors:
            call(f"duration {name} truediv {other}", desc, "truediv", [other])
            call(f"duration {name} floordiv {other}", desc, "floordiv", [other])
        for method in (
            "in_years",
            "in_months",
            "in_weeks",
            "in_days",
            "in_hours",
            "in_minutes",
            "in_seconds",
        ):
            call(f"duration {name} {method}", desc, method, [])
        # Duration + Duration (pendulum's __add__ and __radd__) with every other duration.
        for other_name, other in durations.items():
            call(f"duration {name} plus {other_name}", desc, "plus", [other])
    # Fields at 64 bits: the signature of milliseconds=10**16 holds 10**19 microseconds,
    # and years nearly cancel months of -2**63 (the timedelta part is 0 days). Results
    # beyond 64 bits (d // -1, d * -(2**63)) cannot be recorded: unit tests of the port.
    extreme = {
        "milliseconds 10**16": duration(milliseconds=10**16),
        "months -2**63": duration(years=758085372892173354, months=-(2**63), days=30),
    }
    for name, desc in extreme.items():
        for op, number in (
            ("mul", 1),
            ("mul", 0),
            ("mul", 0.5),
            ("truediv", 1),
            ("truediv", 2),
            ("truediv", -7),
            ("floordiv", 1),
            ("floordiv", 2),
            ("floordiv", -7),
        ):
            call(f"duration {name} {op} {number!r}", desc, op, [number])
        for method in ("in_words", "total_seconds", "in_days", "in_months", "in_years"):
            call(f"duration {name} {method}", desc, method, [])
    # 10**8 days and a microsecond: a timedelta adds exactly, pendulum's __add__ adds the
    # floats of total_seconds() and loses the microseconds.
    for cls in ("timedelta", "pendulum"):
        fine = duration(cls, days=10**8, microseconds=1)
        call(f"duration {cls} 10**8 days 1 us plus itself", fine, "plus", [fine])
    return case


def _process_cases() -> list[Case]:
    """Calls whose result depends on the modelled process: start, ``TZ`` and the clock."""
    new_year = 1_704_067_200_000_000  # 2024-01-01 00:00 UTC
    berlin_switch = 1_711_846_800_000_000  # 2024-03-31 01:00 UTC, Berlin skips 02:00-03:00
    hour = 3_600_000_000
    note = (
        "Calls of {name} in modelled processes: dateutil's century window of a process "
        "started before a new year, TZ values of the C library (time.tzset, TZDIR of tzdata), "
        "and an advancing clock (one hour per read) whose reads the call records."
    )
    cases = {
        name: _case(f"datetimeutil/{name}_process", function, note.format(name=name))
        for name, function in (
            ("to_datetime", to_datetime),
            ("to_time", to_time),
            ("to_duration", to_duration),
            ("datetime_method", datetime_method),
        )
    }

    def call(name: str, label: str, ctx: dict[str, Any], *args: Any) -> None:
        cases[name].call(label, ctx, *args)

    args: tuple[Any, ...]

    # dateutil fixes the year of its century window when the process imports it: a
    # process started in 2023 reads "73" as 1973 in 2024, one started in 2024 as 2073.
    for start in (new_year - 1, new_year, NOW):
        for text in ("January 1, 73 1:00", "1/2/74 3:00", "Dec 31 23 23:59", "May 5 99 7:00"):
            ctx = _ctx(now=new_year + hour, start=start)
            call("to_duration", f"start {start} {text!r}", ctx, text)
    # TZ of the C library: dateutil reads time.tzname, naive times read localtime.
    for tz in (
        "Europe/Berlin",
        "America/New_York",
        "Asia/Tokyo",
        "Etc/UTC",
        "",
        "garbage",
        "CET-1CEST",
        "<+03>-3",
        ":Europe/Berlin",
        "Australia/Lord_Howe",
        "EST5EDT,M3.2.0,M11.1.0",
    ):
        for local in ("UTC", "America/New_York"):
            for now in (new_year, berlin_switch, NOW):
                ctx = _ctx(local, now, tz=tz)
                where = f"TZ={tz!r} local {local} now {now}"
                for text in ("1 hour", "2 days", "P1D"):
                    call("to_duration", f"{where} {text!r}", ctx, text)
                for args in (("1 hour", "Asia/Tokyo"), ("12:00", None), ("08:15 CET", None)):
                    call("to_time", f"{where} {args!r}", ctx, *args)
                for args in (
                    ("12:00", None),
                    ("2024-01-01 12:00", None),
                    ("2024-01-01 12:00 CET", "UTC"),
                    ("2024-07-01 12:00 EST", "UTC"),
                    ("now", None),
                    (None, "UTC"),
                    (_dt((2024, 3, 31, 2, 30), None, "stdlib"), "Europe/Berlin"),
                ):
                    call("to_datetime", f"{where} {args!r}", ctx, *args)
    # A naive value in a gap or fold of the C library's zone: astimezone takes the offset
    # local_timezone_from_local picks for its fold.
    for tz, wall in (
        ("America/New_York", (2024, 3, 10, 2, 30)),
        ("America/New_York", (2024, 11, 3, 1, 30)),
        ("Europe/Berlin", (2024, 3, 31, 2, 30)),
        ("Europe/Berlin", (2024, 10, 27, 2, 30)),
        ("Australia/Lord_Howe", (2024, 10, 6, 2, 15)),
        ("Australia/Lord_Howe", (2024, 4, 7, 1, 45)),
    ):
        ctx = _ctx(tz=tz)
        for fold in (0, 1):
            for cls in ("stdlib", "pendulum"):
                value = _dt(wall, None, cls, fold)
                where = f"TZ={tz!r} {cls} {wall} fold {fold}"
                call("to_datetime", f"{where} in UTC", ctx, value, None, "UTC")
                call("datetime_method", f"{where} timestamp", ctx, value, "timestamp", [])
    # time.tzname and the offsets of the time module are those of the year the process
    # started: Cairo had no DST in 2020 and has it again since 2023.
    for start in (1_577_836_800_000_000, NOW):
        ctx = _ctx(now=NOW, start=start, tz="Africa/Cairo")
        for text in ("12:30 EEST", "12:30 EET", "12:30", "1 hour", "2024-06-15 12:30 EEST"):
            call("to_duration", f"TZ='Africa/Cairo' start {start} {text!r}", ctx, text)
        for args in (("12:30 EEST", None), ("12:30 EET", None)):
            call("to_time", f"TZ='Africa/Cairo' start {start} {args!r}", ctx, *args)
    # pendulum's local zone read with Timezone.from_file: TZ names a TZif file (a copy of
    # Europe/Berlin of tzdata), the zone has offsets but no key.
    berlin = importlib.resources.files("tzdata") / "zoneinfo" / "Europe" / "Berlin"
    files = {"zone": berlin.read_bytes().hex()}
    local_dt = {**_dt((2024, 6, 1, 12)), "tz": {"type": "local"}}
    utc_dt = _dt((2024, 1, 1), _tz("UTC"))
    for tz in ("{files}/zone", ":{files}/zone"):
        where = f"TZ={tz!r} from_file"
        ctx_of = lambda: _ctx(None, tz=tz, files=files)  # noqa: E731 - a fresh dict per call
        for args in (
            ("2024-06-01 12:00",),
            ("2024-06-01T12:00",),
            ("2024-06-01 12:00:00", True),
            ("01.06.2024 12:00",),
            (None,),
            ("2024-01-01 12:00 CET", None, "UTC"),
            (local_dt, None, {"kind": "zone", "tz": {"type": "local"}}),
            (utc_dt, None, {"kind": "zone", "tz": {"type": "local"}}),
        ):
            call("to_datetime", f"{where} {args!r}", ctx_of(), *args)
        for args in (("12:00",), ("12:00", "UTC"), ("1 hour", "Asia/Tokyo")):
            call("to_time", f"{where} {args!r}", ctx_of(), *args)
        for text in ("2 hours", "12:00", "2024-06-01 12:00 EEST"):
            call("to_duration", f"{where} {text!r}", ctx_of(), text)
        for method, method_args in (
            ("repr", []),
            ("str", []),
            ("isoformat", []),
            ("timezone_name", []),
            ("tzname", []),
            ("format", ["z zz Z"]),
            ("diff", [utc_dt]),
            ("eq", [_dt((2024, 6, 1, 12), _tz("Europe/Berlin"))]),
            ("in_timezone", ["UTC"]),
            ("utcoffset", []),
            ("start_of", ["day"]),
        ):
            label = f"{where} {method} {method_args!r}"
            call("datetime_method", label, ctx_of(), local_dt, method, method_args)
    # The limits of the C library: gmtime of huge timestamps, and naive timestamp() whose
    # year leaves 1..9999 in the local zone of TZ.
    for tz in ("UTC", "America/New_York", "<+03>-3", "Pacific/Kiritimati"):
        ctx = _ctx(tz=tz)
        for args in (
            (-(2**63), "UTC"),
            (2**63 - 1, "UTC"),
            (-(2**63) + 86400, "UTC"),
            (-62135596801, "UTC"),
            (253402300800, "UTC"),
            (float(2**63), "UTC"),
            # gmtime's year fits a C int, CPython adds 1900 in a C int.
            (67767976233532800, "UTC"),
            (67768036191676799, "UTC"),
            (67768036191676800, "UTC"),
            (-67768040609740800, "UTC"),
            (-67768040609740801, "UTC"),
        ):
            call("to_datetime", f"limit TZ={tz!r} {args!r}", ctx, *args)
        for fields, fold in (
            ((1, 1, 1), 0),
            ((1, 1, 1, 12), 0),
            ((1, 1, 2), 0),
            ((9999, 12, 31, 23, 59, 59, 999999), 0),
            ((9999, 12, 31, 23, 59, 59, 999999), 1),
            ((9999, 12, 31, 12), 0),
        ):
            for cls in ("stdlib", "pendulum"):
                value = _dt(fields, None, cls, fold)
                label = f"limit TZ={tz!r} {cls} {fields} fold {fold} timestamp"
                call("datetime_method", label, ctx, value, "timestamp", [])
    # An advancing clock: the calls record how often they read it.
    for local in ("UTC", "Europe/Berlin", "Pacific/Kiritimati"):
        for now in (new_year - hour - 1, NOW):
            ctx_of = lambda: _ctx(local, now, step=hour)  # noqa: E731 - a fresh dict per call
            where = f"clock local {local} now {now}"
            for args in (("12:00",), ("now",), (None,), ("2024-01-01",), ("today",), (1.5e9,)):
                call("to_datetime", f"{where} {args!r}", ctx_of(), *args)
            for args in (("12:00",), ("12:00", "Asia/Tokyo"), ("1 hour",)):
                call("to_time", f"{where} {args!r}", ctx_of(), *args)
            for text in ("1 hour", "3 days", "P1D"):
                call("to_duration", f"{where} {text!r}", ctx_of(), text)
    return list(cases.values())


def _zone_sweep_case(rng: np.random.Generator) -> Case:
    case = _case(
        "datetimeutil/zone_sweep",
        zone_sweep,
        "pendulum from_timestamp and datetime() in every zone of tzdata 2026.3: random "
        f"instants and wall times 1970-2100 (numpy default_rng({SEED})), and for the zones with "
        "special rules every transition 1970-2100 with the seconds around it.",
    )
    start = _seconds(datetime.datetime(1970, 1, 1, tzinfo=datetime.timezone.utc))
    end = _seconds(datetime.datetime(2101, 1, 1, tzinfo=datetime.timezone.utc))
    keys = sorted(zoneinfo.available_timezones())
    epoch_s = rng.integers(start, end, (len(keys), 8), dtype=np.int64)
    walls = rng.integers(start, end, (len(keys), 4), dtype=np.int64)
    case.call("every zone", _ctx(), keys, epoch_s, walls)
    for zone in SPECIAL_ZONES:
        trans = np.array(_transitions(zone, 1970, 2100), dtype=np.int64)
        offsets = np.array([-3601, -1, 0, 1, 3599], dtype=np.int64)
        epoch_s = (trans[:, None] + offsets[None, :]).reshape(1, -1)
        walls = (
            trans[:, None]
            + np.array([_offset_at(zone, int(t) - 1) for t in trans])[:, None]
            + np.array([-1, 0, 1800, 3599, 3600], dtype=np.int64)[None, :]
        ).reshape(1, -1)
        case.call(f"{zone} transitions", _ctx(), [zone], epoch_s, walls)
    return case


def _location_case(rng: np.random.Generator) -> Case:
    case = _case(
        "datetimeutil/location_sweep",
        location_sweep,
        "to_timezone(location=...) of tzfpy 2.2.0 for random points on the earth and points "
        f"near borders (numpy default_rng({SEED})).",
    )
    lat = rng.uniform(-90.0, 90.0, 1500)
    lon = rng.uniform(-180.0, 180.0, 1500)
    case.call("random points", _ctx(), lat, lon)
    # Around populated borders: Central Europe, the US, India, China.
    lat = np.concatenate(
        [rng.uniform(45.0, 55.0, 400), rng.uniform(30.0, 45.0, 300), rng.uniform(8.0, 35.0, 300)]
    )
    lon = np.concatenate(
        [rng.uniform(5.0, 20.0, 400), rng.uniform(-110.0, -80.0, 300), rng.uniform(68.0, 98.0, 300)]
    )
    case.call("border regions", _ctx(), lat, lon)
    edges = np.array([90.0, -90.0, 0.0, 89.9999999, -89.9999999, 47.5, 47.5, 47.5])
    edge_lon = np.array([0.0, 0.0, 180.0, -180.0, 179.9999999, -0.0, 8.5, 9.5])
    case.call("edges", _ctx(), edges, edge_lon)
    return case


_STR_PREDICATES: dict[str, Callable[[str], bool]] = {
    "isspace": str.isspace,
    "isdigit": str.isdigit,
    "isalpha": str.isalpha,
    "isprintable": str.isprintable,
}

# Classes whose IGNORECASE matches go beyond ASCII (İ, ı, ſ, K).
_IGNORECASE_CLASSES = ("[a-z]", "[A-Z]", "[a-zA-Z_]", "[^a-z]", "[k]", "[s-t]")


def _ranges(predicate: Callable[[str], bool]) -> list[list[int]]:
    """The code points of all characters a predicate holds for, as closed ranges."""
    out: list[list[int]] = []
    for code in range(sys.maxunicode + 1):
        if predicate(chr(code)):
            if out and out[-1][1] == code - 1:
                out[-1][1] = code
            else:
                out.append([code, code])
    return out


def _changed(convert: Callable[[str], str]) -> dict[str, str]:
    """Every character (no surrogates) that ``convert`` changes, with the result."""
    out = {}
    for code in itertools.chain(range(0xD800), range(0xE000, sys.maxunicode + 1)):
        char = chr(code)
        if convert(char) != char:
            out[char] = convert(char)
    return out


def reference_table(name: str, text: str = "") -> Any:
    """A table of Python that the port carries as a constant or compiled-in data.

    Args:
        name: ``TZPATH`` (the build-time default of ``zoneinfo``), ``tzdata`` (the version
            of the package), a ``str`` predicate (its characters as ranges), ``decimal``
            (``unicodedata.decimal`` of every decimal character), ``upper`` and ``lower``
            (every character they change), or ``ignorecase``.
        text: For ``ignorecase``, the characters to search: the result maps each of them,
            and each class of ``_IGNORECASE_CLASSES``, to its ``re.IGNORECASE`` matches in
            ``text``, where they are more than the character itself.

    Returns:
        The table.
    """
    if name == "TZPATH":
        return sysconfig.get_config_var("TZPATH")
    if name == "tzdata":
        return importlib.metadata.version("tzdata")
    if name in _STR_PREDICATES:
        return _ranges(_STR_PREDICATES[name])
    if name == "decimal":
        return {
            chr(code): int(chr(code))
            for start, end in _ranges(str.isdecimal)
            for code in range(start, end + 1)
        }
    if name == "upper":
        return _changed(str.upper)
    if name == "lower":
        return _changed(str.lower)
    if name == "ignorecase":
        matches = {}
        for pattern in (*text, *_IGNORECASE_CLASSES):
            found = "".join(m.group() for m in re.finditer(pattern, text, re.IGNORECASE))
            if found != pattern:
                matches[pattern] = found
        return matches
    raise ValueError(f"unknown table {name!r}")


def _reference_tables_case() -> Case:
    case = _case(
        "datetimeutil/reference_table",
        reference_table,
        "Python's TZPATH default, the tzdata version and the Unicode tables of str and re that"
        " eos-time compiles in (pystr, pyre, unicode_tables.rs). ignorecase searches the"
        " characters sre treats as cased (_sre.unicode_iscased).",
    )
    for name in ("TZPATH", "tzdata", *_STR_PREDICATES, "decimal", "upper", "lower"):
        case.call(name, name)
    cased = "".join(chr(code) for code in range(sys.maxunicode + 1) if _sre_iscased(code))
    case.call("ignorecase", "ignorecase", cased)
    return case


def _sre_iscased(code: int) -> bool:
    """``_sre.unicode_iscased``: the character has another case for sre."""
    # CPython's private regex engine has no type stubs.
    sre: Any = importlib.import_module("_sre")
    return bool(sre.unicode_iscased(code))


def record() -> list[Case]:
    """Record the cases of ``datetimeutil``."""
    _check_versions()
    rng = np.random.default_rng(SEED)
    with _bundled_zone_data(), _frozen_clock():
        tests = _test_module()
        return [
            _to_datetime_case(tests),
            _wall_case(),
            _to_time_case(tests),
            _to_duration_case(tests),
            _to_duration_format_case(),
            _to_timezone_case(tests),
            _compare_case(tests),
            *_small_cases(tests),
            *_time_cases(tests),
            _datetime_method_case(),
            _datetime_limits_case(),
            _from_format_case(),
            _operations_case(),
            *_process_cases(),
            _zone_sweep_case(rng),
            _location_case(rng),
            _reference_tables_case(),
        ]
