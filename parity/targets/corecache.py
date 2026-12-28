"""Golden cases of ``akkudoktoreos.core.cache``: the in-memory store and the file cache.

In-memory store (``CacheEnergyManagementStore``, ``cache_energy_management``): every
call runs a *script* of operations on the store, which is reset to its state at the
start of a process first (an empty cache, counters 0, generation 0). The functions of
the script are decorated in this module; ``Holder.first`` and ``Holder.second`` are
methods of one class, called on two instances. Arguments are decoded from tagged
values (``{"tuple": [...]}``, ``{"holder": n}``, ``{"nan": n}`` a NaN made anew,
``{"same_nan": n}`` the n-th NaN object of the script again); keys and values are
encoded the same way, the decorated function as ``["function", name]`` and cachebox's
``_KWDS_MARK`` as ``["kwds_mark"]``. After each operation the case records the class
variables of the store, the lines the function bodies wrote and the log records.
"""

import contextlib
import functools
import hashlib
import inspect
import io
import json
import os
import pickle
import re
import shutil
import sys
import tempfile
import types
from pathlib import Path
from typing import Any, Iterator, Optional

import numpy as np
from loguru import logger

# Imported by get_config() on its first call, which reads the clock: import it before
# any script, so that the clock reads of a script do not depend on the targets before it.
import akkudoktoreos.config.config  # noqa: F401
from akkudoktoreos.core import cache as cache_module
from akkudoktoreos.config.configabc import SettingsBaseModel
from akkudoktoreos.core import coreabc
from akkudoktoreos.core.cachesettings import CacheCommonSettings
from akkudoktoreos.core.cache import (
    CacheEnergyManagementStore,
    CacheFileStore,
    cache_energy_management,
    cache_in_file,
)
from parity.case import Case
from parity.targets import datetimeutil

SEED = 20261213

BODY: list[Any] = []


@cache_energy_management
def mem_echo(x: Any, *args: Any, **kwargs: Any) -> list[Any]:
    """Return the arguments; any hashable arguments."""
    BODY.append(["mem_echo", _encode(x)])
    return ["echo", x, list(args), dict(kwargs)]


@cache_energy_management
def mem_fail(x: int) -> int:
    """Return ``2 * x``; raise for a negative ``x``."""
    BODY.append(["mem_fail", x])
    if x < 0:
        raise ValueError(f"negative: {x}")
    return 2 * x


class Holder:
    """Two cached methods of one class: identity of ``self`` and of the function."""

    @cache_energy_management
    def first(self, x: Any) -> list[Any]:
        """Return ``["first", x]``."""
        BODY.append(["Holder.first", _encode(x)])
        return ["first", x]

    @cache_energy_management
    def second(self, x: Any) -> list[Any]:
        """Return ``["second", x]``."""
        BODY.append(["Holder.second", _encode(x)])
        return ["second", x]


HOLDERS = [Holder(), Holder()]
FUNCTIONS: dict[str, Any] = {
    "mem_echo": mem_echo,
    "mem_fail": mem_fail,
    "Holder.first": Holder.first,
    "Holder.second": Holder.second,
}
# The functions as the key holds them: the undecorated ones.
WRAPPED = {inspect.unwrap(fn): name for name, fn in FUNCTIONS.items()}
NANS: list[float] = []


def _decode(value: Any) -> Any:
    if isinstance(value, list):
        return [_decode(item) for item in value]
    if isinstance(value, dict):
        if "tuple" in value:
            return tuple(_decode(item) for item in value["tuple"])
        if "holder" in value:
            return HOLDERS[value["holder"]]
        if "nan" in value:
            # A NaN object of its own (float("nan") would also be a new object).
            NANS.append(float(np.float64("nan")))
            return NANS[-1]
        if "same_nan" in value:
            return NANS[value["same_nan"]]
        return {key: _decode(item) for key, item in value.items()}
    return value


def _encode(value: Any) -> Any:
    if value is cachebox_mark():
        return ["kwds_mark"]
    if callable(value) and value in WRAPPED:
        return ["function", WRAPPED[value]]
    if isinstance(value, Holder):
        return {"holder": HOLDERS.index(value)}
    if isinstance(value, tuple):
        return {"tuple": [_encode(item) for item in value]}
    if isinstance(value, list):
        return [_encode(item) for item in value]
    if isinstance(value, dict):
        return {key: _encode(item) for key, item in value.items()}
    return value


def cachebox_mark() -> Any:
    """``cachebox.utils._KWDS_MARK``."""
    import cachebox.utils

    return cachebox.utils._KWDS_MARK


def _store_state() -> dict[str, Any]:
    s = CacheEnergyManagementStore
    return {
        "len": len(s.cache),
        "hit_count": s.hit_count,
        "miss_count": s.miss_count,
        "last_event": s.last_event,
        "last_key": _encode(s.last_key),
        "last_value": _encode(s.last_value),
        "generation": s.generation,
    }


@contextlib.contextmanager
def _fresh_store() -> Iterator[list[list[str]]]:
    """The store as at the start of a process; the log records of the script."""
    s = CacheEnergyManagementStore
    s.cache.clear()
    s.last_event = s.last_key = s.last_value = None
    s.hit_count = s.miss_count = s.generation = 0
    NANS.clear()
    logs: list[list[str]] = []
    sink = logger.add(
        lambda message: logs.append([message.record["level"].name, message.record["message"]]),
        level="TRACE",
        format="{message}",
    )
    try:
        yield logs
    finally:
        logger.remove(sink)
        s.cache.clear()
        s.last_event = s.last_key = s.last_value = None
        s.hit_count = s.miss_count = s.generation = 0
        NANS.clear()


_OBJECTS: list[Any] = []


def _object_number(obj: Any) -> int:
    for index, known in enumerate(_OBJECTS):
        if known is obj:
            return index
    _OBJECTS.append(obj)
    return len(_OBJECTS) - 1


def _wrapper_variable(func: Any, name: str) -> Any:
    """A variable of the closure of cachebox's ``_wrapped`` (``locks``, ``hits``, ...)."""
    return func.__closure__[func.__code__.co_freevars.index(name)].cell_contents


def _memory_operation(op: list[Any]) -> Any:
    kind = op[0]
    store_cls = CacheEnergyManagementStore
    if kind == "locks":
        return len(_wrapper_variable(FUNCTIONS[op[1]], "locks"))
    if kind == "call":
        return _encode(FUNCTIONS[op[1]](*_decode(op[2]), **_decode(op[3])))
    if kind == "calls":
        events = []
        for x in op[2]:
            FUNCTIONS[op[1]](x)
            events.append(store_cls.last_event)
        return events
    if kind == "getitem":
        return _encode(store_cls()[_decode(op[1])])
    if kind == "setitem":
        store_cls()[_decode(op[1])] = _decode(op[2])
        return None
    if kind == "len":
        return len(store_cls())
    if kind == "clear":
        return store_cls().clear()
    if kind == "repr":
        return repr(store_cls())
    if kind == "keys":
        return [_encode(key) for key in store_cls.cache.keys()]
    if kind == "new_store":
        return _object_number(store_cls())
    if kind == "reset_store":
        return store_cls.reset_instance()
    raise KeyError(kind)


def run_memory_script(ops: list[list[Any]]) -> list[Any]:
    """Run the operations on a fresh store; return the outcome of each one."""
    outcomes: list[Any] = []
    _OBJECTS.clear()
    with _fresh_store() as logs:
        for op in ops:
            BODY.clear()
            outcome: dict[str, Any] = {}
            try:
                outcome["result"] = _memory_operation(op)
            except Exception as raised:
                outcome["raises"] = [type(raised).__name__, str(raised)]
            outcome["body"] = list(BODY)
            outcome["state"] = _store_state()
            outcome["logs"] = list(logs)
            logs.clear()
            outcomes.append(outcome)
    _OBJECTS.clear()
    return outcomes


def _call(name: str, *args: Any, **kwargs: Any) -> list[Any]:
    return ["call", name, list(args), kwargs]


def _memory_case() -> Case:
    case = Case(
        "core/cache/memory/run_memory_script",
        run_memory_script,
        "CacheEnergyManagementStore and cache_energy_management: hits and misses, what is "
        "the same key (cachebox.make_key with the function first), unhashable arguments, "
        "errors of the function, cachebox__ignore, the LRU order of 100 entries, the "
        "store's item access, clear() and its class variables, the singleton.",
    )
    case.call(
        "same keys: int, float, bool, zeros, str, tuples, None",
        [
            _call("mem_echo", 1),
            _call("mem_echo", 1.0),
            _call("mem_echo", True),
            _call("mem_echo", "1"),
            _call("mem_echo", 0),
            _call("mem_echo", -0.0),
            _call("mem_echo", False),
            _call("mem_echo", None),
            _call("mem_echo", {"tuple": [1, 2]}),
            _call("mem_echo", {"tuple": [1.0, 2.0]}),
            _call("mem_echo", 1, 2),
            _call("mem_echo", 1, 2.0),
            _call("mem_echo", 2**53),
            _call("mem_echo", 9007199254740992.0),
            _call("mem_echo", 2**53 + 1),
            _call("mem_echo", 1.5),
            _call("mem_echo", "", ""),
            _call("mem_echo", ""),
            ["len"],
        ],
    )
    case.call(
        "keyword arguments: names, order, positional against keyword",
        [
            _call("mem_echo", 1, a=1),
            _call("mem_echo", 1, a=1),
            _call("mem_echo", x=1),
            _call("mem_echo", 1),
            _call("mem_echo", 1, a=1, b=2),
            _call("mem_echo", 1, b=2, a=1),
            _call("mem_echo", 1, a=1.0, b=2.0),
            _call("mem_echo", 1, {"tuple": []}),
            _call("mem_echo", 1, "a", 1),
            ["keys"],
        ],
    )
    case.call(
        "fresh NaNs: every call misses, and no per-key lock stays behind",
        [
            *[_call("mem_echo", {"nan": n}) for n in range(10)],
            ["locks", "mem_echo"],
            ["clear"],
            ["locks", "mem_echo"],
            ["len"],
        ],
    )
    case.call(
        "NaN: a new object misses, the same object hits",
        [
            _call("mem_echo", {"nan": 0}),
            _call("mem_echo", {"nan": 1}),
            _call("mem_echo", {"same_nan": 0}),
            _call("mem_echo", {"tuple": [{"same_nan": 1}]}),
            _call("mem_echo", {"tuple": [{"same_nan": 1}]}),
            ["len"],
        ],
    )
    case.call(
        "unhashable arguments raise before the function runs",
        [
            _call("mem_echo", [1]),
            _call("mem_echo", {"a": 1}),
            _call("mem_echo", {"tuple": [1, [2]]}),
            _call("mem_echo", 1, k=[1]),
            _call("mem_echo", 1, {"tuple": [{"a": 1}]}),
            ["len"],
        ],
    )
    case.call(
        "errors of the function are not stored",
        [
            _call("mem_fail", -1),
            _call("mem_fail", -1),
            _call("mem_fail", 3),
            _call("mem_fail", 3),
            _call("mem_fail", x=3),
        ],
    )
    case.call(
        "cachebox__ignore bypasses the store",
        [
            _call("mem_echo", 5, cachebox__ignore=True),
            _call("mem_echo", 5, cachebox__ignore=0),
            _call("mem_echo", 5),
            _call("mem_echo", 5, cachebox__ignore=1),
            _call("mem_echo", 5, cachebox__ignore=False, z=1),
            _call("mem_echo", 5, z=1),
        ],
    )
    case.call(
        "methods: the function and self are part of the key",
        [
            _call("Holder.first", {"holder": 0}, 1),
            _call("Holder.second", {"holder": 0}, 1),
            _call("Holder.first", {"holder": 1}, 1),
            _call("Holder.first", {"holder": 0}, 1),
            _call("Holder.first", {"holder": 0}, x=1),
            _call("mem_echo", {"holder": 0}, 1),
            ["keys"],
        ],
    )
    rng = np.random.default_rng(SEED)
    draws = [int(x) for x in rng.integers(0, 150, size=600)]
    case.call(
        "LRU order: 600 calls over 150 keys, 100 entries",
        [
            ["calls", "mem_fail", list(range(100))],
            ["calls", "mem_fail", [0, 100, 1, 0, 2]],
            ["keys"],
            ["calls", "mem_fail", draws],
            ["keys"],
        ],
    )
    case.call(
        "item access: get, set, len, repr, keys, missing keys",
        [
            ["setitem", 1, 2],
            ["setitem", "a", [1, 2]],
            ["getitem", 1],
            ["keys"],
            ["setitem", "a", 3],
            ["keys"],
            ["getitem", 3],
            ["getitem", "b"],
            ["getitem", [1]],
            ["setitem", [1], 1],
            ["setitem", 1.0, "one"],
            ["getitem", True],
            ["repr"],
            ["len"],
            _call("mem_fail", 7),
            ["getitem", 7],
        ],
    )
    case.call(
        "clear: counters, last values and the generation",
        [
            _call("mem_fail", 1),
            _call("mem_fail", 1),
            ["clear"],
            _call("mem_fail", 1),
            ["clear"],
            ["clear"],
            ["repr"],
        ],
    )
    case.call(
        "the singleton: reset keeps the class variables",
        [
            ["new_store"],
            ["new_store"],
            _call("mem_fail", 2),
            ["reset_store"],
            ["new_store"],
            _call("mem_fail", 2),
            ["reset_store"],
            ["reset_store"],
            ["len"],
        ],
    )
    return case


# ---------------------------------------------------------------- the file store

FILE_NOW = 1_718_446_830_123_456  # 2024-06-15T10:20:30.123456Z
CACHE_LOGGER = "akkudoktoreos.core.cache"


class _CacheSettingsStandIn:
    """``config.cache`` of the stand-in configuration: ``path()`` as the script says."""

    def __init__(self, files: "_FileScript") -> None:
        self.files = files

    def path(self) -> Optional[Path]:
        """``CacheCommonSettings.path()``: the folder, ``None`` or an error."""
        mode = self.files.config
        if mode == "path":
            return self.files.folder / "cache"
        if mode == "under_file":
            return self.files.folder / "blocker" / "cache"
        if mode == "none":
            return None
        raise RuntimeError("cache path failed")


class _ConfigStandIn:
    """The configuration as ``CacheFileStore.config`` sees it."""

    def __init__(self, files: "_FileScript") -> None:
        self.cache = _CacheSettingsStandIn(files)


class _FileScript:
    """State of one file-store script: folder, configuration mode, file objects."""

    def __init__(self, folder: Path, config: str) -> None:
        self.folder = folder
        self.config = config
        self.files: list[Any] = []
        self.names: list[str] = []

    def number(self, file_obj: Any) -> int:
        for index, known in enumerate(self.files):
            if known is file_obj:
                return index
        self.files.append(file_obj)
        return len(self.files) - 1

    def text(self, value: str) -> str:
        """``value`` with the folder as ``{dir}`` and temp names as ``{tmpN}``."""
        value = value.replace(str(self.folder), "{dir}")

        def name(match: re.Match[str]) -> str:
            if match.group(0) not in self.names:
                self.names.append(match.group(0))
            return "{tmp%d}" % self.names.index(match.group(0))

        return re.sub(r"tmp[a-z0-9_]{8}", name, value)

    def encode(self, value: Any) -> Any:
        if isinstance(value, str):
            return self.text(value)
        if isinstance(value, bytes):
            return {"hex": value.hex()}
        if isinstance(value, (list, tuple)):
            return [self.encode(item) for item in value]
        if isinstance(value, dict):
            return {self.text(str(key)): self.encode(item) for key, item in value.items()}
        if isinstance(value, (io.IOBase, tempfile._TemporaryFileWrapper)):
            name = getattr(value, "name", None)
            return {
                "file": self.number(value),
                "name": None if name is None else self.text(str(name)),
                "mode": getattr(value, "mode", None),
            }
        return value


def _data(value: Any) -> Any:
    if isinstance(value, dict):
        return bytes.fromhex(value["hex"])
    return value


def _wide(value: int) -> Any:
    """An int of a script, as text where JSON readers of 64 bits would lose it."""
    return value if -(2**63) <= value < 2**63 else {"int": str(value)}


def _offset(value: Any) -> Any:
    """The int (or ``None``) of a ``seek`` or ``truncate`` operation."""
    return int(value["int"]) if isinstance(value, dict) else value


def _disk(script: _FileScript) -> list[Any]:
    entries = []
    for path in sorted(script.folder.rglob("*")):
        relative = script.text(str(path.relative_to(script.folder)))
        if path.is_dir():
            entries.append([relative, "dir"])
        else:
            data = path.read_bytes()
            try:
                entries.append([relative, "text", script.text(data.decode("utf-8"))])
            except UnicodeDecodeError:
                entries.append([relative, "bytes", data.hex()])
    return sorted(entries)


def _file_operation(script: _FileScript, op: list[Any]) -> Any:
    kind = op[0]
    store = CacheFileStore()
    if kind == "create":
        return store.create(op[1], **op[2])
    if kind == "set":
        spec = op[2]
        if "file" in spec:
            file_obj = script.files[spec["file"]]
        elif "bytes_io" in spec:
            file_obj = io.BytesIO(bytes.fromhex(spec["bytes_io"]))
        else:
            file_obj = io.StringIO(spec["string_io"])
        script.number(file_obj)
        return store.set(op[1], file_obj, **op[3])
    if kind == "get":
        return store.get(op[1], **op[2])
    if kind == "delete":
        return store.delete(op[1], **op[2])
    if kind == "clear":
        return store.clear(**op[1])
    if kind == "current_store":
        return store.current_store()
    if kind == "save_store":
        return store.save_store()
    if kind == "load_store":
        return store.load_store()
    if kind == "cache_clear":
        return cache_module.cache_clear(op[1])
    if kind == "cache_save":
        return cache_module.cache_save()
    if kind == "cache_load":
        return cache_module.cache_load()
    if kind == "reset":
        return CacheFileStore.reset_instance()
    if kind == "release":
        # The script's reference to the file object; the store may hold another one.
        script.files[op[1]] = None
        return None
    if kind == "write":
        return script.files[op[1]].write(_data(op[2]))
    if kind == "read":
        return script.files[op[1]].read()
    if kind == "seek":
        return script.files[op[1]].seek(_offset(op[2]))
    if kind == "tell":
        return script.files[op[1]].tell()
    if kind == "flush":
        return script.files[op[1]].flush()
    if kind == "truncate":
        return script.files[op[1]].truncate(_offset(op[2]))
    if kind == "close":
        return script.files[op[1]].close()
    if kind == "closed":
        return script.files[op[1]].closed
    if kind == "at":
        datetimeutil._FrozenDatetime.now_us = op[1]
        return None
    if kind == "call":
        return _cached_call(op[1], op[2], op[3])
    if kind == "calls":
        before = len(_CACHED_CALLS)
        for x in range(op[2], op[2] + op[3]):
            CACHED_FUNCTIONS[op[1]](x)
        return len(_CACHED_CALLS) - before
    if kind == "context":
        _KEY_CONTEXT["value"] = op[1]
        return None
    if kind == "keys":
        return list(store._store.keys())
    if kind == "store_disk":
        return [Path(record.cache_file.name).read_bytes().hex() for record in store._store.values()]
    if kind == "corrupt":
        for record in store._store.values():
            file_obj = record.cache_file
            file_obj.seek(0)
            file_obj.truncate()
            text = op[1] if len(op) > 1 else "junk"
            file_obj.write(text.encode() if "b" in file_obj.mode else text)
        return None
    if kind == "config":
        script.config = op[1]
        return None
    if kind == "disk":
        return _disk(script)
    if kind == "sizes":
        return sorted(
            [script.text(str(path.relative_to(script.folder))), path.stat().st_size]
            for path in script.folder.rglob("*")
            if path.is_file()
        )
    if kind == "blksize":
        blksize = os.fstat(script.files[op[1]].fileno()).st_blksize
        if blksize != RECORDED_BLKSIZE:
            raise RuntimeError(
                f"The write buffer cases need st_blksize {RECORDED_BLKSIZE}, this "
                f"filesystem has {blksize}: record them on another one."
            )
        return blksize
    if kind == "write_disk":
        path = script.folder / op[1]
        path.parent.mkdir(parents=True, exist_ok=True)
        data = op[2]
        if isinstance(data, dict):
            path.write_bytes(bytes.fromhex(data["hex"]))
        else:
            path.write_bytes(data.replace("{dir}", str(script.folder)).encode("utf-8"))
        return None
    if kind == "unlink_file":
        Path(script.files[op[1]].name).unlink()
        return None
    if kind == "mkdir_disk":
        (script.folder / op[1]).mkdir(parents=True, exist_ok=True)
        return None
    if kind == "remove_disk":
        path = script.folder / op[1]
        if path.is_dir():
            shutil.rmtree(path)
        else:
            path.unlink()
        return None
    if kind == "chmod_disk":
        if os.geteuid() == 0:
            raise RuntimeError(
                "The permission cases need an unprivileged user: root writes into a "
                "read-only folder."
            )
        (script.folder / op[1]).chmod(op[2])
        return None
    raise KeyError(kind)


_INVALID_TTLS: list[Any] = [
    2**63,
    10**40,
    10**400,
    "1e40",
    8.63e13,
    8.64e13,
    1e14,
    1e15,
    1e300,
    True,
    False,
    0,
    0.0,
    "",
    [],
    {},
    [1],
    {"a": 1},
    "abc",
]
"""``ttl_duration`` values of a stored record: overflows, falsy values, other types."""

_STORED_DATETIMES: list[str] = [
    "2024-06-15T12:00:00+25:00",
    "2024-06-15T12:00:00+24:01",
    "2024-06-15T12:00:00+23:99",
    "2024-02-31T12:00:00Z",
    "2023-02-29T12:00:00Z",
    "2024-13-01T12:00:00Z",
    "2024-06-00T12:00:00Z",
    "2024-06-15T24:00:00Z",
    "2024-06-15T23:60:00Z",
    "2024-06-15T23:59:60Z",
    "0000-01-01T00:00:00Z",
    "2024-06-15T12:00:00+00:99",
    "2024-02-29T12:00:00Z",
    "2024-06-15T12:00:00+23:60",
    "2024-06-15T12:00:00-25:00",
    "2024-06-15T12:00:00-99:99",
    "2024-06-15T12:00:00+24:00",
]
"""``until_datetime`` texts of a stored record. The last four enter the store with an
offset ``datetime`` refuses, which makes every later ``current_store`` raise.
"""

RECORDED_BLKSIZE = 4096
"""The ``st_blksize`` the write buffer cases are recorded with (the buffer size of
``BufferedWriter``); the recorder refuses another one and the replay skips them."""

# The largest Py_ssize_t (and off_t): the boundary of most offset errors.
_SSIZE_MAX = 2**63 - 1


def _sample(n: int) -> Any:
    """``"abc"`` for the file ``n`` of the offset scripts: bytes for 0, 1 and 3."""
    return {"hex": "616263"} if n in (0, 1, 3) else "abc"


def _empty(n: int) -> Any:
    return {"hex": ""} if n in (0, 1, 3) else ""


def _offset_ops() -> list[list[Any]]:
    """Files 0 to 4: BytesIO (empty), BytesIO, StringIO, ``wb+`` and ``w+`` on disk.

    A disk seek to 2**63 - 1 is left out: whether ``lseek`` takes it depends on the file
    system (its largest file), likewise a disk truncate to it; so is a text cookie from
    2**64, which carries decoder state.
    """
    ops: list[list[Any]] = [
        ["set", "e", {"bytes_io": ""}, {}],
        ["set", "b", {"bytes_io": "616263"}, {}],
        ["set", "s", {"string_io": "abc"}, {}],
        ["create", "d", {"mode": "wb+"}],
        ["create", "t", {"mode": "w+"}],
    ]
    for n in range(5):
        ops += [
            ["tell", n],
            ["seek", n, 10],
            ["write", n, _empty(n)],
            ["tell", n],
            ["seek", n, 0],
            ["read", n],
            ["tell", n],
            ["seek", n, -1],
        ]
    ops.append(["disk"])
    for n in range(4):
        wide = [2**63, 2**64 - 1, 2**64, -(2**63) - 1]
        ops += [["seek", n, _wide(offset)] for offset in wide]
        if n < 3:
            ops.append(["seek", n, _SSIZE_MAX])
        ops.append(["tell", n])
    # A text cookie below 2**64 is a byte position; one from 2**63 is a negative off_t.
    ops += [["seek", 4, _wide(2**63)], ["seek", 4, _wide(2**64 - 1)], ["tell", 4]]
    for n in (1, 2):
        ops += [
            ["seek", n, 2],
            ["truncate", n, None],
            ["tell", n],
            ["truncate", n, 10],
            ["truncate", n, -1],
            ["truncate", n, _SSIZE_MAX],
            ["truncate", n, _wide(2**63)],
            ["tell", n],
            ["truncate", n, 1],
            ["tell", n],
            ["seek", n, 0],
            ["read", n],
            ["flush", n],
        ]
    for n in (3, 4):
        ops += [
            ["seek", n, 0],
            ["write", n, _sample(n)],
            ["tell", n],
            ["disk"],
            ["flush", n],
            ["disk"],
            ["write", n, _sample(n)],
            ["truncate", n, 10],
            ["disk"],
            ["tell", n],
            ["truncate", n, -1],
            ["truncate", n, _wide(2**63)],
            ["seek", n, 2],
            ["truncate", n, None],
            ["tell", n],
            ["seek", n, 0],
            ["read", n],
        ]
    ops += [
        ["create", "rb", {"mode": "rb"}],
        ["create", "r", {"mode": "r"}],
        ["create", "wb", {"mode": "wb"}],
        ["create", "w", {"mode": "w"}],
    ]
    for n in (5, 6, 7, 8):
        ops += [
            ["truncate", n, 0],
            ["truncate", n, None],
            ["tell", n],
            ["flush", n],
        ]
    ops.append(["disk"])
    return ops


def _closed_ops() -> list[list[Any]]:
    """Each operation on a closed file of each backend and mode.

    The arguments of an in-memory file are converted before it checks that it is open.
    """
    specs: list[list[Any]] = [
        ["set", "b", {"bytes_io": "616263"}, {}],
        ["set", "s", {"string_io": "abc"}, {}],
        ["create", "wb+", {"mode": "wb+"}],
        ["create", "w+", {"mode": "w+"}],
        ["create", "wb", {"mode": "wb"}],
        ["create", "w", {"mode": "w"}],
        ["create", "rb", {"mode": "rb"}],
        ["create", "r", {"mode": "r"}],
    ]
    ops: list[list[Any]] = []
    for n, spec in enumerate(specs):
        binary = n in (0, 2, 4, 6)
        ops += [
            spec,
            ["close", n],
            ["seek", n, 0],
            ["seek", n, -1],
            ["tell", n],
            ["read", n],
            ["write", n, {"hex": "61"} if binary else "a"],
            ["write", n, {"hex": ""} if binary else ""],
            ["truncate", n, None],
            ["truncate", n, 0],
            ["flush", n],
            ["close", n],
            ["closed", n],
        ]
        if n < 2:
            ops += [["seek", n, _wide(2**63)], ["truncate", n, _wide(2**63)]]
    return ops


def _far_write_ops() -> list[list[Any]]:
    """Writes that end at or beyond 2**63 - 1 or that no allocator grants (2**50 bytes).

    A failed resize of a BytesIO whose buffer it owns closes the file; the buffer of an
    empty BytesIO is the shared ``b""`` until its first write, and fails otherwise.
    Nothing is allocated: each size is refused before.
    """
    big = _SSIZE_MAX
    ops: list[list[Any]] = [["set", "e", {"bytes_io": ""}, {}]]
    for position, data in [
        (big - 1, "61"),
        (big - 2, "61"),
        (big - 2, "6162"),
        (big, "61"),
        (big - 1, "6162"),
        (big - 33, "61"),
        (big - 34, "61"),
        (big - 35, "61"),
        (2**50, "61"),
    ]:
        ops += [["seek", 0, position], ["write", 0, {"hex": data}], ["closed", 0]]
    ops += [
        ["seek", 0, 0],
        ["write", 0, {"hex": "71"}],
        ["seek", 0, 2**50],
        ["write", 0, {"hex": "61"}],
        ["closed", 0],
    ]
    for n, (position, data) in enumerate(
        [(big - 1, "61"), (big, "61"), (big - 2, "61"), (big - 33, "61"), (2**50, "61")],
        start=1,
    ):
        ops += [
            ["set", f"b{n}", {"bytes_io": "616263"}, {}],
            ["seek", n, position],
            ["write", n, {"hex": data}],
            ["closed", n],
        ]
    ops.append(["set", "s", {"string_io": "abc"}, {}])
    for position, data in [
        (big, "a"),
        (big - 1, "a"),
        (big - 1, "ab"),
        (2**62 - 3, "a"),
        (2**62 - 4, "aa"),
        (2**62 - 4, "a"),
        (2**50, "a"),
    ]:
        ops += [["seek", 6, position], ["write", 6, data], ["closed", 6]]
    ops += [["seek", 6, 0], ["read", 6]]
    return ops


def run_file_script(config: str, ops: list[list[Any]]) -> list[Any]:
    """Run the operations on a fresh ``CacheFileStore`` in a temporary folder.

    The configuration is a stand-in whose ``cache.path()`` is ``{dir}/cache``
    (``"path"``), below a file (``"under_file"``), ``None`` (``"none"``), raises
    (``"raises"``), or there is no configuration (``"absent"``: ``get_config()`` raises).
    ``tempfile.tempdir`` is ``{dir}/tmp``. The clock is frozen at ``FILE_NOW`` until an
    ``["at", us]`` operation moves it; each outcome records the clock reads of the
    operation and the log records of ``akkudoktoreos.core.cache``.
    """
    outcomes: list[Any] = []
    saved_config = coreabc._config_eos
    saved_tempdir = tempfile.tempdir
    with tempfile.TemporaryDirectory() as name, datetimeutil.frozen_process(FILE_NOW):
        folder = Path(name)
        (folder / "tmp").mkdir()
        script = _FileScript(folder, config)
        logs: list[list[str]] = []
        sink = logger.add(
            lambda message: logs.append([message.record["level"].name, message.record["message"]]),
            level="TRACE",
            format="{message}",
            filter=CACHE_LOGGER,
        )
        CacheFileStore.reset_instance()
        coreabc._config_eos = None if config == "absent" else _ConfigStandIn(script)  # type: ignore[assignment]
        tempfile.tempdir = str(folder / "tmp")
        logs.clear()
        try:
            for op in ops:
                outcome: dict[str, Any] = {}
                reads = datetimeutil._FrozenDatetime.reads
                try:
                    outcome["result"] = script.encode(_file_operation(script, op))
                except Exception as raised:
                    outcome["raises"] = [type(raised).__name__, script.text(str(raised))]
                outcome["reads"] = datetimeutil._FrozenDatetime.reads - reads
                if op[0] == "calls":
                    logs.clear()
                outcome["logs"] = [[level, script.text(text)] for level, text in logs]
                logs.clear()
                outcomes.append(outcome)
        finally:
            for file_obj in script.files:
                with contextlib.suppress(Exception):
                    file_obj.close()
            CacheFileStore.reset_instance()
            logger.remove(sink)
            coreabc._config_eos = saved_config
            tempfile.tempdir = saved_tempdir
            for path in folder.rglob("*"):
                with contextlib.suppress(OSError):
                    path.chmod(0o700)
    return outcomes


H = 3_600_000_000  # an hour in microseconds
TODAY_NOON = "2024-06-15T12:00:00+00:00"


def _file_case() -> Case:
    case = Case(
        "core/cache/files/run_file_script",
        run_file_script,
        "CacheFileStore: keys and validity (until_date, until_datetime, with_ttl), create, "
        "set, get, delete, clear, current_store, save_store and load_store with "
        "cachefilestore.json, temporary files, modes, missing or failing configuration, "
        "errors of files and folders, clock reads and log records.",
    )
    case.call(
        "create and get: valid until the end of today, one file per key",
        "path",
        [
            ["create", "k1", {}],
            ["write", 0, {"hex": "616263"}],
            ["get", "k1", {}],
            ["read", 0],
            ["seek", 0, 0],
            ["read", 0],
            ["create", "k1", {}],
            ["read", 0],
            ["create", "k2", {"suffix": ".bin"}],
            ["get", "k3", {}],
            ["current_store"],
            ["disk"],
        ],
    )
    case.call(
        "validity options and their precedence; get by until, at, before and ttl",
        "path",
        [
            ["create", "a", {"until_datetime": TODAY_NOON}],
            ["create", "a", {"until_date": "2024-06-16"}],
            ["create", "a", {"with_ttl": "2 hours"}],
            ["create", "a", {"with_ttl": 3600}],
            [
                "create",
                "a",
                {"until_datetime": TODAY_NOON, "with_ttl": "2 hours", "until_date": "2024-06-20"},
            ],
            ["create", "a", {"with_ttl": "2 hours", "until_date": "2024-06-20"}],
            ["create", "a", {"until_datetime": 0, "with_ttl": "", "until_date": "2024-06-20"}],
            ["current_store"],
            ["get", "a", {"until_datetime": TODAY_NOON}],
            ["get", "a", {"until_date": "2024-06-16"}],
            ["get", "a", {"ttl_duration": "5 hours"}],
            ["get", "a", {}],
            ["get", "a", {"at_datetime": "2024-06-15T11:00:00+00:00"}],
            ["get", "a", {"at_datetime": "2024-06-21T00:00:00+00:00"}],
            ["get", "a", {"before_datetime": "2024-06-16T00:00:00+00:00"}],
            ["get", "a", {"ttl_duration": "1 hour", "at_datetime": TODAY_NOON}],
            ["get", "b", {"ttl_duration": "1 hour"}],
            ["at", FILE_NOW + 3 * H],
            ["get", "a", {"ttl_duration": "1 hour"}],
            ["get", "a", {"until_datetime": TODAY_NOON}],
        ],
    )
    case.call(
        "ttl: create renews an expired entry, set replaces it",
        "path",
        [
            ["create", "t", {"with_ttl": "1 hour"}],
            ["write", 0, {"hex": "01"}],
            ["at", FILE_NOW + 2 * H],
            ["get", "t", {"ttl_duration": "1 hour"}],
            ["create", "t", {"with_ttl": "1 hour"}],
            ["set", "t", {"bytes_io": "02"}, {"with_ttl": "1 hour"}],
            ["at", FILE_NOW + 4 * H],
            ["set", "t", {"bytes_io": "03"}, {"with_ttl": "1 hour"}],
            ["set", "t", {"bytes_io": "03"}, {"with_ttl": "1 hour"}],
            ["get", "t", {"ttl_duration": "1 hour"}],
            ["set", "u", {"bytes_io": "04"}, {}],
            ["set", "u", {"bytes_io": "05"}, {}],
            ["set", "v", {"file": 0}, {"until_date": "2024-06-20"}],
            ["current_store"],
            ["disk"],
        ],
    )
    case.call(
        "delete: by key, by before_datetime, by until, in-memory and gone files",
        "path",
        [
            ["create", "d1", {}],
            ["write", 0, {"hex": "61"}],
            ["delete", "d1", {}],
            ["closed", 0],
            ["get", "d1", {}],
            ["create", "d2", {"until_datetime": TODAY_NOON}],
            ["delete", "d2", {"until_date": "2024-06-15"}],
            ["delete", "d2", {"until_datetime": TODAY_NOON}],
            ["create", "d2", {"until_date": "2024-06-15"}],
            ["delete", "d2", {"until_date": "2024-06-15", "before_datetime": "2024-06-01"}],
            ["create", "d2", {"until_datetime": TODAY_NOON}],
            ["delete", "d2", {"before_datetime": "2024-06-15T11:00:00+00:00"}],
            ["delete", "d2", {"before_datetime": "2024-06-15T13:00:00+00:00"}],
            ["set", "m", {"bytes_io": "41"}, {}],
            ["delete", "m", {}],
            ["create", "d3", {"delete": True}],
            ["delete", "d3", {}],
            ["create", "d4", {}],
            ["unlink_file", 6],
            ["delete", "d4", {}],
            ["create", "d5", {"until_date": "2024-06-20"}],
            ["delete", "d5", {}],
            ["delete", "nothing", {}],
            ["current_store"],
            ["disk"],
        ],
    )
    case.call(
        "clear: before the start of today, before a date, everything",
        "path",
        [
            ["create", "c0", {"until_datetime": "2024-06-15T09:00:00+00:00"}],
            ["create", "c1", {"until_datetime": "2024-06-14T12:00:00+00:00"}],
            ["create", "c2", {}],
            ["create", "c3", {"until_date": "2024-06-20"}],
            ["set", "c4", {"string_io": "x"}, {"until_datetime": "2024-06-14T00:00:00+00:00"}],
            ["create", "c5", {"until_datetime": "2024-06-14T13:00:00+00:00", "delete": True}],
            ["create", "c6", {"until_datetime": "2024-06-14T14:00:00+00:00"}],
            ["unlink_file", 6],
            ["clear", {}],
            ["closed", 1],
            ["closed", 4],
            ["disk"],
            ["clear", {"before_datetime": "2024-06-20T00:00:00+00:00"}],
            ["clear", {"before_datetime": "2024-06-21"}],
            ["create", "c7", {}],
            ["set", "c8", {"bytes_io": "00"}, {}],
            ["clear", {"clear_all": True}],
            ["create", "c9", {}],
            ["cache_clear", None],
            ["cache_clear", True],
            ["current_store"],
            ["disk"],
        ],
    )
    case.call(
        "save and load: cachefilestore.json, entries kept, files that are gone",
        "path",
        [
            ["save_store"],
            ["disk"],
            ["create", "s1", {"mode": "w+", "suffix": ".json"}],
            ["write", 0, '{"a": 1}'],
            ["create", "s2", {"with_ttl": "1 hour"}],
            ["write", 1, {"hex": "8004"}],
            ["create", "s3", {"until_date": "2024-06-20"}],
            ["save_store"],
            ["disk"],
            ["load_store"],
            ["reset"],
            ["load_store"],
            ["get", "s1", {}],
            ["seek", 3, 0],
            ["read", 3],
            ["current_store"],
            ["unlink_file", 2],
            ["reset"],
            ["cache_load"],
            ["cache_save"],
            ["disk"],
        ],
    )
    case.call(
        "load errors: no file, not JSON, not UTF-8, records of other shapes",
        "path",
        [
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", "not json"],
            ["load_store"],
            ["disk"],
            ["write_disk", "cache/cachefilestore.json", {"hex": "fffe7b7d"}],
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", "﻿{}"],
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", '{\r\n"a" 1}'],
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", "[1]"],
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", '{"x": 5}'],
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", '{"x": "abc"}'],
            ["load_store"],
            ["write_disk", "cache/cachefilestore.json", '{"x": {}}'],
            ["load_store"],
            ["write_disk", "cache/data.bin", {"hex": "0102"}],
            [
                "write_disk",
                "cache/cachefilestore.json",
                '{"a": null, "b": {"cache_file": null, "mode": "rb+"}, '
                '"c": {"cache_file": "{dir}/cache/data.bin"}, '
                '"d": {"cache_file": "{dir}/cache/data.bin", "mode": null}, '
                '"e": {"cache_file": "{dir}/cache/missing.bin", "mode": "wb+"}, '
                '"f": {"cache_file": "{dir}/cache", "mode": "w+"}}',
            ],
            ["load_store"],
            [
                "write_disk",
                "cache/cachefilestore.json",
                '{"g": {"cache_file": "{dir}/cache/data.bin", "mode": "wb+", '
                '"until_datetime": "2024-06-15T23:59:59.999999+00:00", "ttl_duration": 3600}, '
                '"h": {"cache_file": "{dir}/cache/data.bin", "mode": "w+", '
                '"until_datetime": "2024-06-16T01:00:00+02:00", "ttl_duration": "1.5"}, '
                '"g": {"cache_file": "{dir}/cache/data.bin", "mode": "rb", '
                '"until_datetime": "2024-06-15T23:00:00+00:00", "ttl_duration": null}}',
            ],
            ["load_store"],
            ["current_store"],
            ["load_store"],
            ["reset"],
            [
                "write_disk",
                "cache/cachefilestore.json",
                '{"j": {"cache_file": "{dir}/cache/data.bin", "mode": "wb+", '
                '"until_datetime": "2024-06-15T23:00:00+00:00", "ttl_duration": "abc"}}',
            ],
            ["load_store"],
            [
                "write_disk",
                "cache/cachefilestore.json",
                '{"k": {"cache_file": "{dir}/cache/data.bin", "mode": "wb+", '
                '"until_datetime": "2024-06-15T23:00:00+00:00"}}',
            ],
            ["load_store"],
            ["mkdir_disk", "cache/cachefilestore.json"],
            ["remove_disk", "cache/cachefilestore.json"],
            ["mkdir_disk", "cache/cachefilestore.json"],
            ["load_store"],
            ["save_store"],
        ],
    )
    case.call(
        "write buffers: what reaches the disk before a flush",
        "path",
        [
            ["create", "b", {}],
            ["blksize", 0],
            ["write", 0, {"hex": "61" * 3000}],
            ["sizes"],
            ["write", 0, {"hex": "62" * 1000}],
            ["sizes"],
            ["write", 0, {"hex": "63" * 200}],
            ["sizes"],
            ["write", 0, {"hex": "64" * 5000}],
            ["sizes"],
            ["seek", 0, 0],
            ["sizes"],
            ["create", "t", {"mode": "w+"}],
            ["write", 1, "x" * 5000],
            ["sizes"],
            ["write", 1, "y" * 4000],
            ["sizes"],
            ["write", 1, "z" * 4500],
            ["sizes"],
            ["write", 1, "\u00e9" * 100],
            ["sizes"],
            ["close", 1],
            ["sizes"],
            ["create", "u", {"mode": "w+"}],
            ["write", 2, "v" * 9000],
            ["sizes"],
            ["reset"],
            ["sizes"],
        ],
    )
    record_ops: list[list[Any]] = [["write_disk", "cache/a", ""]]
    stored: list[tuple[Any, Any]] = [
        *[(TODAY_NOON, ttl) for ttl in _INVALID_TTLS],
        *[(when, None) for when in _STORED_DATETIMES],
    ]
    for n, (when, ttl) in enumerate(stored):
        record = {"cache_file": "{dir}/cache/a", "mode": "wb+", "until_datetime": when}
        record["ttl_duration"] = ttl
        record_ops += [
            ["write_disk", "cache/cachefilestore.json", json.dumps({f"k{n}": record})],
            ["load_store"],
            ["current_store"],
        ]
    case.call(
        "stored records are validated before they enter the store: dates, offsets, ttls",
        "path",
        record_ops,
    )
    case.call(
        "the last reference to a file object closes it; delete=True removes the file",
        "path",
        [
            ["create", "a", {"delete": True}],
            ["write", 0, {"hex": "61"}],
            ["reset"],
            ["sizes"],
            ["release", 0],
            ["sizes"],
            ["create", "b", {"delete": True}],
            ["write", 1, {"hex": "62"}],
            ["release", 1],
            ["sizes"],
            ["reset"],
            ["sizes"],
            ["create", "c", {}],
            ["write", 2, {"hex": "63"}],
            ["sizes"],
            ["release", 2],
            ["reset"],
            ["sizes"],
            ["create", "d", {"delete": True}],
            ["write", 3, {"hex": "64"}],
            ["unlink_file", 3],
            ["release", 3],
            ["reset"],
            ["sizes"],
            ["create", "e", {"delete": True}],
            ["close", 4],
            ["release", 4],
            ["reset"],
            ["disk"],
        ],
    )
    case.call(
        "write buffers at the block size: a write of a full block goes to the disk",
        "path",
        [
            ["create", "b", {}],
            ["blksize", 0],
            ["write", 0, {"hex": "61" * 4096}],
            ["sizes"],
            ["write", 0, {"hex": "62"}],
            ["sizes"],
            ["write", 0, {"hex": "63" * 4096}],
            ["sizes"],
            ["write", 0, {"hex": "64" * 4095}],
            ["sizes"],
            ["write", 0, {"hex": "65"}],
            ["sizes"],
            ["write", 0, {"hex": "66"}],
            ["sizes"],
            ["write", 0, {"hex": "67" * 4095}],
            ["sizes"],
            ["write", 0, {"hex": "68" * 4097}],
            ["sizes"],
        ],
    )
    case.call(
        "file offsets: past the end, empty writes, beyond 2**63; tell, flush, truncate",
        "path",
        _offset_ops(),
    )
    case.call(
        "closed file objects: the message of each operation, backend and mode",
        "path",
        _closed_ops(),
    )
    case.call(
        "in-memory writes far past the end: Python's errors at each boundary",
        "path",
        _far_write_ops(),
    )
    case.call(
        "no store path: the temporary folder of the system; errors of the folder",
        "none",
        [
            ["create", "n1", {}],
            ["save_store"],
            ["load_store"],
            ["config", "raises"],
            ["create", "n2", {"mode": "w+"}],
            ["save_store"],
            ["config", "under_file"],
            ["write_disk", "blocker", ""],
            ["create", "n3", {}],
            ["save_store"],
            ["load_store"],
            ["config", "path"],
            ["create", "n4", {}],
            ["chmod_disk", "cache", 0o500],
            ["create", "n5", {}],
            ["save_store"],
            ["chmod_disk", "cache", 0o700],
            ["current_store"],
            ["disk"],
        ],
    )
    case.call(
        "no configuration: get_config() raises",
        "absent",
        [
            ["create", "n1", {"suffix": ".txt", "mode": "w+"}],
            ["save_store"],
            ["cache_load"],
            ["disk"],
        ],
    )
    case.call(
        "text and binary modes, the search reads no file",
        "path",
        [
            ["create", "x", {"mode": "w+", "suffix": ".txt"}],
            ["write", 0, "a\r\nbé and more text"],
            ["get", "x", {}],
            ["seek", 0, 0],
            ["read", 0],
            ["create", "y", {"mode": "w"}],
            ["get", "y", {}],
            ["delete", "x", {}],
            ["clear", {"clear_all": True}],
            ["create", "z", {"mode": "wb"}],
            ["write", 2, {"hex": "00"}],
            ["get", "z", {}],
            ["clear", {"clear_all": True}],
            ["create", "r", {"mode": "rb"}],
            ["write", 3, {"hex": "00"}],
            ["get", "r", {}],
            ["create", "r2", {"mode": "r+"}],
            ["write", 4, "text"],
            ["get", "r2", {}],
            ["clear", {"clear_all": True}],
            ["create", "x", {"mode": "w+", "suffix": ".txt"}],
            ["write", 5, "0123456789abc"],
            ["create", "q", {"mode": "q"}],
            ["create", "q2", {"mode": "rw"}],
            ["create", "q3", {"mode": "wbt"}],
            ["create", "q4", {"mode": "b+"}],
            ["create", "q5", {"mode": "ww"}],
            ["create", "q6", {"mode": "xb"}],
            ["create", "q7", {"mode": "a+"}],
            ["create", "q8", {"mode": "abt"}],
            ["set", "s", {"string_io": "0123456789abc"}, {}],
            ["get", "s", {}],
            ["current_store"],
            ["clear", {"clear_all": True}],
            ["create", "x", {"mode": "w+", "suffix": ".txt"}],
            ["close", 7],
            ["get", "x", {}],
            ["disk"],
        ],
    )
    return case


# ---------------------------------------------------------------- the code hash


def _describe_code(code: types.CodeType) -> dict[str, Any]:
    return {
        "code": code.co_code.hex(),
        "names": list(code.co_names),
        "consts": [_describe_value(const) for const in code.co_consts],
    }


def _describe_value(value: Any) -> Any:
    """What ``_update_value_digest`` feeds the digest with, branch by branch."""
    if isinstance(value, types.CodeType):
        return {"code": _describe_code(value)}
    if isinstance(value, types.FunctionType):
        return {"function": [value.__module__, value.__qualname__, _describe_code(value.__code__)]}
    if isinstance(value, (frozenset, set)):
        return {"set": [repr(item) for item in value]}
    if isinstance(value, tuple):
        return {"tuple": [_describe_value(item) for item in value]}
    if isinstance(value, dict):
        return {"dict": [[repr(key), _describe_value(item)] for key, item in value.items()]}
    return {"repr": repr(value)}


def _describe_function(func: Any) -> dict[str, Any]:
    func = inspect.unwrap(func)
    closure = []
    for cell in func.__closure__ or ():
        try:
            closure.append(_describe_value(cell.cell_contents))
        except ValueError:
            closure.append(None)
    return {
        "module": func.__module__,
        "qualname": func.__qualname__,
        "defaults": None
        if func.__defaults__ is None
        else [_describe_value(item) for item in func.__defaults__],
        "kwdefaults": None
        if func.__kwdefaults__ is None
        else [[repr(key), _describe_value(item)] for key, item in func.__kwdefaults__.items()],
        "closure": closure,
        "code": _describe_code(func.__code__),
    }


def _plain(x: int) -> int:
    return x + 1


def _defaults(x: int, y: float = 2.5, z: Optional[str] = None, *, k: tuple = (1, "a")) -> Any:
    return (x, y, z, k)


def _nested(values: list[int]) -> list[int]:
    def double(v: int) -> int:
        return 2 * v

    return [double(v) for v in values if v in {3, 1, 2}]


def _make_closure() -> Any:
    helper = _plain
    table = {"b": 2, "a": frozenset({"y", "x"})}
    later: Any

    def closure(x: int) -> Any:
        return helper(x), table, later  # noqa: F821

    return closure


@functools.wraps(_plain)
def _wrapped(x: int) -> int:
    return _plain(x)


DIGEST_FUNCTIONS: dict[str, Any] = {
    "plain": _plain,
    "defaults": _defaults,
    "nested": _nested,
    "closure": _make_closure(),
    "wrapped": _wrapped,
    "lambda": lambda a, b=b"\x00\xff": (a, b, 1.5e300, -0.0, 2**70),
}


def run_func_code_hash(name: str) -> dict[str, Any]:
    """The description of a function and ``_get_func_code_hash`` of it."""
    func = DIGEST_FUNCTIONS[name]
    return {
        "description": _describe_function(func),
        "hash": cache_module._get_func_code_hash(func),
    }


def _digest_case() -> Case:
    case = Case(
        "core/cache/digest/run_func_code_hash",
        run_func_code_hash,
        "_get_func_code_hash: the MD5 of a function's name, defaults, closure and code, "
        "with the description of what it reads (the input of the Rust port).",
    )
    for name in DIGEST_FUNCTIONS:
        case.call(name, name)
    return case


def _frames() -> int:
    """The Python frames active in the caller, the caller's own included."""
    frame: Optional[types.FrameType] = sys._getframe(1)
    count = 0
    while frame is not None:
        count += 1
        frame = frame.f_back
    return count


def run_digest_recursion(offset: int) -> dict[str, Any]:
    """``_get_func_code_hash`` of a default of ``1000 - frames - offset`` nested tuples.

    The tuples are around an int; ``frames`` are the Python frames active here.

    ``_update_value_digest`` recurses once per tuple, and Python raises ``RecursionError``
    when a call would be the 1001st frame of the thread (``sys.getrecursionlimit()``).
    """

    def func(x: Any = None) -> Any:
        return x

    frames = _frames()
    depth = sys.getrecursionlimit() - frames - offset
    value: Any = 1
    for _ in range(depth):
        value = (value,)
    description = _describe_function(func)
    description["defaults"] = None
    func.__defaults__ = (value,)
    outcome: dict[str, Any] = {"frames": frames, "depth": depth, "description": description}
    try:
        outcome["hash"] = cache_module._get_func_code_hash(func)
    except RecursionError as error:
        outcome["error"] = str(error)
    return outcome


def _digest_recursion_case() -> Case:
    case = Case(
        "core/cache/digest/run_digest_recursion",
        run_digest_recursion,
        "_get_func_code_hash of defaults nested around the recursion limit: the frames in "
        "use, the nesting, the description without its defaults, and the hash or the "
        "RecursionError.",
    )
    for offset in range(-1, 6):
        case.call(f"offset {offset}", offset)
    return case


# ---------------------------------------------------------------------------- pickle


def _build(spec: Any) -> Any:
    """Build a value from its description; every ``str`` and container is a new object.

    Plain JSON stands for itself (a list for a list); tagged objects: ``{"int": "<dec>"}``,
    ``{"bytes": "<hex>"}``, ``{"tuple"|"list"|"set"|"frozenset": [...]}``,
    ``{"dict": [[key, value], ...]}``, ``{"range": n}``, ``{"strs": [prefix, n]}``,
    ``{"text": [char, n]}``, ``{"records": n}`` (``{str(i): [i, float(i)]}``),
    ``{"nest": [kind, n]}`` (``n`` levels of list, tuple or dict around ``1``) and
    ``{"shared": [spec, n]}`` (a list of ``n`` times the same object).
    """
    if isinstance(spec, str):
        # A new object, except those CPython keeps once ("", one character to U+00FF).
        return (spec + "\0")[:-1]
    if isinstance(spec, list):
        return [_build(item) for item in spec]
    if not isinstance(spec, dict):
        return spec
    ((tag, arg),) = spec.items()
    if tag == "int":
        return int(arg)
    if tag == "bytes":
        return bytes.fromhex(arg)
    if tag == "tuple":
        return tuple(_build(item) for item in arg)
    if tag == "list":
        return [_build(item) for item in arg]
    if tag == "set":
        return {_build(item) for item in arg}
    if tag == "frozenset":
        return frozenset(_build(item) for item in arg)
    if tag == "dict":
        return {_build(key): _build(value) for key, value in arg}
    if tag == "range":
        return list(range(arg))
    if tag == "strs":
        return [f"{arg[0]}{i}" for i in range(arg[1])]
    if tag == "text":
        return arg[0] * arg[1]
    if tag == "records":
        return {str(i): [i, float(i)] for i in range(arg)}
    if tag == "nest":
        value: Any = 1
        for _ in range(arg[1]):
            value = {"list": lambda v: [v], "tuple": lambda v: (v,), "dict": lambda v: {1: v}}[
                arg[0]
            ](value)
        return value
    if tag == "shared":
        item = _build(arg[0])
        return [item] * arg[1]
    raise ValueError(f"unknown tag {tag}")


def _pickled(data: bytes) -> dict[str, Any]:
    out: dict[str, Any] = {"len": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    if len(data) <= 4096:
        out["hex"] = data.hex()
    return out


def run_pickle(op: str, arg: Any) -> dict[str, Any]:
    """``pickle.dump`` of a built value, or ``pickle.load`` of bytes from a file.

    ``dumps``: the pickle (its bytes up to 4 KiB, else its length and SHA-256).
    ``python_pickle``: the same for a value with shared objects, and its ``repr``.
    ``loads``: ``repr`` of what ``pickle.load`` reads from a file of the hex bytes.
    """
    try:
        if op == "loads":
            with tempfile.NamedTemporaryFile("wb+") as file_obj:
                file_obj.write(bytes.fromhex(arg))
                file_obj.seek(0)
                return {"repr": repr(pickle.load(file_obj))}  # noqa: S301
        value = _build(arg)
        buffer = io.BytesIO()
        pickle.dump(value, buffer)
        out = _pickled(buffer.getvalue())
        if op == "python_pickle":
            out["repr"] = repr(value)
        return out
    except Exception as raised:
        return {"raises": [type(raised).__name__, str(raised)]}


def _pickle_case() -> Case:
    case = Case(
        "core/cache/pickle/run_pickle",
        run_pickle,
        "pickle.dump (protocol 4, the C pickler) of the values cache_in_file stores, and "
        "pickle.load of good and bad data from a file.",
    )
    dumps: list[tuple[str, Any]] = [
        ("leaves", [None, True, False, 0, 1, 255, 256, 65535, 65536, -1, -128, -129]),
        ("int limits", [2**31 - 1, -(2**31), 2**31, -(2**31) - 1, 2**62, {"int": str(2**63)}]),
        ("long ints", [{"int": str(2**2040)}, {"int": str(-(2**2047))}, {"int": str(2**2048)}]),
        (
            "byte boundaries",
            [127, 128, -255, -256, -32768, -32769, {"int": str(2**64 - 1)}, {"int": str(-(2**64))}],
        ),
        ("floats", [0.0, -0.0, 1.5, 1e300, float("inf"), float("-inf"), float("nan")]),
        ("strs", ["", "a", "ab", "é", "ÿ", "Ā", "€", "😀", "a" * 255, "a" * 256]),
        ("one-character strs share a memo entry", ["a", "a", "", "", "ÿ", "ÿ", "Ā", "Ā"]),
        ("bytes", [{"bytes": ""}, {"bytes": "00"}, {"bytes": "00"}, {"bytes": "0001"}]),
        ("long bytes and str", [{"bytes": "ab" * 300}, {"text": ["x", 70000]}, 1]),
        ("a pickle shorter than a frame", None),
        ("a long str last", [{"text": ["y", 70000]}]),
        ("tuples", [{"tuple": []}, {"tuple": [1]}, {"tuple": [1, 2]}, {"tuple": [1, 2, 3]}]),
        ("long tuple", {"tuple": [1, 2, 3, 4, "five"]}),
        ("empty containers", [[], {"dict": []}, {"set": []}, {"frozenset": []}]),
        ("frozensets", [{"frozenset": [1, 2]}, {"frozenset": [1, 2]}, {"frozenset": []}]),
        ("one item", [[1], {"dict": [[1, 2]]}, {"set": [1]}, {"frozenset": [3]}]),
        ("dict of str keys", {"dict": [["b", 1], ["a", [1.5, None]], ["c", {"tuple": []}]]}),
        ("dict of other keys", {"dict": [[1, "x"], [{"tuple": [1, "a"]}, 2], [None, 3]]}),
        ("set order", {"set": ["pear", "apple", "fig", 3, 2, 1]}),
        ("list of 999", {"range": 999}),
        ("list of 1000", {"range": 1000}),
        ("list of 1001", {"range": 1001}),
        ("list of 2001", {"range": 2001}),
        ("dict of 999", {"dict": [[i, i] for i in range(999)]}),
        ("dict of 1000", {"dict": [[i, i] for i in range(1000)]}),
        ("dict of 1001", {"dict": [[i, i] for i in range(1001)]}),
        ("set of 1000", {"set": list(range(1000))}),
        ("set of 1001", {"set": list(range(1001))}),
        ("frames of a long list", {"range": 30000}),
        ("frames of a dict", {"records": 5000}),
        ("frames of strs", {"strs": ["value", 9000]}),
        ("a frame of exactly 64 KiB", {"strs": ["", 13454]}),
        # The C recursion the caller uses counts: a call from plain Python code may nest
        # 4999 lists and 9999 tuples, the recorder some less (see rust/PORTING.md).
        ("nested lists below the limit", {"nest": ["list", 4000]}),
        ("nested lists past the limit", {"nest": ["list", 5000]}),
        ("nested tuples below the limit", {"nest": ["tuple", 8000]}),
        ("nested tuples past the limit", {"nest": ["tuple", 10000]}),
        ("nested dicts below the limit", {"nest": ["dict", 4000]}),
        ("nested dicts past the limit", {"nest": ["dict", 5000]}),
    ]
    for label, spec in dumps:
        case.call(label, "dumps", spec)
    shared: list[tuple[str, Any]] = [
        ("a shared list", {"shared": [[1, "two"], 3]}),
        ("a shared str", {"shared": ["text", 300]}),
        ("a shared dict", {"shared": [{"dict": [["k", 1]]}, 2]}),
        ("a shared tuple", {"shared": [{"tuple": [1, [2]]}, 2]}),
    ]
    for label, spec in shared:
        case.call(label, "python_pickle", spec)
    loads: list[tuple[str, str]] = [
        ("empty", ""),
        ("only the protocol", "8004"),
        ("an argument cut off", "80044b"),
        ("unknown opcode 0xff", "ff"),
        ("unknown opcode x", "78"),
        ("unknown opcode NUL", "00"),
        ("unknown opcode quote", "27"),
        ("unknown opcode backslash", "5c"),
        ("frame longer than the data", "8004950500000000000000" + "4b012e"),
        ("protocol 6", "80064e2e"),
        ("protocol 5", "80054e2e"),
        ("no protocol", "4e2e"),
        ("stop after mark", "282e"),
        ("pop of nothing", "302e"),
        ("append without list", "61"),
        ("appends without mark", "8004 5d 4b01 65 2e"),
        ("memo get missing", "8004 68 05 2e"),
        ("memoize empty stack", "80049494"),
        ("memo get and put", "80044e94 94 68 00 68 01 86 2e"),
        ("long binget", "80044e94 6a 00000000 86 2e"),
        ("binput", "80044b05 71 07 30 68 07 2e"),
        ("long binput", "80044b05 72 07000000 30 68 07 2e"),
        ("dup", "80045d94 32 4b01 61 86 2e"),
        ("shared list grows after the get", "80045d94 68 00 4b01 61 86 2e"),
        ("pop mark", "8004 4b01 28 4b02 4b03 31 2e"),
        ("pop pops a mark", "8004 4b01 28 30 2e"),
        ("list and dict opcodes", "8004 28 4b01 4b02 6c 28 4b01 4b02 64 86 2e"),
        ("dict of odd items", "8004 28 4b01 64 2e"),
        ("setitems of odd items", "8004 7d 28 4b01 75 2e"),
        ("setitem to a list", "8004 5d 4b00 4b01 73 2e"),
        ("unhashable dict key", "8004 7d 5d 4b01 73 2e"),
        ("unhashable set item", "8004 8f 28 5d 90 2e"),
        ("unhashable frozenset item", "8004 28 5d 91 2e"),
        (
            "equal keys keep the first key",
            "8004 7d 28 4b01 4b0a 47 3ff0000000000000 4b0b 88 4b0c 75 2e",
        ),
        ("equal set items keep the first", "8004 8f 28 4b01 47 3ff0000000000000 88 90 2e"),
        ("set order of strs", "80048f28 8c0470656172 8c056170706c65 8c03666967 90 2e"),
        ("long1 and long4", "8004 8a 00 8a 02 ff7f 8b 03000000 000080 87 2e"),
        ("long4 negative count", "8004 8b ffffffff 2e"),
        ("binint and floats", "8004 4a feffffff 47 7ff8000000000000 86 2e"),
        ("unicode bad utf-8", "8004 8c 02 ff fe 2e"),
        ("unicode cut utf-8", "8004 8c 01 c3 2e"),
        ("unicode lone surrogate", "8004 8c 03 eda080 2e"),
        ("binunicode and binunicode8", "8004 58 02000000 6869 8d 0100000000000000 21 86 2e"),
        ("binbytes and binbytes8", "8004 42 01000000 61 8e 0000000000000000 86 2e"),
        ("tuple1 of nothing", "8004 85 2e"),
        ("tuple3 across a mark", "8004 4b01 28 4b02 4b03 87 2e"),
        ("empty appends", "8004 5d 28 65 2e"),
        ("empty additems", "8004 8f 28 90 2e"),
        ("additems to a list", "8004 5d 28 4b01 90 2e"),
        ("trailing data after stop", "80044e2e ffff"),
        ("stop with more on the stack", "8004 4b01 4b02 2e"),
        ("global", "8004 63 6275696c74696e730a6c6973740a 2e"),
        ("reduce", "8004 4e 29 52 2e"),
        ("bytearray8", "8005 96 0100000000000000 61 2e"),
        ("protocol 0 text int", "49 31 0a 2e"),
        ("a recursive list", "8004 5d94 68 00 61 2e"),
    ]
    for label, data in loads:
        case.call(label, "loads", data.replace(" ", ""))
    for label, spec in dumps[:30]:
        if label.startswith("nested"):
            continue
        buffer = io.BytesIO()
        pickle.dump(_build(spec), buffer)
        if len(buffer.getvalue()) <= 4096:
            case.call(f"load of {label}", "loads", buffer.getvalue().hex())
    return case


# ---------------------------------------------------------------------- cache_in_file

# The bodies called so far by the functions below, and the value `key_context` returns.
_CACHED_CALLS: list[str] = []
_KEY_CONTEXT: dict[str, Any] = {"value": "a"}


@cache_in_file()
def cached_compute(x: Any, y: Any = 2, *rest: Any, flag: Any = False, **extra: Any) -> Any:
    """A result of all its arguments and the number of bodies called."""
    _CACHED_CALLS.append("cached_compute")
    return {"x": x, "y": y, "rest": rest, "flag": flag, "extra": extra, "n": len(_CACHED_CALLS)}


@cache_in_file(ignore_params=["noise", "stamp"], with_ttl="1 hour")
def cached_ttl(x: Any, noise: Any = None, **extra: Any) -> Any:
    """Valid for an hour; ``noise`` and ``stamp`` (in ``**extra``) are not part of the key."""
    _CACHED_CALLS.append("cached_ttl")
    return [x, len(_CACHED_CALLS)]


@cache_in_file(mode="w+", suffix=".txt")
def cached_text(x: Any) -> Any:
    """A text file; ``x="int"`` returns an int, which a text file does not take."""
    _CACHED_CALLS.append("cached_text")
    if x == "int":
        return len(_CACHED_CALLS)
    return f"text {x} {len(_CACHED_CALLS)}"


@cache_in_file()
def cached_fail(x: Any) -> Any:
    """Raises: no cache file is left."""
    _CACHED_CALLS.append("cached_fail")
    raise ValueError(f"fail {x}")


@cache_in_file()
def cached_deep(levels: int) -> Any:
    """Nested lists, deeper than pickle goes from 5000 levels on."""
    _CACHED_CALLS.append("cached_deep")
    value: Any = len(_CACHED_CALLS)
    for _ in range(levels):
        value = [value]
    return value


@cache_in_file(
    key_context=lambda *args, **kwargs: _KEY_CONTEXT["value"],
    key_context_hold="1 hour",
    with_ttl="2 hours",
)
def cached_context(x: Any) -> Any:
    """Keyed on the context too; a change waits for an hour."""
    _CACHED_CALLS.append("cached_context")
    return [x, _KEY_CONTEXT["value"], len(_CACHED_CALLS)]


@cache_in_file(mode="w+", suffix=".txt")
def cached_reset(x: Any) -> Any:
    """Resets the store singleton in its body; an int is no text, its write fails.

    The wrapper calls ``CacheFileStore()`` afresh for ``create`` and ``delete``: both go
    to the new store.
    """
    _CACHED_CALLS.append("cached_reset")
    CacheFileStore.reset_instance()
    return x


def _wrapped_inner(x: Any) -> Any:
    return x


@cache_in_file()
@functools.wraps(_wrapped_inner)
def cached_wrapper(*args: Any, **kwargs: Any) -> Any:
    """Takes any arguments; its signature is that of ``_wrapped_inner``."""
    _CACHED_CALLS.append("cached_wrapper")
    return [args, kwargs, len(_CACHED_CALLS)]


CACHED_FUNCTIONS: dict[str, Any] = {
    "cached_compute": cached_compute,
    "cached_ttl": cached_ttl,
    "cached_text": cached_text,
    "cached_fail": cached_fail,
    "cached_deep": cached_deep,
    "cached_context": cached_context,
    "cached_wrapper": cached_wrapper,
    "cached_reset": cached_reset,
}


def _cached_call(name: str, args: list[Any], kwargs: dict[str, Any]) -> dict[str, Any]:
    before = len(_CACHED_CALLS)
    result = CACHED_FUNCTIONS[name](*_build(args), **_build({"dict": list(kwargs.items())}))
    out: dict[str, Any] = {"calls": len(_CACHED_CALLS) - before}
    out["repr"] = repr(result) if name != "cached_deep" else f"{type(result).__name__}"
    return out


def _decorated_hash(wrapper: Any) -> str:
    """The ``func_code_hash`` the wrapper of ``cache_in_file`` computed for its function."""
    cells = dict(zip(wrapper.__code__.co_freevars, wrapper.__closure__))
    return str(cells["func_code_hash"].cell_contents)


def run_cached_script(ops: list[list[Any]]) -> dict[str, Any]:
    """``cache_in_file`` operations in a ``run_file_script`` with a cache folder.

    Operations besides those of ``run_file_script``: ``["call", name, args, kwargs]``
    (arguments built as for ``run_pickle``; the result's ``repr`` and the number of
    bodies called), ``["context", value]`` (what ``key_context`` returns from now on),
    ``["calls", name, first, count]`` (``count`` calls with ``x`` from ``first`` on: the
    number of bodies called; their log is dropped), ``["keys"]`` (the keys of the store), ``["store_disk"]`` (the bytes on disk of each file of
    the store),
    ``["corrupt", text]`` (every file of the store holds ``text``, ``junk`` without one). The result holds the code
    hash of each function, the input of the port.
    """
    _CACHED_CALLS.clear()
    _KEY_CONTEXT["value"] = "a"
    # A script is a new process: no states of key_context_hold from the scripts before.
    with cache_module._key_context_lock:
        cache_module._key_context_states.clear()
    hashes = {name: _decorated_hash(wrapper) for name, wrapper in CACHED_FUNCTIONS.items()}
    return {"hashes": hashes, "outcomes": run_file_script("path", ops)}


def _cached_case() -> Case:
    case = Case(
        "core/cache/files/run_cached_script",
        run_cached_script,
        "cache_in_file: the key of the arguments, the control parameters of a call, read and "
        "write failures, key_context with key_context_hold and the cap of its states.",
    )

    def call(name: str, args: list[Any], kwargs: Optional[dict[str, Any]] = None) -> list[Any]:
        return ["call", name, args, kwargs or {}]

    m = 60_000_000  # a minute in microseconds
    case.call(
        "arguments make the key: binding, defaults, *args, **kwargs, ignore_params",
        [
            call("cached_compute", [1]),
            call("cached_compute", [], {"x": 1}),
            call("cached_compute", [1, 2]),
            call("cached_compute", [1, 2, 3, 4], {"flag": True, "z": "extra"}),
            call("cached_compute", [1, 2, 3, 4], {"z": "extra", "flag": True}),
            call("cached_compute", [1], {"b": 1, "a": 2}),
            call("cached_compute", [1], {"a": 2, "b": 1}),
            call("cached_compute", [{"tuple": [1, "é"]}], {"y": {"set": ["s", "t"]}}),
            ["keys"],
            call("cached_ttl", [1], {"noise": 5}),
            call("cached_ttl", [1], {"noise": 6}),
            call("cached_ttl", [1], {"noise": 7, "other": 1}),
            call("cached_ttl", [1], {"other": 1, "noise": 8}),
            call("cached_ttl", [1], {"other": 1, "stamp": 1}),
            call("cached_ttl", [1], {"other": 1, "stamp": 2}),
            call("cached_wrapper", [1, 2]),
            call("cached_wrapper", [1], {"k": 2}),
            call("cached_wrapper", [], {"x": 1}),
            call("cached_wrapper", [1]),
            ["keys"],
        ],
    )
    case.call(
        "control parameters of a call: force_update, until_datetime, with_ttl, until_date",
        [
            call("cached_ttl", [1]),
            call("cached_ttl", [1], {"force_update": True}),
            call("cached_ttl", [1], {"with_ttl": "1 hour"}),
            call("cached_ttl", [1], {"with_ttl": "2 hours"}),
            call("cached_ttl", [1], {"until_datetime": "2024-06-15T18:00:00+00:00"}),
            call(
                "cached_ttl",
                [1],
                {"with_ttl": "2 hours", "until_datetime": "2024-06-15T18:00:00+00:00"},
            ),
            call("cached_ttl", [1], {"until_date": "2024-06-16"}),
            call("cached_ttl", [1], {"until_datetime": None}),
            call("cached_ttl", [1], {"force_update": False}),
            ["at", FILE_NOW + 120 * m],
            call("cached_ttl", [1]),
            call("cached_ttl", [1]),
            ["keys"],
        ],
    )
    case.call(
        "read and write failures: a text file, a call that raises, too deep, bad pickles",
        [
            call("cached_text", ["a"]),
            call("cached_text", ["a"]),
            call("cached_text", ["int"]),
            call("cached_text", ["int"]),
            call("cached_fail", [1]),
            call("cached_deep", [6000]),
            call("cached_deep", [6000]),
            call("cached_deep", [3]),
            call("cached_deep", [3]),
            call("cached_compute", [7]),
            ["keys"],
            ["corrupt"],
            call("cached_compute", [7]),
            call("cached_compute", [7]),
            call("cached_text", ["a"]),
            call("cached_deep", [3]),
            ["keys"],
            ["corrupt", "a longer text than the pickles: " + "x" * 200],
            call("cached_compute", [7]),
            call("cached_compute", [7]),
            ["store_disk"],
        ],
    )
    case.call(
        "key_context and key_context_hold: changes, held changes, force_update, a bad file",
        [
            call("cached_context", [1]),
            call("cached_context", [1]),
            ["context", "b"],
            call("cached_context", [1]),
            ["context", "c"],
            call("cached_context", [1]),
            call("cached_context", [1]),
            ["context", "b"],
            call("cached_context", [1]),
            ["context", "c"],
            call("cached_context", [1]),
            ["at", FILE_NOW + 61 * m],
            call("cached_context", [1]),
            ["context", "d"],
            ["at", FILE_NOW + 62 * m],
            call("cached_context", [1]),
            call("cached_context", [1], {"force_update": True}),
            ["context", "e"],
            ["at", FILE_NOW + 240 * m],
            call("cached_context", [1]),
            ["context", "f"],
            ["at", FILE_NOW + 241 * m],
            call("cached_context", [1]),
            ["corrupt"],
            ["context", "g"],
            call("cached_context", [1]),
            call("cached_context", [1]),
            ["clear", {"clear_all": True}],
            ["context", "h"],
            call("cached_context", [1]),
            ["keys"],
        ],
    )
    case.call(
        "the store is taken afresh for create and delete: a body that resets the singleton",
        [
            call("cached_reset", ["a"]),
            ["keys"],
            call("cached_reset", ["a"]),
            ["keys"],
            ["set", "other", {"bytes_io": "00"}, {}],
            call("cached_reset", [1]),
            ["keys"],
        ],
    )
    case.call(
        "key_context_hold ends at its end: a change exactly an hour after the switch applies",
        [
            call("cached_context", [5]),
            ["context", "b"],
            call("cached_context", [5]),
            ["context", "c"],
            ["at", FILE_NOW + 60 * m - 1],
            call("cached_context", [5]),
            ["at", FILE_NOW + 60 * m],
            call("cached_context", [5]),
        ],
    )
    case.call(
        "key_context_hold keeps the states of 256 argument keys, then forgets all",
        [
            call("cached_context", [0]),
            ["context", "b"],
            call("cached_context", [0]),
            ["context", "c"],
            call("cached_context", [0]),
            ["calls", "cached_context", 1, 255],
            ["context", "d"],
            call("cached_context", [0]),
            ["context", "e"],
            ["calls", "cached_context", 256, 1],
            ["context", "f"],
            call("cached_context", [0]),
        ],
    )
    return case


# --------------------------------------------------------------------- cachesettings


def run_cache_settings(
    data: dict[str, Any], home_assistant_addon: bool, data_folder_path: Optional[str]
) -> dict[str, Any]:
    """``CacheCommonSettings.model_validate(data)``, its JSON and ``path()``.

    ``self.config`` (the class variable of ``SettingsBaseModel``) is a stand-in whose
    ``general`` has the given ``home_assistant_addon`` and ``data_folder_path``.
    """
    try:
        settings = CacheCommonSettings.model_validate(data)
    except Exception as raised:
        return {"raises": [type(raised).__name__, str(raised)]}
    general = types.SimpleNamespace(
        home_assistant_addon=home_assistant_addon,
        data_folder_path=None if data_folder_path is None else Path(data_folder_path),
    )
    saved = SettingsBaseModel.config
    SettingsBaseModel.config = types.SimpleNamespace(general=general)
    try:
        path = settings.path()
    finally:
        SettingsBaseModel.config = saved
    return {
        "repr": repr(settings),
        "json": settings.to_json(),
        "path": None if path is None else [type(path).__name__, str(path)],
    }


def _settings_case() -> Case:
    case = Case(
        "core/cache/settings/run_cache_settings",
        run_cache_settings,
        "CacheCommonSettings: validation, JSON and path() of the cache folder.",
    )
    inputs: list[tuple[str, dict[str, Any], bool, Optional[str]]] = [
        ("defaults", {}, False, "/srv/eos"),
        ("defaults without a data folder", {}, False, None),
        ("home assistant add-on", {"subpath": "other"}, True, None),
        ("no subpath", {"subpath": None}, False, "/srv/eos"),
        ("a relative subpath, normalized", {"subpath": "data/x/../y//z/."}, False, "/srv/eos"),
        ("an absolute subpath replaces the folder", {"subpath": "/abs/cache"}, False, "/srv"),
        ("an empty subpath", {"subpath": ""}, False, "/srv/eos"),
        ("a relative data folder", {"subpath": "c"}, False, "."),
        ("two leading slashes", {"subpath": "c"}, False, "//srv"),
        ("the root as data folder", {"subpath": "cache"}, False, "/"),
        ("the root with two slashes as data folder", {"subpath": "cache"}, False, "//"),
        ("the root and the subpath .", {"subpath": "."}, False, "/"),
        ("the root with two slashes and the subpath .", {"subpath": "."}, False, "//"),
        ("the smallest interval", {"cleanup_interval": 5}, False, "/srv"),
        ("an interval below 5", {"cleanup_interval": 4.9}, False, "/srv"),
        ("an interval as text", {"cleanup_interval": "10"}, False, "/srv"),
        ("an interval that is no number", {"cleanup_interval": "soon"}, False, "/srv"),
        ("a subpath that is no path", {"subpath": 5}, False, "/srv"),
        ("an unknown field", {"other": 1}, False, "/srv"),
    ]
    for label, data, addon, folder in inputs:
        case.call(label, data, addon, folder)
    return case


# ------------------------------------------------------------ the key arguments

# Signatures with a ``**kw`` that a call which does not bind leaves to the fallback.
_KEY_SIGNATURES = ["x, **kw", "a, *args, c, **kw", "a, b=1, /, c=2, *args, d, **kw"]


def _parameters(text: str) -> list[list[Any]]:
    """``[name, kind, has_default]`` of each parameter of a signature written as text."""
    kind = int(inspect.Parameter.POSITIONAL_OR_KEYWORD)
    params: list[list[Any]] = []
    for part in text.split(", "):
        if part == "/":
            for param in params:
                param[1] = int(inspect.Parameter.POSITIONAL_ONLY)
        elif part == "*":
            kind = int(inspect.Parameter.KEYWORD_ONLY)
        elif part.startswith("**"):
            params.append([part[2:], int(inspect.Parameter.VAR_KEYWORD), False])
        elif part.startswith("*"):
            params.append([part[1:], int(inspect.Parameter.VAR_POSITIONAL), False])
            kind = int(inspect.Parameter.KEYWORD_ONLY)
        else:
            name, _, default = part.partition("=")
            params.append([name, kind, bool(default)])
    return params


def run_key_arguments(params: list[list[Any]], calls: list[list[Any]]) -> list[Any]:
    """``_cache_key_arguments`` of each ``[args, kwargs, ignore_params]``: its ``repr``.

    ``params`` are ``[name, kind, has_default]``; the arguments are built as for
    ``run_pickle``, the keyword arguments from ``[[name, spec], ...]``.
    """
    signature = inspect.Signature(
        [
            inspect.Parameter(
                name,
                inspect._ParameterKind(kind),
                default=0 if has_default else inspect.Parameter.empty,
            )
            for name, kind, has_default in params
        ]
    )
    outcomes: list[Any] = []
    for args, kwargs, ignore in calls:
        built = {name: _build(spec) for name, spec in kwargs}
        try:
            arguments = cache_module._cache_key_arguments(
                signature, tuple(_build(args)), built, ignore
            )
            outcomes.append(repr(arguments))
        except Exception as e:  # noqa: BLE001 - the outcome is the error
            outcomes.append({"raises": [type(e).__name__, str(e)]})
    return outcomes


# Values of ``kw`` passed besides arguments that do not bind: ``dict(value)`` of each.
_KW_VALUES: list[Any] = [
    3,
    None,
    2.5,
    True,
    "ab",
    "abc",
    {"bytes": "6162"},
    [],
    [["p", 1], ["q", 2]],
    [["b", 1], ["q", 2]],
    {"tuple": [{"tuple": ["k", "v"]}]},
    [1],
    [["a"]],
    [["a", 1, 2]],
    [[[], 1]],
    ["pq"],
    [{"set": [5]}],
    [{"dict": [["m", 1], ["n", 2]]}],
    {"dict": [["b", 1], ["c", 2]]},
    {"set": [1]},
    {"frozenset": []},
    [["p", 1], ["p", 2]],
]


def _key_arguments_case() -> Case:
    case = Case(
        "core/cache/files/run_key_arguments",
        run_key_arguments,
        "_cache_key_arguments: the fallback for arguments that do not bind and dict() of "
        "the **kwargs entry, ignore_params.",
    )
    for text in _KEY_SIGNATURES:
        calls = [[[1], [["x", 2], ["a", 2], ["kw", value]], ["b"]] for value in _KW_VALUES]
        calls += [[[1], [["kw", value]], ["b"]] for value in _KW_VALUES]
        # A copy: the recording would show the specs used twice as one object.
        case.call(
            f"dict() of the **kw entry: {text}", _parameters(text), json.loads(json.dumps(calls))
        )
    return case


def record() -> list[Case]:
    """Record the cases of ``core/cache.py``."""
    return [
        _memory_case(),
        _file_case(),
        _digest_case(),
        _digest_recursion_case(),
        _pickle_case(),
        _cached_case(),
        _settings_case(),
        _key_arguments_case(),
    ]
