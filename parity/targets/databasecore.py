"""Golden cases of the pieces of ``core/databaseabc.py`` below the record mixin.

``pickle.dumps`` and ``pickle.loads`` of CPython 3.13 as the database uses them (record
dumps with ``HIGHEST_PROTOCOL``, the metadata with the default protocol),
``DatabaseTimestamp`` and the sentinels ``UNBOUND_START`` and ``UNBOUND_END``, and the
compression helpers ``serialize_data`` and ``deserialize_data`` of
``DatabaseBackendABC``. Values are recorded as descriptions of ``parity/picklecodec.py``,
which keep the identity of objects that decides the bytes of a pickle.
"""

import bisect
import copy
import datetime
import gzip
import json
import pickle
import random
import struct
import sys
import types
import zlib
import zoneinfo
from typing import Any
from unittest import mock

import numpy as np
import pendulum
from pendulum.tz.timezone import FixedTimezone, Timezone
from pydantic_extra_types import pendulum_dt

from akkudoktoreos.core.databaseabc import (
    UNBOUND_END,
    UNBOUND_START,
    UNBOUND_WINDOW,
    DatabaseBackendABC,
    DatabaseRecordProtocolLoadPhase,
    DatabaseRecordProtocolMixin,
    DatabaseTimestamp,
)
from akkudoktoreos.prediction.elecpriceabc import ElecPriceDataRecord
from akkudoktoreos.utils.datetimeutil import to_datetime as eos_to_datetime
from parity.case import Case
from parity.picklecodec import checked_decode, describe
from parity.targets import datetimeutil as dtu_target

# ---------------------------------------------------------------- pickle


def dumps(value: Any, protocol: int) -> bytes:
    """Return ``pickle.dumps`` of the objects of a description."""
    return pickle.dumps(checked_decode(value), protocol=protocol)


def dumps_each(values: list[Any], protocol: int) -> list[bytes]:
    """Return ``pickle.dumps`` of each description."""
    return [dumps(value, protocol) for value in values]


def _large_value(shape: str, count: int) -> Any:
    """Build a large value from a shape and a count (the Rust test builds the same)."""
    if shape == "ints":
        return list(range(count))
    if shape == "strs":
        return [f"{index:06d}" * 40 for index in range(count)]
    if shape == "str":
        return "".join(chr(0x61 + index % 26) for index in range(count))
    if shape == "bytes":
        return bytes(index % 251 for index in range(count))
    if shape == "dict":
        return {f"k{index}": index for index in range(count)}
    if shape == "shared":
        text = _fresh("shared text")
        return [text] * count
    if shape == "nested":
        value: Any = []
        for _ in range(count):
            value = [value]
        return value
    if shape == "tuples":
        return [(index, -index) for index in range(count)]
    raise ValueError(shape)


def dumps_large(shape: str, count: int, protocol: int) -> bytes:
    """Return ``pickle.dumps`` of a large value built from a shape and a count."""
    return pickle.dumps(_large_value(shape, count), protocol=protocol)


def _error(error: BaseException) -> list[str]:
    return [type(error).__name__, str(error)]


# ``pickle.loads`` is C code: an ``AttributeError`` it raises (``APPEND`` to an object
# without ``append``) has the frame of its caller innermost, which the recorder takes for
# a mistake of the target when that frame is a file of ``parity``. The call runs in a
# frame of its own, named for what it is.
_PICKLE_LOADS = compile("pickle.loads(data)", "<pickle.loads>", "eval")


def _pickle_loads(data: bytes) -> Any:
    return eval(_PICKLE_LOADS, {"pickle": pickle, "data": data})  # noqa: S307 - fixed code


def loads(data: bytes) -> Any:
    """Return the description of ``pickle.loads(data)``."""
    return describe(_pickle_loads(data))


def loads_each(data: list[bytes]) -> list[Any]:
    """Return the description of ``pickle.loads`` of each item, or ``[class, message]``."""
    out: list[Any] = []
    for item in data:
        try:
            out.append({"value": describe(_pickle_loads(item))})
        except Exception as error:
            out.append({"error": _error(error)})
    return out


def _fresh(text: str) -> str:
    return "".join([text[:1], text[1:]])


def _record_dump() -> dict[str, Any]:
    record = ElecPriceDataRecord(
        date_time=eos_to_datetime("2024-10-27T12:00:00+01:00"),
        elecprice_marketprice_wh=0.000123,
    )
    return record.model_dump()


def _measurement_like() -> dict[str, Any]:
    """A dump of the shape of a measurement record: quality dicts with shared strings."""
    measured = "measured"
    quality = {"status": measured, "reset": False, "generation": None}
    return {
        "date_time": pendulum_dt.DateTime(2025, 1, 2, 3, 4, 5, tzinfo=Timezone("UTC")),
        "configured_data": {
            "grid_import_kwh": 12.5,
            "pv_energy_kwh": np.float64(3.25),
        },
        "sample_quality": {
            "grid_import_kwh": dict(quality),
            "pv_energy_kwh": {"status": "estimated", "reset": True, "generation": _fresh("m1")},
        },
    }


def _metadata() -> dict[str, Any]:
    return {
        "version": 1,
        "created": eos_to_datetime("2025-03-01T10:00:00Z", as_string=True),
        "provider_id": "SQLite",
        "compression": True,
        "backend": "SQLiteDatabase",
    }


def _labelled_values() -> list[tuple[str, Any]]:
    berlin = Timezone("Europe/Berlin")
    utc = Timezone("UTC")
    shared_list: list[Any] = [1, 2]
    text = _fresh("repeated text")
    loop_list: list[Any] = []
    loop_list.append(loop_list)
    loop_dict: dict[str, Any] = {}
    loop_dict["self"] = loop_dict
    inner: list[Any] = []
    tuple_loop = (inner, 1)
    inner.append(tuple_loop)
    inner4: list[Any] = []
    tuple4_loop = (inner4, 1, 2, 3)
    inner4.append(tuple4_loop)
    fixed = FixedTimezone(3600, None)
    values: list[tuple[str, Any]] = [
        ("none", None),
        ("true", True),
        ("false", False),
        ("int 0", 0),
        ("int 255", 255),
        ("int 256", 256),
        ("int 65535", 65535),
        ("int 65536", 65536),
        ("int -1", -1),
        ("int 2**31-1", 2**31 - 1),
        ("int 2**31", 2**31),
        ("int -2**31", -(2**31)),
        ("int -2**31-1", -(2**31) - 1),
        ("int 2**63-1", 2**63 - 1),
        ("int -2**63", -(2**63)),
        ("int 2**63", 2**63),
        ("int -2**63-1", -(2**63) - 1),
        ("int 2**64", 2**64),
        ("int -128", -128),
        ("int -129", -129),
        ("int 2**2040", 2**2040),
        ("int -2**2047", -(2**2047)),
        ("int 2**2047", 2**2047),
        ("float", 0.1),
        ("float -0.0", -0.0),
        ("float nan", float("nan")),
        ("float inf", float("inf")),
        ("str empty", ""),
        ("str one latin-1", "é"),
        ("str one euro", "€"),
        ("str astral", "\U0001f600x"),
        ("str 255 bytes", _fresh("a" * 255)),
        ("str 256 bytes", _fresh("b" * 256)),
        ("str interned", sys.intern("date_time")),
        ("bytes empty", b""),
        ("bytes one", b"\x00"),
        ("bytes 255", bytes(range(255))),
        ("bytes 256", bytes(range(256))),
        ("tuple empty", ()),
        ("tuple 1", (1,)),
        ("tuple 2", (1, "x")),
        ("tuple 3", (1, 2, 3)),
        ("tuple 4", (1, 2, 3, 4)),
        ("tuple repeated", ((1, 2), (1, 2))),
        ("tuple shared", [(5, 6)] * 3),
        ("list empty", []),
        ("list 1", [1]),
        ("list 2", [1, 2]),
        ("list shared", [shared_list, shared_list, {"a": shared_list}]),
        ("strs shared", [text, text, (text,)]),
        ("strs equal not shared", [_fresh("equal text"), _fresh("equal text")]),
        ("list self", loop_list),
        ("dict self", loop_dict),
        ("tuple in its list", tuple_loop),
        ("tuple of 4 in its list", tuple4_loop),
        ("dict empty", {}),
        ("dict 1", {"a": 1}),
        ("dict 2", {"a": 1, "b": 2}),
        ("dict int keys", {1: "a", -5: "b", 2**70: "c"}),
        ("dict tuple keys", {(1, 2): None, ("x",): True}),
        ("unbound window", UNBOUND_WINDOW),
        ("unbound window twice", [UNBOUND_WINDOW, UNBOUND_WINDOW]),
        ("class", datetime.datetime),
        ("enum", DatabaseRecordProtocolLoadPhase.FULL),
        ("enums", [DatabaseRecordProtocolLoadPhase.INITIAL] * 2),
        ("pendulum utc", pendulum.DateTime(2024, 10, 27, 12, 34, 56, 789, tzinfo=utc)),
        ("pendulum berlin", pendulum.DateTime(2024, 10, 27, 2, 30, tzinfo=berlin, fold=1)),
        ("pendulum naive", pendulum.DateTime(2024, 1, 1)),
        ("pendulum fixed", pendulum.DateTime(2024, 1, 1, tzinfo=fixed)),
        ("pendulum fixed named", pendulum.DateTime(2024, 1, 1, tzinfo=FixedTimezone(-1800, "x"))),
        ("pydantic utc", pendulum_dt.DateTime(2024, 5, 6, 7, 8, 9, tzinfo=utc)),
        ("pydantic stdlib zone", pendulum_dt.DateTime(2024, 5, 6, tzinfo=datetime.timezone.utc)),
        ("stdlib naive", datetime.datetime(2024, 3, 4, 5, 6, 7, 8)),
        ("stdlib fold", datetime.datetime(2024, 10, 27, 2, 30, fold=1)),
        ("stdlib utc", datetime.datetime(1, 1, 1, tzinfo=datetime.timezone.utc)),
        (
            "stdlib named zone",
            datetime.datetime(
                9999,
                12,
                31,
                23,
                59,
                59,
                999999,
                tzinfo=datetime.timezone(datetime.timedelta(hours=-3, microseconds=5), "W"),
            ),
        ),
        (
            "stdlib zoneinfo",
            datetime.datetime(2024, 7, 1, tzinfo=zoneinfo.ZoneInfo("Europe/Berlin")),
        ),
        (
            "zoneinfo no cache",
            datetime.datetime(2024, 7, 1, tzinfo=zoneinfo.ZoneInfo.no_cache("Europe/Paris")),
        ),
        ("zones shared", [utc, utc, berlin, Timezone("UTC")]),
        ("utc twice", [datetime.timezone.utc, datetime.timezone(datetime.timedelta(0))]),
        ("timedelta", datetime.timedelta(days=-3, seconds=5, microseconds=7)),
        ("duration", pendulum.duration(years=1, months=2, days=3, seconds=4)),
        ("pydantic duration", pendulum_dt.Duration(hours=5)),
        ("float64", np.float64(0.1)),
        ("float64 pair", [np.float64(1.5), np.float64(-2.5)]),
        ("record dump", _record_dump()),
        ("record dumps", [_record_dump(), _record_dump()]),
        ("measurement-like dump", _measurement_like()),
        ("metadata", _metadata()),
        ("nested 30", _large_value("nested", 30)),
    ]
    return values


def _random_float(rng: random.Random) -> float:
    return struct.unpack("<d", rng.getrandbits(64).to_bytes(8, "little"))[0]


def _random_text(rng: random.Random) -> str:
    alphabet = "abé€\U0001f600 _\n'\"\\"
    length = rng.choice([0, 1, 2, 5, 30, 300])
    text = "".join(rng.choice(alphabet) for _ in range(length))
    if rng.random() < 0.2:
        return sys.intern(text)
    return _fresh(text)


def _random_value(rng: random.Random, depth: int, pool: list[Any]) -> Any:
    utc = Timezone("UTC")
    kinds = ["none", "bool", "int", "big", "float", "str", "bytes", "datetime", "delta"]
    kinds += ["float64", "shared"]
    if depth < 4:
        kinds += ["tuple", "list", "dict"] * 2
    kind = rng.choice(kinds)
    if kind == "shared" and pool:
        return rng.choice(pool)
    if kind in ("none", "shared"):
        return None
    if kind == "bool":
        return rng.random() < 0.5
    if kind == "int":
        return rng.randint(-(2**40), 2**40) >> rng.randint(0, 40)
    if kind == "big":
        return rng.getrandbits(rng.randint(64, 200)) * rng.choice([1, -1])
    if kind == "float":
        return _random_float(rng)
    if kind == "str":
        value: Any = _random_text(rng)
    elif kind == "bytes":
        value = rng.randbytes(rng.choice([0, 1, 2, 40]))
    elif kind == "datetime":
        seconds = rng.randint(0, 4_000_000_000)
        tz: Any = rng.choice(
            [utc, Timezone("Europe/Berlin"), FixedTimezone(rng.randint(-50000, 50000))]
        )
        value = pendulum_dt.DateTime.fromtimestamp(seconds, tz=tz).add(
            microseconds=rng.randint(0, 999999)
        )
    elif kind == "delta":
        value = datetime.timedelta(microseconds=rng.randint(-(10**15), 10**15))
    elif kind == "float64":
        value = np.float64(_random_float(rng))
    elif kind == "tuple":
        value = tuple(
            _random_value(rng, depth + 1, pool) for _ in range(rng.choice([1, 2, 3, 4, 6]))
        )
    elif kind == "list":
        value = [_random_value(rng, depth + 1, pool) for _ in range(rng.randint(0, 6))]
    else:
        value = {}
        for _ in range(rng.randint(0, 6)):
            key: Any = _random_text(rng) if rng.random() < 0.8 else rng.randint(-5, 5)
            value[key] = _random_value(rng, depth + 1, pool)
    pool.append(value)
    return value


def _pickle_cases() -> list[Case]:
    single = Case(
        "database/core/pickle/dumps",
        dumps,
        "pickle.dumps with protocols 4 and 5 of every int size, float, str and bytes length "
        "class, tuples of 0 to 4 items, shared and self-referencing containers, a tuple "
        "reached again inside its own items, globals, an enum, date-times of pendulum, "
        "pydantic and the standard library with every kind of zone, durations, "
        "numpy.float64, a record dump and the metadata dict.",
    )
    each = Case(
        "database/core/pickle/dumps_each",
        dumps_each,
        "pickle.dumps of random nested values (seed 1301): containers, shared objects, "
        "interned and fresh strings, full-mantissa floats, big ints, date-times, "
        "timedeltas and numpy.float64.",
    )
    large = Case(
        "database/core/pickle/dumps_large",
        dumps_large,
        "pickle.dumps of large values: batches of 1000 items (999 to 2001), frames "
        "committed at 64 KiB, str and bytes payloads written outside a frame.",
    )
    load = Case(
        "database/core/pickle/loads",
        loads,
        "pickle.loads of hand-made streams: every error of the opcodes the database "
        "reads, mark and memo handling, truncated data, unknown opcodes, constructor "
        "errors of date-times, durations and zones.",
    )
    load_each = Case(
        "database/core/pickle/loads_each",
        loads_each,
        "pickle.loads of the pickles of dumps_each and of every prefix of a record dump.",
    )
    labelled = _labelled_values()
    for protocol in (4, 5):
        for label, value in labelled:
            single.call(f"{label}, protocol {protocol}", describe(value), protocol)
    rng = random.Random(1301)  # noqa: S311 - seeded inputs, not secrets
    descriptions = []
    for _ in range(120):
        descriptions.append(describe(_random_value(rng, 0, [])))
    each.call("random values, protocol 5", descriptions, 5)
    each.call("random values, protocol 4", descriptions[:40], 4)
    for shape, counts in (
        ("ints", (999, 1000, 1001, 1999, 2000, 2001, 20000)),
        ("dict", (999, 1000, 1001, 2000, 2001)),
        ("tuples", (1001,)),
        ("strs", (300,)),
        ("str", (65535, 65536, 70000)),
        ("bytes", (65535, 65536)),
        ("shared", (3000,)),
        ("nested", (900,)),
    ):
        for count in counts:
            large.call(f"{shape} {count}", shape, count, 5)
    large.call("strs 300, protocol 4", "strs", 300, 4)

    streams = _hand_made_streams()
    for label, data in streams:
        load.call(label, data)
    record_pickle = pickle.dumps(_record_dump(), protocol=pickle.HIGHEST_PROTOCOL)
    load_each.call(
        "round trip of dumps_each", [pickle.dumps(checked_decode(d), 5) for d in descriptions]
    )
    load_each.call(
        "round trip of the labelled values",
        # Enum members are not read: the database stores none (the reader refuses them).
        [
            pickle.dumps(value, protocol=5)
            for label, value in labelled
            if not label.startswith("enum")
        ],
    )
    load_each.call(
        "prefixes of a record pickle",
        [record_pickle[:end] for end in range(len(record_pickle) + 1)],
    )
    return [single, each, large, load, load_each]


def _hand_made_streams() -> list[tuple[str, bytes]]:
    dt_global = b"\x8c\x11pendulum.datetime\x8c\x08DateTime\x93"
    utc_zone = (
        b"\x8c\x08builtins\x8c\x07getattr\x93\x8c\x14pendulum.tz.timezone\x8c\x08Timezone"
        b"\x93\x8c\t_unpickle\x86R"
    )
    std_delta = b"\x8c\x08datetime\x8c\ttimedelta\x93"

    def pendulum_dt_stream(fields: bytes, tz: bytes) -> bytes:
        return b"\x80\x05" + dt_global + b"(" + fields + tz + b"tR."

    good_fields = b"M\xe8\x07K\x01K\x02K\x03K\x04K\x05K\x06"
    streams: list[tuple[str, bytes]] = [
        ("empty", b""),
        ("only proto", b"\x80\x05"),
        ("protocol 6", b"\x80\x06N."),
        ("protocol 0 stop", b"N."),
        ("stop on empty stack", b"\x80\x05."),
        ("stop on mark", b"(."),
        ("unknown opcode z", b"z"),
        ("unknown opcode 0xff", b"\xff"),
        ("unknown opcode quote", b"'"),
        ("unknown opcode backslash", b"\\"),
        ("unknown opcode 0x99", b"\x99"),
        ("trailing data", b"K\x01.garbage"),
        ("truncated BININT", b"J\x01\x02"),
        ("truncated SHORT_BINUNICODE", b"\x8c\x05ab"),
        ("truncated BINUNICODE8", b"\x8d\x01\x00"),
        ("BINUNICODE8 too long", b"\x8d" + (2**63).to_bytes(8, "little")),
        ("BINBYTES8 too long", b"\x8e" + (2**64 - 1).to_bytes(8, "little")),
        ("BINUNICODE8 near max", b"\x8d" + (2**63 - 1).to_bytes(8, "little")),
        ("FRAME too long", b"\x95" + (2**63).to_bytes(8, "little")),
        ("FRAME near max", b"\x95" + (2**63 - 5).to_bytes(8, "little")),
        ("FRAME longer than data", b"\x80\x05\x95\x10\x00\x00\x00\x00\x00\x00\x00N."),
        ("FRAME short", b"\x80\x05\x95\x01\x00\x00\x00\x00\x00\x00\x00N."),
        ("bad utf-8 start", b"\x8c\x01\xff."),
        ("bad utf-8 continuation", b"\x8c\x03\xe1\x80A."),
        ("bad utf-8 end", b"\x8c\x02\xe1\x80."),
        ("bad utf-8 overlong", b"\x8c\x02\xc0\x80."),
        ("bad utf-8 surrogate cut", b"\x8c\x02\xed\xa0."),
        ("LONG1 empty", b"\x8a\x00."),
        ("LONG1 negative", b"\x8a\x02\x00\xff."),
        ("LONG4 negative count", b"\x8b\xff\xff\xff\xff"),
        ("LONG4", b"\x8b\x03\x00\x00\x00\x01\x02\x83."),
        ("BININT negative", b"J\xff\xff\xff\xff."),
        ("BINFLOAT", b"G\x7f\xf8\x00\x00\x00\x00\x00\x01."),
        ("POP empty", b"0"),
        ("POP mark", b"(0N."),
        ("POP below mark", b"N(K\x01000."),
        ("POP_MARK no mark", b"1"),
        ("POP_MARK", b"N(K\x01K\x021."),
        ("DUP empty", b"2"),
        ("DUP", b"]2a."),
        ("DUP at mark", b"N(2"),
        ("TUPLE no mark", b"t"),
        ("TUPLE1 empty", b"\x85"),
        ("TUPLE3 over mark", b"K\x01(K\x02K\x03\x87."),
        ("TUPLE2", b"K\x01K\x02\x86."),
        ("LIST", b"(K\x01K\x02l."),
        ("DICT odd", b"(K\x01d"),
        ("DICT", b"(\x8c\x01aK\x01\x8c\x01bK\x02\x8c\x01aK\x03d."),
        ("DICT unhashable", b"(]K\x01d"),
        ("DICT unhashable in tuple", b"(K\x01]}\x86K\x01d"),
        ("DICT equal number keys", b"(K\x01K\x01\x88K\x02G?\xf0\x00\x00\x00\x00\x00\x00K\x03d."),
        ("APPEND empty", b"a"),
        ("APPEND one", b"]a"),
        ("APPEND to dict", b"}K\x01a"),
        ("APPEND to none", b"NK\x01a"),
        ("APPEND to datetime", pendulum_dt_stream(good_fields, b"N")[:-1] + b"K\x01a"),
        ("APPENDS nothing", b"](e."),
        ("APPENDS no mark", b"]e"),
        ("APPENDS at mark", b"(K\x01e"),
        ("APPENDS to str", b"\x8c\x02ab(K\x01e"),
        ("SETITEM empty", b"s"),
        ("SETITEM one", b"Ns"),
        ("SETITEM to str", b"\x8c\x02abK\x01K\x02s"),
        ("SETITEM to tuple", b"K\x01\x85K\x01K\x02s"),
        ("SETITEM unhashable key", b"}]K\x02s"),
        ("SETITEMS odd", b"}(K\x01u"),
        ("SETITEMS nothing", b"}(u."),
        ("SETITEMS at mark", b"(K\x01K\x02u"),
        ("SETITEMS overwrite", b"}(K\x01K\x02K\x01K\x03u."),
        ("BINGET missing", b"h\x05"),
        ("LONG_BINGET missing", b"j\x00\x01\x00\x00"),
        ("BINPUT empty", b"q\x00"),
        ("BINPUT and get", b"]q\x07h\x07\x86."),
        ("LONG_BINPUT and get", b"]r\x00\x00\x01\x00j\x00\x00\x01\x00\x86."),
        ("MEMOIZE after BINPUT", b"]q\x05]\x94h\x01h\x05\x86."),
        ("MEMOIZE empty", b"\x94"),
        ("MEMOIZE at mark", b"N(\x94"),
        ("PERSID", b"Pabc\n."),
        ("PERSID no line", b"P"),
        ("BINPERSID", b"NQ"),
        ("BINPERSID empty", b"Q"),
        ("EXT1 zero", b"\x82\x00"),
        ("EXT1", b"\x82\x05"),
        ("EXT2", b"\x83\x05\x01"),
        ("EXT4 negative", b"\x84\x00\x00\x00\x80"),
        ("EXT4", b"\x84\x05\x00\x00\x00"),
        ("EXT4 truncated", b"\x84\x05"),
        ("NEXT_BUFFER", b"\x97"),
        ("STACK_GLOBAL empty", b"\x93"),
        ("STACK_GLOBAL one", b"\x8c\x01a\x93"),
        ("STACK_GLOBAL not str", b"K\x01\x8c\x01a\x93"),
        ("STACK_GLOBAL at mark", b"\x8c\x01a(\x8c\x01b\x93"),
        ("REDUCE empty", b"R"),
        ("REDUCE one", b")R"),
        ("REDUCE args not tuple", b"NK\x01R"),
        ("REDUCE none", b"N)R"),
        ("REDUCE int", b"K\x01)R"),
        ("REDUCE str", b"\x8c\x01a)R"),
        ("REDUCE list", b"])R"),
        (
            "REDUCE unbound window",
            b"\x80\x05\x8c\x1eakkudoktoreos.core.databaseabc\x8c\x0eUNBOUND_WINDOW\x93)R",
        ),
        (
            "global unbound window",
            b"\x80\x05\x8c\x1eakkudoktoreos.core.databaseabc\x8c\x0eUNBOUND_WINDOW\x93.",
        ),
        ("GLOBAL protocol 4", b"\x80\x04cdatetime\ndatetime\n."),
        ("GLOBAL truncated", b"\x80\x04cdatetime"),
        ("GLOBAL empty module", b"\x80\x04c\n"),
        ("BUILD empty", b"b"),
        ("BUILD one", b"Nb"),
        ("BUILD at mark", b"N(Nb"),
        ("pendulum date-time", pendulum_dt_stream(good_fields, b"N")),
        (
            "pendulum date-time utc",
            pendulum_dt_stream(good_fields, utc_zone + b"\x8c\x03UTCK\x01\x86R"),
        ),
        (
            "pendulum date-time month 13",
            pendulum_dt_stream(b"M\xe8\x07K\x0dK\x02K\x03K\x04K\x05K\x06", b"N"),
        ),
        (
            "pendulum date-time year 0",
            pendulum_dt_stream(b"K\x00K\x01K\x01K\x00K\x00K\x00K\x00", b"N"),
        ),
        (
            "pendulum date-time day 30 february",
            pendulum_dt_stream(b"M\xe8\x07K\x02K\x1eK\x00K\x00K\x00K\x00", b"N"),
        ),
        (
            "pendulum date-time hour 24",
            pendulum_dt_stream(b"M\xe8\x07K\x02K\x01K\x18K\x00K\x00K\x00", b"N"),
        ),
        (
            "pendulum date-time microsecond",
            pendulum_dt_stream(b"M\xe8\x07K\x02K\x01K\x00K\x00K\x00J@B\x0f\x00", b"N"),
        ),
        (
            "pendulum date-time year too big",
            pendulum_dt_stream(b"J\x00\x00\x01\x00K\x01K\x01K\x00K\x00K\x00K\x00", b"N"),
        ),
        (
            "pendulum date-time year beyond C int",
            pendulum_dt_stream(b"\x8a\x05\x00\x00\x00\x00\x01K\x01K\x01K\x00K\x00K\x00K\x00", b"N"),
        ),
        ("pendulum date-time bad tz", pendulum_dt_stream(good_fields, b"K\x01")),
        (
            "pendulum date-time bad tz and month",
            pendulum_dt_stream(b"M\xe8\x07K\x0dK\x02K\x03K\x04K\x05K\x06", b"K\x01"),
        ),
        ("pendulum date-time str tz", pendulum_dt_stream(good_fields, b"\x8c\x03UTC")),
        ("unknown zone key", b"\x80\x05" + utc_zone + b"\x8c\x08Mars/OneK\x01\x86R."),
        ("zone no cache", b"\x80\x05" + utc_zone + b"\x8c\rEurope/BerlinK\x00\x86R."),
        (
            "zones from cache twice",
            b"\x80\x05" + utc_zone + b"\x94\x8c\x03UTCK\x01\x86Rh\x00\x8c\x03UTC\x88\x86R\x86.",
        ),
        ("timedelta", b"\x80\x05" + std_delta + b"J\xff\xff\xff\xffK\x05M\x10\x27\x87R."),
        (
            "timedelta normalizes",
            b"\x80\x05" + std_delta + b"K\x00J\x00\xa3\x02\x00J@B\x0f\x00\x87R.",
        ),
        ("timedelta overflow", b"\x80\x05" + std_delta + b"J\x00\xca\x9a;K\x00K\x00\x87R."),
        (
            "stdlib datetime state",
            b"\x80\x05\x8c\x08datetime\x8c\x08datetime\x93C\n\x07\xe8\x8a\x1b\x02\x1e\x00\x00\x00\x01\x85R.",
        ),
        (
            "stdlib datetime bad tz state",
            b"\x80\x05\x8c\x08datetime\x8c\x08datetime\x93C\n\x07\xe8\x0a\x1b\x02\x1e\x00\x00\x00\x01K\x01\x86R.",
        ),
        (
            "fixed zone",
            b"\x80\x05\x8c\x14pendulum.tz.timezone\x8c\rFixedTimezone\x93M\x10\x0e\x8c\x06+01:00\x94\x86R}"
            b"(\x8c\x05_nameh\x00\x8c\x07_offsetM\x10\x0e\x8c\n_utcoffset"
            + std_delta
            + b"K\x00M\x10\x0eK\x00\x87Rub.",
        ),
    ]
    return streams


# ---------------------------------------------------------------- timestamps


def _timestamp(desc: Any) -> Any:
    if desc == "UNBOUND_START":
        return UNBOUND_START
    if desc == "UNBOUND_END":
        return UNBOUND_END
    return DatabaseTimestamp(desc["ts"])


def _outcome(function: Any) -> Any:
    try:
        return function()
    except Exception as error:
        return {"error": _error(error)}


def compare(left: Any, right: Any) -> list[Any]:
    """Return ``[<, <=, >, >=, ==, !=, hash equal]`` of two timestamps or sentinels."""
    a, b = _timestamp(left), _timestamp(right)
    return [a < b, a <= b, a > b, a >= b, a == b, a != b, hash(a) == hash(b)]


def compare_key(key: bytes, right: Any) -> list[Any]:
    """Return ``key < b``, ``<=``, ``>``, ``>=`` of an LMDB key with a timestamp or sentinel."""
    b = _timestamp(right)
    return [
        _outcome(lambda: key < b),
        _outcome(lambda: key <= b),
        _outcome(lambda: key > b),
        _outcome(lambda: key >= b),
    ]


def bisect_left(items: list[Any], x: Any) -> int:
    """Return ``bisect.bisect_left`` over timestamps and sentinels."""
    return bisect.bisect_left([_timestamp(item) for item in items], _timestamp(x))


def bisect_right(items: list[Any], x: Any) -> int:
    """Return ``bisect.bisect_right`` over timestamps and sentinels."""
    return bisect.bisect_right([_timestamp(item) for item in items], _timestamp(x))


def from_datetime(dt: Any) -> str:
    """Return ``DatabaseTimestamp.from_datetime`` of a date-time descriptor."""
    result = DatabaseTimestamp.from_datetime(dtu_target.decode(dt))
    if type(result) is not DatabaseTimestamp:
        raise TypeError(type(result))
    return str(result)


def from_datetime_each(dts: list[Any]) -> list[Any]:
    """Return ``from_datetime`` of each descriptor, or ``{"error": [class, message]}``."""
    return [_outcome(lambda dt=dt: from_datetime(dt)) for dt in dts]


def to_datetime(text: Any) -> Any:
    """Return the descriptor of ``DatabaseTimestamp.to_datetime`` of a timestamp."""
    return dtu_target.encode(DatabaseTimestamp.to_datetime(_timestamp(text)))


def timestamp_after(text: str) -> str:
    """Return ``_db_timestamp_after`` of a timestamp."""
    return str(DatabaseRecordProtocolMixin._db_timestamp_after(None, DatabaseTimestamp(text)))  # type: ignore[arg-type]


def key_to_timestamp(key: bytes) -> str:
    """Return ``_db_key_to_timestamp`` of a key."""
    result = DatabaseRecordProtocolMixin._db_key_to_timestamp(None, key)  # type: ignore[arg-type]
    if type(result) is not DatabaseTimestamp:
        raise TypeError(type(result))
    return str(result)


def key_from_timestamp(ts: Any) -> bytes:
    """Return ``_db_key_from_timestamp`` of a timestamp or sentinel."""
    return DatabaseRecordProtocolMixin._db_key_from_timestamp(None, _timestamp(ts))  # type: ignore[arg-type]


def timestamp_repr(ts: Any) -> list[str]:
    """Return ``[repr(ts), str(ts)]``."""
    value = _timestamp(ts)
    return [repr(value), str(value)]


def _dt(fields: list[int], tz: Any, cls: str = "pydantic", fold: int = 0) -> dict[str, Any]:
    return {"kind": "datetime", "class": cls, "fields": fields, "fold": fold, "tz": tz}


def _timestamp_cases() -> list[Case]:
    names = [
        {"ts": "20241027T123456Z"},
        {"ts": "20241027T123457Z"},
        {"ts": "20241027T12345Z"},
        {"ts": ""},
        {"ts": "UNBOUND_START"},
        {"ts": "UNBOUND_END"},
        {"ts": "V"},
        {"ts": "UNBOUND_D"},
        {"ts": "zzz"},
        {"ts": "é"},
        "UNBOUND_START",
        "UNBOUND_END",
    ]
    comparisons = Case(
        "database/core/timestamp/compare",
        compare,
        "Comparisons of DatabaseTimestamp and the sentinels in every order: a sentinel on "
        "the left compares by _is_start, a timestamp on the left as str with the text of "
        "the sentinel.",
    )
    for left in names:
        for right in names:
            comparisons.call(f"{left} vs {right}", copy.deepcopy(left), copy.deepcopy(right))
    keys = Case(
        "database/core/timestamp/compare_key",
        compare_key,
        "Comparisons of an LMDB key (bytes) with a sentinel (the reflected method) and "
        "with a DatabaseTimestamp (TypeError).",
    )
    for key in (b"20241027T123456Z", b"", b"\xff", b"UNBOUND_START"):
        for right in ("UNBOUND_START", "UNBOUND_END", {"ts": "20241027T123456Z"}):
            keys.call(f"{key!r} vs {right}", key, right)
    left_case = Case(
        "database/core/timestamp/bisect_left",
        bisect_left,
        "bisect.bisect_left over sorted timestamps with sentinels as items and as the "
        "probe, and over unsorted lists.",
    )
    right_case = Case(
        "database/core/timestamp/bisect_right",
        bisect_right,
        "bisect.bisect_right over the lists of bisect_left.",
    )
    lists = {
        "empty": [],
        "sorted": [{"ts": f"2024010{day}T000000Z"} for day in range(1, 8)],
        "with sentinels": [
            "UNBOUND_START",
            {"ts": "20240101T000000Z"},
            {"ts": "20240102T000000Z"},
            "UNBOUND_END",
        ],
        "unsorted": [
            {"ts": "20240105T000000Z"},
            "UNBOUND_END",
            {"ts": "20240101T000000Z"},
            "UNBOUND_START",
        ],
        "duplicates": [{"ts": "20240101T000000Z"} for _ in range(3)]
        + [{"ts": "20240102T000000Z"} for _ in range(2)],
    }
    probes = [
        {"ts": "20240101T000000Z"},
        {"ts": "20240103T120000Z"},
        {"ts": "20240102T000000Z"},
        {"ts": "20231231T000000Z"},
        {"ts": "20240108T000000Z"},
        "UNBOUND_START",
        "UNBOUND_END",
    ]
    for list_name, items in lists.items():
        for probe in probes:
            left_case.call(f"{list_name}, {probe}", copy.deepcopy(items), copy.deepcopy(probe))
            right_case.call(f"{list_name}, {probe}", copy.deepcopy(items), copy.deepcopy(probe))

    utc = {"type": "Timezone", "key": "UTC"}
    berlin = {"type": "Timezone", "key": "Europe/Berlin"}
    froms = Case(
        "database/core/timestamp/from_datetime",
        from_datetime,
        "DatabaseTimestamp.from_datetime of date-times of pendulum, pydantic and the "
        "standard library in UTC, zones, fixed offsets and naive, and of None.",
    )
    labelled = [
        ("pydantic utc", _dt([2024, 10, 27, 12, 34, 56, 789], utc)),
        ("pendulum berlin fold 0", _dt([2024, 10, 27, 2, 30, 0, 0], berlin, "pendulum")),
        ("pendulum berlin fold 1", _dt([2024, 10, 27, 2, 30, 0, 0], berlin, "pendulum", 1)),
        ("pendulum berlin gap", _dt([2024, 3, 31, 2, 30, 0, 0], berlin, "pendulum")),
        ("fixed offset", _dt([2024, 1, 1, 0, 0, 0, 0], {"type": "FixedTimezone", "offset": 5400})),
        (
            "year 1 east of utc",
            _dt([1, 1, 1, 0, 30, 0, 0], {"type": "FixedTimezone", "offset": 3600}),
        ),
        (
            "year 9999 west of utc",
            _dt([9999, 12, 31, 23, 0, 0, 0], {"type": "FixedTimezone", "offset": -7200}),
        ),
        ("year 999", _dt([999, 5, 5, 5, 5, 5, 5], utc)),
        ("naive pendulum", _dt([2024, 1, 1, 0, 0, 0, 0], None, "pendulum")),
        (
            "pendulum with stdlib zone",
            _dt([2024, 1, 1, 0, 0, 0, 0], {"type": "timezone", "offset_us": 0}, "pendulum"),
        ),
        (
            "pendulum with zoneinfo",
            _dt([2024, 1, 1, 0, 0, 0, 0], {"type": "ZoneInfo", "key": "UTC"}, "pendulum"),
        ),
        (
            "stdlib aware",
            _dt([2024, 1, 1, 0, 0, 0, 0], {"type": "timezone", "offset_us": 0}, "stdlib"),
        ),
        ("stdlib naive", _dt([2024, 1, 1, 0, 0, 0, 0], None, "stdlib")),
        ("none", None),
    ]
    for label, dt in labelled:
        froms.call(label, dt)
    froms_each = Case(
        "database/core/timestamp/from_datetime_each",
        from_datetime_each,
        "DatabaseTimestamp.from_datetime of random instants (seed 1302) in random zones.",
    )
    rng = random.Random(1302)  # noqa: S311 - seeded inputs, not secrets
    zones = [
        utc,
        berlin,
        {"type": "Timezone", "key": "America/New_York"},
        {"type": "Timezone", "key": "Asia/Kolkata"},
    ]
    dts = []
    for _ in range(300):
        moment = pendulum.from_timestamp(rng.randint(-62_000_000_000, 250_000_000_000), tz="UTC")
        dts.append(
            _dt(
                [
                    moment.year,
                    moment.month,
                    moment.day,
                    moment.hour,
                    moment.minute,
                    moment.second,
                    rng.randint(0, 999999),
                ],
                rng.choice(zones),
                rng.choice(["pydantic", "pendulum"]),
                rng.randint(0, 1),
            )
        )
    # A JSON round trip: no two descriptors share a part (the recorder records aliases).
    froms_each.call("random instants", json.loads(json.dumps(dts)))

    tos = Case(
        "database/core/timestamp/to_datetime",
        to_datetime,
        "DatabaseTimestamp.to_datetime of canonical timestamps, of other texts "
        "to_datetime parses, and of texts it refuses (the sentinels among them).",
    )
    for text in (
        "20241027T123456Z",
        "00010101T000000Z",
        "99991231T235959Z",
        "20240229T120000Z",
        "20230229T120000Z",
        "20241027T123456",
        "2024-10-27T12:34:56+02:00",
        "20241027",
        "",
        "garbage",
        "UNBOUND_START",
    ):
        tos.call(repr(text), {"ts": text})
    tos.call("sentinel UNBOUND_END", "UNBOUND_END")
    afters = Case(
        "database/core/timestamp/timestamp_after",
        timestamp_after,
        "_db_timestamp_after: one second later, over minute, day, year and leap-day "
        "boundaries, at the end of year 9999 (OverflowError) and of a text to_datetime "
        "refuses.",
    )
    for text in (
        "20241027T123456Z",
        "20241231T235959Z",
        "20240228T235959Z",
        "20240229T235959Z",
        "99991231T235959Z",
        "2024-10-27T12:34:56+02:00",
        "nonsense",
    ):
        afters.call(text, text)
    key_to = Case(
        "database/core/timestamp/key_to_timestamp",
        key_to_timestamp,
        "_db_key_to_timestamp of UTF-8 keys and of keys that are no UTF-8.",
    )
    for key in (
        b"20241027T123456Z",
        b"",
        b"\xc3\xa9",
        b"\xff",
        b"ab\xe1\x80",
        b"__metadata__",
        b"\xed\xa0\x80",
    ):
        key_to.call(repr(key), key)
    key_from = Case(
        "database/core/timestamp/key_from_timestamp",
        key_from_timestamp,
        "_db_key_from_timestamp of timestamps and of the sentinels.",
    )
    for ts in ({"ts": "20241027T123456Z"}, {"ts": "é€"}, "UNBOUND_START", "UNBOUND_END"):
        key_from.call(str(ts), ts)
    reprs = Case(
        "database/core/timestamp/timestamp_repr",
        timestamp_repr,
        "repr and str of timestamps and sentinels.",
    )
    for ts in (
        {"ts": "20241027T123456Z"},
        {"ts": "it's"},
        {"ts": "a\nb"},
        "UNBOUND_START",
        "UNBOUND_END",
    ):
        reprs.call(str(ts), ts)
    return [
        comparisons,
        keys,
        left_case,
        right_case,
        froms,
        froms_each,
        tos,
        afters,
        key_to,
        key_from,
        reprs,
    ]


# ---------------------------------------------------------------- compression


def serialize_data(data: bytes, compression_level: int, mtime: float) -> bytes:
    """Return ``DatabaseBackendABC.serialize_data`` at a level, with ``time.time()`` pinned."""
    backend = types.SimpleNamespace(
        compression=compression_level > 0, compression_level=compression_level
    )
    with mock.patch("time.time", return_value=mtime):
        return DatabaseBackendABC.serialize_data(backend, data)  # type: ignore[arg-type]


def serialize_data_each(data: list[bytes], levels: list[int], mtimes: list[float]) -> list[bytes]:
    """Return ``serialize_data`` of each element."""
    return [serialize_data(d, level, mtime) for d, level, mtime in zip(data, levels, mtimes)]


def deserialize_data(data: bytes) -> bytes:
    """Return ``DatabaseBackendABC.deserialize_data``."""
    return DatabaseBackendABC.deserialize_data(None, data)  # type: ignore[arg-type]


def _member(data: bytes, flags: int = 0, extra: bytes = b"", mtime: int = 0) -> bytes:
    raw = zlib.compress(data, 6, -15)
    header = b"\x1f\x8b\x08" + bytes([flags]) + mtime.to_bytes(4, "little") + b"\x00\xff"
    if flags & 4:
        header += len(extra).to_bytes(2, "little") + extra
    if flags & 8:
        header += b"name.txt\x00"
    if flags & 16:
        header += b"a comment\x00"
    if flags & 2:
        header += b"\x12\x34"
    trailer = (zlib.crc32(data)).to_bytes(4, "little") + (len(data) & 0xFFFFFFFF).to_bytes(
        4, "little"
    )
    return header + raw + trailer


def _compression_cases() -> list[Case]:
    record_pickle = pickle.dumps(_record_dump(), protocol=pickle.HIGHEST_PROTOCOL)
    rng = random.Random(1303)  # noqa: S311 - seeded inputs, not secrets
    noise = rng.randbytes(3000)
    repetitive = b"".join(f"{index % 97:03d}".encode() for index in range(40000))
    serialize = Case(
        "database/core/compression/serialize_data",
        serialize_data,
        "serialize_data: gzip.compress at levels 1 to 9 (bytes 4 to 8 are int(time.time()), "
        "pinned), no compression at level 0 and below, zlib's refusal of level 10, and "
        "the struct.error and conversion errors of times out of range.",
    )
    for level in range(-1, 11):
        serialize.call(f"record pickle, level {level}", record_pickle, level, 1_700_000_000.75)
    for label, data in (
        ("empty", b""),
        ("one byte", b"x"),
        ("noise", noise),
        ("repetitive", repetitive),
    ):
        for level in (1, 6, 9):
            serialize.call(f"{label}, level {level}", data, level, 1_234_567_890.0)
    for mtime in (
        0.0,
        0.999,
        -0.5,
        -1.0,
        4294967295.9,
        4294967296.0,
        float("nan"),
        float("inf"),
        float("-inf"),
    ):
        serialize.call(f"mtime {mtime}", b"data", 9, mtime)
    serialize_each = Case(
        "database/core/compression/serialize_data_each",
        serialize_data_each,
        "serialize_data of random data (seed 1303) at random levels and times.",
    )
    count = 60
    chunks = [rng.randbytes(rng.randint(0, 400)) * rng.randint(1, 5) for _ in range(count)]
    levels = [rng.randint(0, 9) for _ in range(count)]
    mtimes = [rng.uniform(0, 4_000_000_000) for _ in range(count)]
    serialize_each.sweep("random data", ("data", "levels", "mtimes"), chunks, levels, mtimes)

    deserialize = Case(
        "database/core/compression/deserialize_data",
        deserialize_data,
        "deserialize_data: gzip members of every header flag, several members with zero "
        "padding, and data that is no gzip (returned as it is where gzip.decompress "
        "raises BadGzipFile; EOFError and zlib.error are raised).",
    )
    good = gzip.compress(record_pickle, 9, mtime=0)
    valid_member = _member(b"hello")
    streams = [
        ("record", good),
        ("plain pickle", record_pickle),
        ("empty", b""),
        ("one magic byte", b"\x1f"),
        ("magic only", b"\x1f\x8b"),
        ("header cut", b"\x1f\x8b\x08\x00\x00"),
        ("method 7", b"\x1f\x8b\x07" + valid_member[3:]),
        ("flags extra", _member(b"extra data", 4, b"xyz")),
        ("flags extra cut", b"\x1f\x8b\x08\x04\x00\x00\x00\x00\x00\xff\x05\x00ab"),
        ("flags name", _member(b"named", 8)),
        ("flags name unterminated", b"\x1f\x8b\x08\x08\x00\x00\x00\x00\x00\xffname"),
        ("flags comment", _member(b"comment", 16)),
        ("flags hcrc", _member(b"hcrc", 2)),
        ("flags all", _member(b"all of them", 2 | 4 | 8 | 16, b"e")),
        ("two members", _member(b"first ") + _member(b"second")),
        ("two members with padding", _member(b"first ") + b"\x00\x00\x00" + _member(b"second")),
        ("member and padding", _member(b"padded") + b"\x00" * 5),
        ("member and garbage", _member(b"data") + b"garbage"),
        ("member and one byte", _member(b"data") + b"\x1f"),
        ("bad crc", valid_member[:-8] + b"\x00\x00\x00\x00" + valid_member[-4:]),
        ("bad length", valid_member[:-4] + b"\x09\x00\x00\x00"),
        ("trailer cut", valid_member[:-3]),
        ("deflate cut", valid_member[:12]),
        ("bad block type", b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\xff\x07\x00"),
        ("bad stored lengths", b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\xff\x01\x05\x00\x00\x00"),
        ("empty member", gzip.compress(b"", mtime=0)),
        ("large", gzip.compress(repetitive * 3, 1, mtime=0)),
    ]
    for label, stream in streams:
        deserialize.call(label, stream)
    return [serialize, serialize_each, deserialize]


def record() -> list[Case]:
    """Record the cases of pickle, timestamps and compression of the database."""
    return [*_pickle_cases(), *_timestamp_cases(), *_compression_cases()]
