"""Golden cases of pandas values whose zone is ``pydantic_core.TzInfo``.

pydantic-core puts a ``TzInfo`` into every aware date-time it parses
(``TypeAdapter(datetime).validate_python("2024-03-10T12:00:00+01:00").tzinfo``), so the
values EOS gives pandas can carry one. pandas 3.1.1 does not know the class: it is no UTC
for ``is_utc`` (not even the singleton ``TzInfo(0)``), a fixed offset for
``is_fixed_offset``, and is compared with other zones by its ``__eq__``.

The cases call the wrappers of the ``pandastime`` and ``pandasindex`` targets with zone
descriptors ``{"type": "TzInfo", "seconds": s}`` (the ``datetimeutil`` codec: a new
object for each, ``TzInfo(0)`` the singleton). Where several values must share one
object, the descriptor carries ``"object": k``: every descriptor of one call with the
same ``k`` is one object (``_resolve``). Two more functions record what the others do not
show: ``zone_identity`` (which of the objects passed in is the zone of the result) and
``zone_facts`` (``tz_compare`` and ``is_utc``).
"""

import datetime
from typing import Any

import pandas as pd
from pandas._libs.tslibs import timezones
from pydantic_core import TzInfo

from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets import pandasindex as pi_target
from parity.targets import pandastime as pt_target

CTX = pt_target.CTX


def _resolve(desc: Any, objects: dict[int, datetime.tzinfo]) -> Any:
    """``desc`` with each ``TzInfo`` descriptor that names an ``object`` made that object."""
    if isinstance(desc, list):
        return [_resolve(item, objects) for item in desc]
    if not isinstance(desc, dict):
        return desc
    if desc.get("type") == "TzInfo" and "object" in desc:
        key = desc["object"]
        if key not in objects:
            objects[key] = TzInfo(desc["seconds"])
        return objects[key]
    return {key: _resolve(value, objects) for key, value in desc.items()}


def timestamp(ctx: dict[str, Any], ts_input: Any, kwargs: dict[str, Any]) -> Any:
    """``pd.Timestamp(ts_input, **kwargs)`` (``pandastime.timestamp``)."""
    objects: dict[int, datetime.tzinfo] = {}
    return pt_target.timestamp(ctx, _resolve(ts_input, objects), _resolve(kwargs, objects))


def timestamp_method(ctx: dict[str, Any], ts: Any, method: str, args: list[Any]) -> Any:
    """``ts.<method>(*args)`` (``pandastime.timestamp_method``)."""
    objects: dict[int, datetime.tzinfo] = {}
    return pt_target.timestamp_method(ctx, _resolve(ts, objects), method, _resolve(args, objects))


def binary(ctx: dict[str, Any], left: Any, op: str, right: Any) -> Any:
    """``left <op> right`` (``pandastime.binary``)."""
    objects: dict[int, datetime.tzinfo] = {}
    return pt_target.binary(ctx, _resolve(left, objects), op, _resolve(right, objects))


def construct(
    ctx: dict[str, Any], how: str, data: Any, kwargs: dict[str, Any], warned: list[Any]
) -> Any:
    """``pd.DatetimeIndex(data, **kwargs)`` or ``pd.Index(data)`` (``pandasindex.construct``)."""
    objects: dict[int, datetime.tzinfo] = {}
    return pi_target.construct(ctx, how, _resolve(data, objects), _resolve(kwargs, objects), warned)


def to_datetime(
    ctx: dict[str, Any], arg: dict[str, Any], kwargs: dict[str, Any], warned: list[Any]
) -> Any:
    """``pd.to_datetime(arg, **kwargs)`` (``pandasindex.to_datetime``)."""
    objects: dict[int, datetime.tzinfo] = {}
    return pi_target.to_datetime(ctx, _resolve(arg, objects), _resolve(kwargs, objects), warned)


def date_range(ctx: dict[str, Any], kwargs: dict[str, Any]) -> Any:
    """``pd.date_range(**kwargs)`` (``pandasindex.date_range``)."""
    return pi_target.date_range(ctx, _resolve(kwargs, {}))


def index_method(ctx: dict[str, Any], index: Any, method: str, args: list[Any]) -> Any:
    """``index.<method>(*args)`` (``pandasindex.index_method``)."""
    objects: dict[int, datetime.tzinfo] = {}
    return pi_target.index_method(ctx, _resolve(index, objects), method, _resolve(args, objects))


def zone_objects(ctx: dict[str, Any], how: str, tz: Any, values: Any) -> Any:
    """The zone objects of an index (``pandasindex.zone_objects``)."""
    return pi_target.zone_objects(ctx, how, tz, values)


def zone_identity(ctx: dict[str, Any], how: str, values: Any, tz: Any) -> Any:
    """Which of the ``TzInfo`` objects ``0, 1, ...`` passed in is the zone of the result.

    ``how``: ``DatetimeIndex`` (``tz`` as the keyword, ``None`` left out), ``Index``,
    ``to_datetime``, ``to_datetime utc``, ``date_range`` (``values`` the endpoints,
    three hours apart, ``freq="h"``), ``Timestamp`` (``values[0]``, ``tz=``) and
    ``tz_convert`` (of ``values[0]``). The result: the encoded value and, for each object,
    whether it is ``value.tz`` (an object index, which has no zone: ``False`` for each).
    """
    objects: dict[int, datetime.tzinfo] = {}
    points = _resolve(values, objects)
    zone = _resolve(tz, objects)

    def run() -> Any:
        decoded = pi_target.decode(points)
        target = pi_target.decode(zone)
        kwargs = {} if target is None else {"tz": target}
        value: Any
        if how == "DatetimeIndex":
            value = pd.DatetimeIndex(decoded, **kwargs)
        elif how == "Index":
            value = pd.Index(decoded)
        elif how == "to_datetime":
            value = pd.to_datetime(decoded)
        elif how == "to_datetime utc":
            value = pd.to_datetime(decoded, utc=True)
        elif how == "date_range":
            value = pd.date_range(start=decoded[0], end=decoded[1], freq="h", **kwargs)
        elif how == "Timestamp":
            value = pd.Timestamp(decoded[0], **kwargs)
        else:
            value = pd.Timestamp(decoded[0]).tz_convert(target)
        if isinstance(value, pd.Index) and not isinstance(value, pd.DatetimeIndex):
            # An object index has no zone: each element keeps its own.
            return {
                "value": {
                    "kind": "Index",
                    "dtype": str(value.dtype),
                    "values": [pi_target.encode(item) for item in value.tolist()],
                },
                "is": [False for _ in sorted(objects)],
            }
        return {
            "value": pi_target.encode(value),
            "is": [value.tz is objects[k] for k in sorted(objects)],
        }

    with dtu_target._context(ctx):
        return run()


def zone_facts(ctx: dict[str, Any], a: Any, b: Any) -> Any:
    """``tz_compare(a, b)``, ``tz_compare(b, a)`` and ``is_utc(a)`` of pandas."""
    objects: dict[int, datetime.tzinfo] = {}
    with dtu_target._context(ctx):
        first = pi_target.decode(_resolve(a, objects))
        second = pi_target.decode(_resolve(b, objects))
        return {
            "tz_compare": timezones.tz_compare(first, second),
            "tz_compare_reflected": timezones.tz_compare(second, first),
            "is_utc": timezones.is_utc(first),
        }


# ---------------------------------------------------------------- inputs


def _core(seconds: int, obj: int | None = None) -> dict[str, Any]:
    desc: dict[str, Any] = {"type": "TzInfo", "seconds": seconds}
    if obj is not None:
        desc["object"] = obj
    return desc


# Offsets: UTC (the singleton), whole hours both ways, half hours, seconds, the limits.
OFFSETS = [0, 3600, -3600, 19800, -19800, 3661, -3661, 59, -59, 86399, -86399]
OTHER_ZONES: dict[str, Any] = {
    "timezone utc": pt_target._fixed(0),
    "timezone plus one": pt_target._fixed(3600),
    "timezone plus one named": {"type": "timezone", "offset_us": 3_600_000_000, "name": "X"},
    "zoneinfo utc": pt_target._zi("UTC"),
    "zoneinfo berlin": pt_target._zi("Europe/Berlin"),
    "pendulum berlin": {"type": "Timezone", "key": "Europe/Berlin"},
    "pendulum utc": {"type": "Timezone", "key": "UTC"},
    "pendulum fixed plus one": {"type": "FixedTimezone", "offset": 3600, "name": None},
    "pendulum fixed zero": {"type": "FixedTimezone", "offset": 0, "name": None},
}


def _raw(value: int, unit: str, tz: Any = None) -> dict[str, Any]:
    """A ``Timestamp`` of ``value`` in ``unit`` whose zone is the zone descriptor ``tz``."""
    return pt_target._raw_ts(value, unit, None if tz is None else pi_target._zone(tz))


def _dt(hour: int, tz: Any, minute: int = 0) -> dict[str, Any]:
    return pt_target._dt(2024, 3, 10, hour, minute, 0, 0, tz=tz)


def _timestamp_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/timestamp",
        timestamp,
        "pd.Timestamp of a datetime whose zone is pydantic_core.TzInfo, and of strings, "
        "ints and Timestamps with tz=TzInfo(seconds).",
    )
    for seconds in OFFSETS:
        zone = _core(seconds)
        case.call(f"datetime {seconds}", CTX, _dt(12, zone), {})
        case.call(f"string tz {seconds}", CTX, "2024-03-10 12:00", {"tz": pi_target._zone(zone)})
        case.call(f"int tz {seconds}", CTX, 1710072000, {"unit": "s", "tz": pi_target._zone(zone)})
        case.call(
            f"aware string tz {seconds}",
            CTX,
            "2024-03-10 12:00+05:00",
            {"tz": pi_target._zone(zone)},
        )
        case.call(
            f"aware datetime tz {seconds}",
            CTX,
            _dt(12, pt_target._zi("Europe/Berlin")),
            {"tz": pi_target._zone(zone)},
        )
    # Far from the epoch, where the fixed offset meets the int64 bounds.
    for seconds in [86399, -86399]:
        zone = pi_target._zone(_core(seconds))
        case.call(f"near max tz {seconds}", CTX, "2262-04-11 23:47:16", {"tz": zone})
        case.call(f"near min tz {seconds}", CTX, "1677-09-21 00:12:44", {"tz": zone})
    return case


TIMESTAMP_METHODS: list[tuple[str, list[Any]]] = [
    ("isoformat", []),
    ("tzname", []),
    ("utcoffset", []),
    ("dst", []),
    ("strftime", ["%Y-%m-%d %H:%M:%S %z %Z"]),
    ("tz_localize", [None]),
    ("tz_convert", ["UTC"]),
    ("tz_convert", ["Europe/Berlin"]),
    ("tz_convert", [None]),
    ("normalize", []),
    ("floor", ["h"]),
    ("ceil", ["D"]),
    ("round", ["D"]),
    ("to_pydatetime", []),
    ("timestamp", []),
    ("date", []),
    ("as_unit", ["ns"]),
    ("weekday", []),
]


def _timestamp_method_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/timestamp_method",
        timestamp_method,
        "Methods of a Timestamp whose zone is pydantic_core.TzInfo, and tz_localize and "
        "tz_convert to such a zone.",
    )
    for seconds in OFFSETS:
        ts = _raw(1710072000, "s", _core(seconds))
        for method, args in TIMESTAMP_METHODS:
            text = " ".join(repr(a) for a in args)
            case.call(f"{seconds} {method} {text}", CTX, ts, method, args)
        naive = _raw(1710072000, "s")
        utc = _raw(1710072000, "s", pt_target._zi("UTC"))
        zone = pi_target._zone(_core(seconds))
        case.call(f"naive tz_localize {seconds}", CTX, naive, "tz_localize", [zone])
        case.call(f"utc tz_convert {seconds}", CTX, utc, "tz_convert", [zone])
        case.call(f"aware tz_localize {seconds}", CTX, utc, "tz_localize", [zone])
        for unit in ["s", "ns"]:
            for value, label in [(2**63 - 1, "max"), (-(2**63) + 1, "min")]:
                raw = _raw(value, unit)
                case.call(f"{label} {unit} tz_localize {seconds}", CTX, raw, "tz_localize", [zone])
                raw_utc = _raw(value, unit, pt_target._zi("UTC"))
                case.call(
                    f"{label} {unit} tz_convert {seconds}", CTX, raw_utc, "tz_convert", [zone]
                )
    return case


def _binary_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/binary",
        binary,
        "Comparisons, differences and hashes of Timestamps whose zone is "
        "pydantic_core.TzInfo with Timestamps of other zones of the same instant.",
    )
    instant = 1710072000
    left_zones: dict[str, Any] = {
        "core plus one": _core(3600, 0),
        "core zero": _core(0),
    }
    right_zones: dict[str, Any] = {
        "same object": _core(3600, 0),
        "other core plus one": _core(3600, 1),
        "core plus two": _core(7200, 1),
        "core zero": _core(0),
        **OTHER_ZONES,
    }
    for lname, lzone in left_zones.items():
        for rname, rzone in right_zones.items():
            left = _raw(instant, "s", lzone)
            for shift in [0, 1]:
                right = _raw(instant + shift, "s", rzone)
                for op in ["eq", "ne", "lt", "sub", "hash_eq"]:
                    case.call(f"{lname} {op} {rname} {shift}", CTX, left, op, right)
                    case.call(f"reflected {rname} {op} {lname} {shift}", CTX, right, op, left)
    return case


def _construct_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/construct",
        construct,
        "pd.DatetimeIndex(list, tz=...) and pd.Index(list) of datetimes whose zone is "
        "pydantic_core.TzInfo: one object, two objects of one offset, mixed offsets, "
        "TzInfo(0) next to timezone.utc, and tz=TzInfo.",
    )
    one = _core(3600, 0)
    lists: dict[str, list[Any]] = {
        "one object": [_dt(12, one), _dt(13, one)],
        "two objects": [_dt(12, _core(3600, 0)), _dt(13, _core(3600, 1))],
        "mixed offsets": [_dt(12, _core(3600)), _dt(13, _core(7200))],
        "zero and timezone utc": [_dt(12, _core(0)), _dt(13, pt_target._fixed(0))],
        "timezone utc and zero": [_dt(12, pt_target._fixed(0)), _dt(13, _core(0))],
        "zero twice": [_dt(12, _core(0)), _dt(13, _core(0))],
        "core and timezone plus one": [_dt(12, one), _dt(13, pt_target._fixed(3600))],
        "timezone plus one and core": [_dt(12, pt_target._fixed(3600)), _dt(13, one)],
        "core and pendulum fixed": [_dt(12, one), _dt(13, OTHER_ZONES["pendulum fixed plus one"])],
        "pendulum fixed and core": [_dt(12, OTHER_ZONES["pendulum fixed plus one"]), _dt(13, one)],
        "core and berlin": [_dt(12, one), _dt(13, pt_target._zi("Europe/Berlin"))],
        "core and none": [_dt(12, one), None],
        "core and naive": [_dt(12, one), _dt(13, None)],
        "core and offset string": [_dt(12, one), "2024-03-10 13:00+01:00"],
        "offset string and core": ["2024-03-10 13:00+01:00", _dt(12, one)],
        "core and dateutil string": [_dt(12, one), "10 March 2024 13:00 +0100"],
        "seconds": [_dt(12, _core(3661))],
        "negative seconds": [_dt(12, _core(-3661))],
        "naive strings": ["2024-03-10 12:00", "2024-03-10 13:00"],
    }
    tzs: dict[str, dict[str, Any]] = {
        "no tz": {},
        "tz none": {"tz": None},
        "tz core plus one": {"tz": pi_target._zone(_core(3600, 5))},
        "tz core zero": {"tz": pi_target._zone(_core(0))},
        "tz core seconds": {"tz": pi_target._zone(_core(3661))},
        "tz timezone plus one": {"tz": pi_target._zone(pt_target._fixed(3600))},
        "tz utc": {"tz": "UTC"},
        "tz berlin": {"tz": "Europe/Berlin"},
    }
    for name, values in lists.items():
        for tz_name, kwargs in tzs.items():
            label = f"DatetimeIndex {name} {tz_name}"
            case.call(label, CTX, how="DatetimeIndex", data=values, kwargs=kwargs, warned=[])
        case.call(f"Index {name}", CTX, how="Index", data=values, kwargs={}, warned=[])
    return case


def _to_datetime_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/to_datetime",
        to_datetime,
        "pd.to_datetime of lists, arrays and Series of datetimes whose zone is "
        "pydantic_core.TzInfo, with and without utc and format='mixed', above 50 values "
        "the cache.",
    )
    one = _core(3600, 0)
    lists: dict[str, list[Any]] = {
        "one object": [_dt(12, one), _dt(13, one)],
        "two objects": [_dt(12, _core(3600, 0)), _dt(13, _core(3600, 1))],
        "mixed offsets": [_dt(12, _core(3600)), _dt(13, _core(7200))],
        "zero and timezone utc": [_dt(12, _core(0)), _dt(13, pt_target._fixed(0))],
        "core and timezone plus one": [_dt(12, one), _dt(13, pt_target._fixed(3600))],
        "core and pendulum fixed": [_dt(12, one), _dt(13, OTHER_ZONES["pendulum fixed plus one"])],
        "core and berlin": [_dt(12, one), _dt(13, pt_target._zi("Europe/Berlin"))],
        "core and none": [_dt(12, one), None],
        "core and offset string": [_dt(12, one), "2024-03-10 13:00+01:00"],
        "offset string and core": ["2024-03-10 13:00+01:00", _dt(12, one)],
        "core and dateutil string": [_dt(12, one), "10 March 2024 13:00 +0100"],
        "seconds": [_dt(12, _core(3661)), _dt(13, _core(3661, 3))],
        "many one object": [_dt(12, one), _dt(13, one)] * 26,
        "many objects": [_dt(12 + k % 2, _core(3600, k)) for k in range(52)],
        "many zero and utc": [_dt(12, _core(0)), _dt(12, pt_target._fixed(0))] * 26,
    }
    for name, values in lists.items():
        for container in ["list", "array", "series"]:
            options: list[dict[str, Any]] = [
                {},
                {"utc": True},
                {"format": "mixed"},
                {"errors": "coerce"},
            ]
            for kwargs in options:
                text = " ".join(f"{k}={v}" for k, v in kwargs.items())
                case.call(
                    f"{name} {container} {text}",
                    CTX,
                    pi_target._container(container, values),
                    kwargs,
                    [],
                )
    for seconds in [3600, 0, 3661]:
        case.call(
            f"scalar {seconds}",
            CTX,
            {"container": "scalar", "value": _dt(12, _core(seconds))},
            {},
            [],
        )
    return case


def _date_range_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/date_range",
        date_range,
        "pd.date_range with tz=TzInfo and with endpoints whose zone is pydantic_core.TzInfo.",
    )
    for seconds in OFFSETS:
        zone = pi_target._zone(_core(seconds))
        case.call(
            f"tz {seconds}", CTX, {"start": "2024-03-10", "periods": 3, "freq": "h", "tz": zone}
        )
        case.call(
            f"tz {seconds} day",
            CTX,
            {"start": "2024-03-10", "end": "2024-03-12", "freq": "D", "tz": zone},
        )
        start = _raw(1710072000, "s", _core(seconds))
        end = _raw(1710072000 + 3 * 3600, "s", _core(seconds))
        case.call(f"endpoints {seconds}", CTX, {"start": start, "end": end, "freq": "h"})
        case.call(f"start periods {seconds}", CTX, {"start": start, "periods": 3, "freq": "15min"})
        case.call(f"linspace {seconds}", CTX, {"start": start, "end": end, "periods": 4})
    start = _raw(1710072000, "s", _core(3600))
    end = _raw(1710072000 + 3 * 3600, "s", _core(3600))
    tzs = {
        "core plus one": _core(3600),
        "core plus two": _core(7200),
        "core zero": _core(0),
        **OTHER_ZONES,
    }
    for name, tz in tzs.items():
        case.call(
            f"endpoints plus one tz {name}",
            CTX,
            {"start": start, "end": end, "freq": "h", "tz": pi_target._zone(tz)},
        )
    zero = _raw(1710072000, "s", _core(0))
    zero_end = _raw(1710072000 + 3600, "s", _core(0))
    for name, tz in [("UTC", "UTC"), ("utc string", "utc")]:
        case.call(
            f"endpoints zero tz {name}",
            CTX,
            {"start": zero, "end": zero_end, "freq": "h", "tz": tz},
        )
    # A string dateutil parses: its zone is a `tzoffset`, compared with `TzInfo.__eq__`.
    for text in ["10 March 2024 10:00 +0100", "10 March 2024 10:00 +0200"]:
        parsed = pt_target._ts(text)
        for seconds in [3600, 7200, 0]:
            core = _raw(1710072000 + 3 * 3600, "s", _core(seconds))
            label = f"{text} and core {seconds}"
            case.call(f"start {label}", CTX, {"start": parsed, "end": core, "freq": "h"})
            case.call(f"end {label}", CTX, {"start": core, "end": parsed, "freq": "-1h"})
    others = {name: _raw(1710072000 + 3600, "s", tz) for name, tz in tzs.items()}
    for name, other in others.items():
        case.call(f"start plus one end {name}", CTX, {"start": start, "end": other, "freq": "h"})
        case.call(f"start {name} end plus one", CTX, {"start": other, "end": end, "freq": "h"})
    return case


def _index_method_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/index_method",
        index_method,
        "Methods of a DatetimeIndex whose zone is pydantic_core.TzInfo, and tz_localize "
        "and tz_convert to such a zone.",
    )
    values = [1710072000, 1710075600, None]
    methods: list[tuple[str, list[Any]]] = [
        ("unit", []),
        ("hour", []),
        ("day", []),
        ("minute", []),
        ("__getitem__", [0]),
        ("tz_localize", [None]),
        ("tz_convert", ["UTC"]),
        ("tz_convert", ["Europe/Berlin"]),
        ("normalize", []),
        ("floor", ["h"]),
        ("ceil", ["D"]),
        ("round", ["D"]),
        ("as_unit", ["ns"]),
    ]
    for seconds in OFFSETS:
        index = pi_target._dti(values, "s", _core(seconds))
        for method, args in methods:
            text = " ".join(repr(a) for a in args)
            case.call(f"{seconds} {method} {text}", CTX, index, method, args)
        zone = pi_target._zone(_core(seconds))
        naive = pi_target._dti(values, "s")
        utc = pi_target._dti(values, "s", pt_target._zi("UTC"))
        case.call(f"naive tz_localize {seconds}", CTX, naive, "tz_localize", [zone])
        case.call(f"utc tz_convert {seconds}", CTX, utc, "tz_convert", [zone])
        bounds = pi_target._dti([2**63 - 1, -(2**63) + 1], "ns")
        case.call(f"bounds tz_localize {seconds}", CTX, bounds, "tz_localize", [zone])
    return case


def _zone_objects_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/zone_objects",
        zone_objects,
        "The zone object of an index and of its elements for pydantic_core.TzInfo zones.",
    )
    points = pi_target._dti([1711843200, 1711846800], "s")
    utc_points = pi_target._dti([1711843200, 1711846800], "s", pt_target._zi("UTC"))
    for seconds in [3600, 0, 3661, -19800]:
        zone = pi_target._zone(_core(seconds))
        case.call(f"tz_localize {seconds}", CTX, how="tz_localize", tz=zone, values=points)
        case.call(f"tz_convert {seconds}", CTX, how="tz_convert", tz=zone, values=utc_points)
        case.call(f"date_range {seconds}", CTX, how="date_range", tz=zone, values=None)
        case.call(f"series {seconds}", CTX, how="series", tz=zone, values=points)
        dts = [_dt(12, _core(seconds)), _dt(13, _core(seconds))]
        case.call(f"to_datetime {seconds}", CTX, how="to_datetime", tz=None, values=dts)
        case.call(f"to_datetime utc {seconds}", CTX, how="to_datetime utc", tz=None, values=dts)
    return case


def _zone_identity_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/zone_identity",
        zone_identity,
        "Which of the pydantic_core.TzInfo objects passed in is the zone of the result.",
    )
    a, b, c = _core(3600, 0), _core(3600, 1), _core(3600, 2)
    lists: dict[str, list[Any]] = {
        "one": [_dt(12, a)],
        "a a": [_dt(12, a), _dt(13, a)],
        "a b": [_dt(12, a), _dt(13, b)],
        "a b c": [_dt(12, a), _dt(13, b), _dt(14, c)],
        "a none b": [_dt(12, a), None, _dt(13, b)],
        "a b none": [_dt(12, a), _dt(13, b), None],
        "a b a": [_dt(12, a), _dt(13, b), _dt(14, a)],
        "a string b": [_dt(12, a), "2024-03-10 13:00+01:00", _dt(14, b)],
        "many a b": [_dt(12, a), _dt(13, b)] * 26,
    }
    for name, values in lists.items():
        for how in ["Index", "to_datetime", "to_datetime utc"]:
            case.call(f"{how} {name}", CTX, how=how, values=values, tz=None)
        for tz_name, tz in [("none", None), ("c", pi_target._zone(c))]:
            case.call(
                f"DatetimeIndex {name} tz {tz_name}",
                CTX,
                how="DatetimeIndex",
                values=values,
                tz=tz,
            )
    start, end = _raw(1710072000, "s", a), _raw(1710082800, "s", b)
    for tz_name, tz in [("none", None), ("c", pi_target._zone(c))]:
        case.call(f"date_range a b tz {tz_name}", CTX, how="date_range", values=[start, end], tz=tz)
        case.call(f"date_range b a tz {tz_name}", CTX, how="date_range", values=[end, start], tz=tz)
    case.call("Timestamp a", CTX, how="Timestamp", values=[_dt(12, a)], tz=None)
    case.call(
        "Timestamp a tz b", CTX, how="Timestamp", values=["2024-03-10 12:00"], tz=pi_target._zone(b)
    )
    case.call("tz_convert a to b", CTX, how="tz_convert", values=[start], tz=pi_target._zone(b))
    case.call("tz_convert a to a", CTX, how="tz_convert", values=[start], tz=pi_target._zone(a))
    return case


def _zone_facts_case() -> Case:
    case = dtu_target._case(
        "pandascoretz/zone_facts",
        zone_facts,
        "tz_compare of pydantic_core.TzInfo with the zones of the other classes, both "
        "ways, and is_utc.",
    )
    cores: dict[str, Any] = {
        "core plus one": _core(3600, 0),
        "core zero": _core(0),
        "core seconds": _core(3661),
        "core minus half hour": _core(-1800),
    }
    others: dict[str, Any] = {
        "same object": _core(3600, 0),
        "other core plus one": _core(3600, 1),
        "core zero": _core(0),
        "core seconds": _core(3661),
        "core plus two": _core(7200),
        "timezone seconds": {"type": "timezone", "offset_us": 3_661_000_000, "name": None},
        "timezone plus one and a half seconds": {
            "type": "timezone",
            "offset_us": 3_600_500_000,
            "name": None,
        },
        "timezone minus half hour": pt_target._fixed(-1800),
        **OTHER_ZONES,
    }
    for name, core in cores.items():
        for other_name, other in others.items():
            case.call(f"{name} {other_name}", CTX, pi_target._zone(core), pi_target._zone(other))
    return case


def record() -> list[Case]:
    """Record the cases of pandas values whose zone is ``pydantic_core.TzInfo``."""
    pt_target._check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        return [
            _timestamp_case(),
            _timestamp_method_case(),
            _binary_case(),
            _construct_case(),
            _to_datetime_case(),
            _date_range_case(),
            _index_method_case(),
            _zone_objects_case(),
            _zone_identity_case(),
            _zone_facts_case(),
        ]
