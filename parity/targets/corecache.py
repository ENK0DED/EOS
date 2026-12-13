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
import inspect
import io
import os
import re
import shutil
import tempfile
from pathlib import Path
from typing import Any, Iterator, Optional

import numpy as np
from loguru import logger

# Imported by get_config() on its first call, which reads the clock: import it before
# any script, so that the clock reads of a script do not depend on the targets before it.
import akkudoktoreos.config.config  # noqa: F401
from akkudoktoreos.core import cache as cache_module
from akkudoktoreos.core import coreabc
from akkudoktoreos.core.cache import (
    CacheEnergyManagementStore,
    CacheFileStore,
    cache_energy_management,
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


def _memory_operation(op: list[Any]) -> Any:
    kind = op[0]
    store_cls = CacheEnergyManagementStore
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
    if kind == "write":
        return script.files[op[1]].write(_data(op[2]))
    if kind == "read":
        return script.files[op[1]].read()
    if kind == "seek":
        return script.files[op[1]].seek(op[2])
    if kind == "close":
        return script.files[op[1]].close()
    if kind == "closed":
        return script.files[op[1]].closed
    if kind == "at":
        datetimeutil._FrozenDatetime.now_us = op[1]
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
        return os.fstat(script.files[op[1]].fileno()).st_blksize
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
        (script.folder / op[1]).chmod(op[2])
        return None
    raise KeyError(kind)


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
        "ttl: create keeps an expired entry, set replaces it",
        "path",
        [
            ["create", "t", {"with_ttl": "1 hour"}],
            ["write", 0, {"hex": "01"}],
            ["at", FILE_NOW + 2 * H],
            ["get", "t", {"ttl_duration": "1 hour"}],
            ["create", "t", {"with_ttl": "1 hour"}],
            ["set", "t", {"bytes_io": "02"}, {"with_ttl": "1 hour"}],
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
        "delete: by key, by before_datetime, until (raises), in-memory and gone files",
        "path",
        [
            ["create", "d1", {}],
            ["write", 0, {"hex": "61"}],
            ["delete", "d1", {}],
            ["closed", 0],
            ["get", "d1", {}],
            ["create", "d2", {"until_datetime": TODAY_NOON}],
            ["delete", "d2", {"until_datetime": TODAY_NOON}],
            ["delete", "d2", {"until_date": "2024-06-15"}],
            ["delete", "d2", {"before_datetime": "2024-06-15T11:00:00+00:00"}],
            ["delete", "d2", {"before_datetime": "2024-06-15T13:00:00+00:00"}],
            ["set", "m", {"bytes_io": "41"}, {}],
            ["delete", "m", {}],
            ["create", "d3", {"delete": True}],
            ["delete", "d3", {}],
            ["create", "d4", {}],
            ["unlink_file", 4],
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
        "text and binary modes, the search log reads the file",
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


def record() -> list[Case]:
    """Record the cases of ``core/cache.py``."""
    return [_memory_case(), _file_case()]
