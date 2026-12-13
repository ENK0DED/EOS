"""Descriptions of the values that EOS pickles into its database, with their identity.

``pickle.dumps`` writes an object that it saw before as a reference to the first
(``BINGET``): the bytes depend on which places hold one object, not only on the values.
A description therefore numbers every object the pickler memoizes (``"id"``) and writes
a repeated object as ``{"ref": n}``. ``None``, ``bool``, ints of 64 bits and floats are
written as themselves (the pickler does not memoize them); every other value is a dict
with a type tag ``"t"``:

- ``str``: ``{"t": "str", "v": text, "interned": bool, "id": n}``; ``interned`` is
  ``sys._is_interned`` (strings of length 0 and 1 below U+0100 are interned singletons).
- ``int`` beyond 64 bits: ``{"t": "int", "big": "<decimal>"}``.
- ``bytes``: ``{"t": "bytes", "v": data, "id": n}``.
- ``tuple``, ``list``: ``{"t": ..., "items": [...], "id": n}`` (the empty tuple, a
  singleton the pickler does not memoize, has no id).
- ``dict``: ``{"t": "dict", "items": [[key, value], ...], "id": n}`` in insertion order.
- a class, function or ``UNBOUND_WINDOW``: ``{"t": "global", "module": ..., "name": ...}``.
- a date-time: ``{"t": "datetime", "class": [module, qualname], "fields": [7 ints],
  "fold": f, "tz": zone or None, "id": n}``.
- a ``timedelta`` or pendulum ``Duration``: ``{"t": "delta", "class": [...], "dsu":
  [days, seconds, microseconds], "id": n}``.
- a zone of the IANA database (pendulum ``Timezone``, ``zoneinfo.ZoneInfo``): ``{"t":
  "zone", "class": [...], "key": text, "from_cache": int, "id": n}``. The key is plain
  text: which ``str`` object a zone holds as its key is that of the instance the zone
  cache of the process made first, a matter of the history of the process. ``decode``
  passes the interned text, as the module constant ``pendulum.UTC`` does.
- pendulum ``FixedTimezone``: ``{"t": "fixed", "offset": int, "name": str, "utcoffset":
  delta, "id": n}``.
- ``datetime.timezone``: ``{"t": "stdzone", "dsu": [...], "name": str (absent without a
  name), "id": n}``.
- ``numpy.float64``: ``{"t": "float64", "v": float, "id": n}``.
- an ``Enum`` member: ``{"t": "enum", "class": [...], "value": ..., "id": n}``.

``decode`` builds the objects of a description, ``describe`` describes objects, and
``describe(decode(d)) == d`` for every description these targets record.
"""

import datetime
import enum
import importlib
import sys
import types
import zoneinfo
from typing import Any, Callable

import numpy as np
from pendulum.tz.timezone import FixedTimezone

from akkudoktoreos.core.databaseabc import UNBOUND_WINDOW
from parity import codec

_INT64_MIN = -(2**63)
_INT64_MAX = 2**63 - 1


def _class_path(cls: type) -> list[str]:
    return [cls.__module__, cls.__qualname__]


def _import(path: list[str]) -> Any:
    obj: Any = importlib.import_module(path[0])
    for part in path[1].split("."):
        obj = getattr(obj, part)
    return obj


def describe(value: Any) -> Any:
    """Return the description of a value, see the module."""
    ids: dict[int, int] = {}
    keep: list[Any] = []

    def node(obj: Any) -> Any:
        if obj is None or type(obj) is bool:
            return obj
        if type(obj) is int:
            if _INT64_MIN <= obj <= _INT64_MAX:
                return obj
            return {"t": "int", "big": str(obj)}
        if type(obj) is float:
            return obj
        if type(obj) is tuple and not obj:
            return {"t": "tuple", "items": []}
        if obj is UNBOUND_WINDOW:
            return {
                "t": "global",
                "module": "akkudoktoreos.core.databaseabc",
                "name": "UNBOUND_WINDOW",
            }
        if isinstance(obj, (type, types.FunctionType, types.BuiltinFunctionType)):
            return {"t": "global", "module": obj.__module__, "name": obj.__qualname__}
        if id(obj) in ids:
            return {"ref": ids[id(obj)]}
        number = len(ids)
        ids[id(obj)] = number
        keep.append(obj)
        out: dict[str, Any] = body(obj)
        out["id"] = number
        return out

    def body(obj: Any) -> dict[str, Any]:
        kind = type(obj)
        if kind is str:
            return {"t": "str", "v": obj, "interned": sys._is_interned(obj)}
        if kind is bytes:
            return {"t": "bytes", "v": obj}
        if kind is tuple:
            return {"t": "tuple", "items": [node(item) for item in obj]}
        if kind is list:
            return {"t": "list", "items": [node(item) for item in obj]}
        if kind is dict:
            return {"t": "dict", "items": [[node(k), node(v)] for k, v in obj.items()]}
        if isinstance(obj, datetime.datetime):
            return {
                "t": "datetime",
                "class": _class_path(kind),
                "fields": [
                    obj.year,
                    obj.month,
                    obj.day,
                    obj.hour,
                    obj.minute,
                    obj.second,
                    obj.microsecond,
                ],
                "fold": obj.fold,
                "tz": node(obj.tzinfo),
            }
        if isinstance(obj, datetime.timedelta):
            return {
                "t": "delta",
                "class": _class_path(kind),
                "dsu": [obj.days, obj.seconds, obj.microseconds],
            }
        if isinstance(obj, FixedTimezone):
            return {
                "t": "fixed",
                "offset": node(obj._offset),
                "name": node(obj._name),
                "utcoffset": node(obj._utcoffset),
            }
        if isinstance(obj, zoneinfo.ZoneInfo):
            reduced: Any = obj.__reduce__()
            key, from_cache = reduced[1]
            return {
                "t": "zone",
                "class": _class_path(kind),
                "key": key,
                "from_cache": from_cache,
            }
        if kind is datetime.timezone:
            args = obj.__getinitargs__()
            offset = args[0]
            out: dict[str, Any] = {
                "t": "stdzone",
                "dsu": [offset.days, offset.seconds, offset.microseconds],
            }
            if len(args) > 1:
                out["name"] = node(args[1])
            return out
        if kind is np.float64:
            return {"t": "float64", "v": float(obj)}
        if isinstance(obj, enum.Enum):
            return {"t": "enum", "class": _class_path(kind), "value": node(obj._value_)}
        raise TypeError(f"no description for {kind.__module__}.{kind.__qualname__}")

    return node(value)


def _fresh_str(text: str) -> str:
    """Return a new str object of a text (not the interned one, for 2 characters and up)."""
    if len(text) < 2:
        return text
    return "".join([text[:1], text[1:]])


def decode(desc: Any) -> Any:
    """Build the objects of a description, see the module."""
    objects: dict[int, Any] = {}
    # Places of lists and dicts that refer to a tuple that is still being built.
    fixups: list[Callable[[], None]] = []

    def build(node: Any) -> Any:
        if node is None or type(node) in (bool, int, float):
            return node
        if "ref" in node:
            number = node["ref"]
            if number not in objects:
                raise _Pending(number)
            return objects[number]
        kind = node["t"]
        if kind == "int":
            return int(node["big"])
        if kind == "global":
            if node["name"] == "UNBOUND_WINDOW":
                return UNBOUND_WINDOW
            return _import([node["module"], node["name"]])
        number = node.get("id")
        if kind == "tuple" and number is None:
            return ()
        if kind in ("list", "dict"):
            container: Any = [] if kind == "list" else {}
            objects[number] = container
            for index, item in enumerate(node["items"]):
                if kind == "list":
                    container.append(_build_or_fix(item, container, index))
                else:
                    key = build(item[0])
                    container[key] = _build_or_fix(item[1], container, key)
            return container
        obj = make(node, kind)
        objects[number] = obj
        return obj

    class _Pending(Exception):
        def __init__(self, number: int) -> None:
            super().__init__(number)
            self.number = number

    def _build_or_fix(item: Any, container: Any, place: Any) -> Any:
        try:
            return build(item)
        except _Pending as pending:

            def fix(number: int = pending.number) -> None:
                container[place] = objects[number]

            fixups.append(fix)
            return None

    def make(node: dict[str, Any], kind: str) -> Any:
        if kind == "str":
            text = node["v"]
            return sys.intern(text) if node["interned"] else _fresh_str(text)
        if kind == "bytes":
            data = node["v"]
            return data if len(data) < 2 else bytes(bytearray(data))
        if kind == "tuple":
            return tuple(build(item) for item in node["items"])
        if kind == "datetime":
            cls = _import(node["class"])
            return cls(*node["fields"], tzinfo=build(node["tz"]), fold=node["fold"])
        if kind == "delta":
            days, seconds, microseconds = node["dsu"]
            return _import(node["class"])(days, seconds, microseconds)
        if kind == "zone":
            cls = _import(node["class"])
            key = sys.intern(node["key"])
            return cls(key) if node["from_cache"] else cls.no_cache(key)
        if kind == "fixed":
            return FixedTimezone(build(node["offset"]), build(node["name"]))
        if kind == "stdzone":
            offset = datetime.timedelta(*node["dsu"])
            if "name" in node:
                return datetime.timezone(offset, build(node["name"]))
            return datetime.timezone(offset)
        if kind == "float64":
            return np.float64(node["v"])
        if kind == "enum":
            return _import(node["class"])(build(node["value"]))
        raise ValueError(f"unknown description {node}")

    value = build(desc)
    for fix in fixups:
        fix()
    return value


def checked_decode(desc: Any) -> Any:
    """Return ``decode(desc)`` after checking that it describes as ``desc`` again.

    Raises:
        ValueError: If the objects describe otherwise (the description cannot be built).
    """
    value = decode(desc)
    again = describe(value)
    # Compared as golden values: a float compares by its bits there (NaN included).
    if codec.encode(again) != codec.encode(desc):
        raise ValueError(f"the description does not build its objects: {desc} -> {again}")
    return value
