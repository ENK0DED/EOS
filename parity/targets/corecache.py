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
from typing import Any, Iterator

import numpy as np
from loguru import logger

from akkudoktoreos.core.cache import CacheEnergyManagementStore, cache_energy_management
from parity.case import Case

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


def record() -> list[Case]:
    """Record the cases of ``core/cache.py``."""
    return [_memory_case()]
