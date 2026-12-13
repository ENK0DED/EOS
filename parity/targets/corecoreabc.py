"""Golden cases of ``akkudoktoreos.core.coreabc``: singletons, accessors and mixins.

Every call runs a *script*: a list of operations on the module state of ``coreabc``
(``SingletonMixin._instances`` and the globals ``_config_eos`` ...), in a state as at the
start of a process. The globals are saved before and restored after each script, and
the classes the script created are taken out of ``SingletonMixin._instances``.

The classes behind the accessors are stand-ins of the same shape (``StandIn...``): each
is a ``SingletonMixin`` whose ``__init__`` writes a line into the trace and then runs the
actions a ``plan`` operation gave it (call an accessor, set ``_initialized``, raise). The
accessors import their class inside the function, so the stand-ins replace the module
attributes (``akkudoktoreos.config.config.ConfigEOS`` ...) while a script runs. The
configuration stand-in has the real ``ConfigEOS.documentation_mode`` and the default
``_init_config_eos`` of ``ConfigEOS``. The real classes need a configuration on disk
and the whole application; their own cases belong to their packages.

The classes of the ``SingletonMixin`` scripts cover what a subclass can do: no
``__init__`` of its own (``Plain``), a guarded ``__init__`` as most EOS classes have
(``Guarded``), an unguarded one as ``Database.__init__`` (``Unguarded``), state set
before ``super().__init__`` as ``CacheFileStore.__init__`` (``Storing``), a subclass of
a singleton (``SubGuarded``) and an ``__init__`` that raises (``Failing``).

The outcome of each operation: the object it returned as the number of its first
appearance in the script (identity, not equality), its attributes, the trace lines and
the log records (level and message) the operation wrote, or the exception.
"""

import contextlib
import importlib
from typing import Any, Iterator

import pendulum
from loguru import logger

from akkudoktoreos.config.config import ConfigEOS
from akkudoktoreos.core import coreabc
from akkudoktoreos.core.coreabc import SingletonMixin, StartMixin
from parity.case import Case

TRACE: list[Any] = []

# Actions of the stand-ins' __init__, by class name (see ``plan``).
PLANS: dict[str, list[Any]] = {}


def _attributes(obj: Any) -> dict[str, Any]:
    """The attributes of ``obj`` by name; lists copied (the codec records identity)."""
    return {
        key: list(value) if isinstance(value, list) else value
        for key, value in sorted(vars(obj).items())
    }


class Plain(SingletonMixin):
    """A singleton without ``__init__`` of its own."""


class Guarded(SingletonMixin):
    """The guarded ``__init__`` of most EOS singletons."""

    def __init__(self, *args: Any) -> None:
        TRACE.append([type(self).__name__ + ".__init__", list(args)])
        if hasattr(self, "_initialized"):
            return
        self.args = list(args)
        super().__init__()


class SubGuarded(Guarded):
    """A subclass of a singleton class: an instance of its own."""


class Unguarded(SingletonMixin):
    """An ``__init__`` whose body runs on every construction (``Database.__init__``)."""

    def __init__(self) -> None:
        TRACE.append(["Unguarded.__init__"])
        super().__init__()
        self.body_runs = getattr(self, "body_runs", 0) + 1


class Storing(SingletonMixin):
    """State set before ``super().__init__`` (``CacheFileStore.__init__``)."""

    def __init__(self, *args: Any) -> None:
        TRACE.append(["Storing.__init__", list(args)])
        if hasattr(self, "_initialized"):
            return
        self.store = list(args)
        super().__init__(*args)


class Failing(SingletonMixin):
    """An ``__init__`` that raises while ``Failing.fail`` is set."""

    fail = True

    def __init__(self) -> None:
        TRACE.append(["Failing.__init__"])
        if hasattr(self, "_initialized"):
            return
        if Failing.fail:
            raise ValueError("Failing.__init__ failed")
        super().__init__()


CLASSES: dict[str, type[SingletonMixin]] = {
    cls.__name__: cls for cls in (Plain, Guarded, SubGuarded, Unguarded, Storing, Failing)
}


# ---------------------------------------------------------------- accessor stand-ins

ACCESSORS = {
    "adapter": coreabc.get_adapter,
    "config": coreabc.get_config,
    "database": coreabc.get_database,
    "ems": coreabc.get_ems,
    "measurement": coreabc.get_measurement,
    "prediction": coreabc.get_prediction,
    "resource_registry": coreabc.get_resource_registry,
}


def _run_plan(name: str, obj: Any) -> None:
    for action in PLANS.get(name, []):
        if action[0] == "get":
            try:
                got = ACCESSORS[action[1]](init=action[2])
                TRACE.append([name, "get", action[1], ["object", _number(got)]])
            except Exception as raised:
                TRACE.append([name, "get", action[1], [type(raised).__name__, str(raised)]])
        elif action[0] == "mark":
            obj._initialized = True
        elif action[0] == "raise":
            raise ValueError(f"{name} failed")
        elif action[0] == "singletons_init":
            coreabc.singletons_init()
            TRACE.append([name, "singletons_init"])
        elif action[0] == "init_config_eos":
            TRACE.append([name, "init_config_eos", dict(StandInConfig._init_config_eos)])


class _StandIn(SingletonMixin):
    """A class behind an accessor: traces its ``__init__`` and runs its plan."""

    def __init__(self) -> None:
        name = type(self).__name__
        TRACE.append([name + ".__init__", hasattr(self, "_initialized")])
        if hasattr(self, "_initialized"):
            return
        _run_plan(name, self)
        super().__init__()


class StandInConfig(_StandIn):
    """``ConfigEOS``: its ``documentation_mode`` and ``_init_config_eos``."""

    _init_config_eos = dict(ConfigEOS._init_config_eos)
    _force_documentation_mode = False
    documentation_mode: Any = classmethod(ConfigEOS.documentation_mode.__func__)  # type: ignore[attr-defined]


class StandInAdapter(_StandIn):
    """``Adapter``."""


class StandInDatabase(_StandIn):
    """``Database``."""


class StandInEms(_StandIn):
    """``EnergyManagement``, with a ``start_datetime``."""

    start_datetime = pendulum.datetime(2024, 6, 15, 10, 20, 30, 123456, tz="UTC")


class StandInMeasurement(_StandIn):
    """``Measurement``."""


class StandInPrediction(_StandIn):
    """``Prediction``."""


class StandInResourceRegistry(_StandIn):
    """``ResourceRegistry``."""


STAND_INS: dict[str, tuple[str, str, type[_StandIn]]] = {
    "adapter": ("akkudoktoreos.adapter.adapter", "Adapter", StandInAdapter),
    "config": ("akkudoktoreos.config.config", "ConfigEOS", StandInConfig),
    "database": ("akkudoktoreos.core.database", "Database", StandInDatabase),
    "ems": ("akkudoktoreos.core.ems", "EnergyManagement", StandInEms),
    "measurement": ("akkudoktoreos.measurement.measurement", "Measurement", StandInMeasurement),
    "prediction": ("akkudoktoreos.prediction.prediction", "Prediction", StandInPrediction),
    "resource_registry": (
        "akkudoktoreos.devices.devices",
        "ResourceRegistry",
        StandInResourceRegistry,
    ),
}

GLOBALS = (
    "_adapter_eos",
    "_config_eos",
    "_ems_eos",
    "_database_eos",
    "_measurement_eos",
    "_prediction_eos",
    "_resource_registry_eos",
    "_config_eos_setup_running",
    "_singletons_init_running",
)

# The objects of a script by id, in the order of their first appearance.
_NUMBERS: dict[int, int] = {}
_KEEP: list[Any] = []


def _number(obj: Any) -> int:
    if id(obj) not in _NUMBERS:
        _NUMBERS[id(obj)] = len(_NUMBERS)
        _KEEP.append(obj)
    return _NUMBERS[id(obj)]


@contextlib.contextmanager
def _fresh_process() -> Iterator[list[list[str]]]:
    """The state of ``coreabc`` at the start of a process, restored afterwards."""
    saved_globals = {name: getattr(coreabc, name) for name in GLOBALS}
    saved_classes = {}
    for module_name, attribute, stand_in in STAND_INS.values():
        module = importlib.import_module(module_name)
        saved_classes[module_name, attribute] = getattr(module, attribute)
        setattr(module, attribute, stand_in)
    for name in GLOBALS:
        setattr(coreabc, name, False if name.endswith("_running") else None)
    created = [*CLASSES.values()] + [stand_in for _, _, stand_in in STAND_INS.values()]
    StandInConfig._init_config_eos = dict(ConfigEOS._init_config_eos)
    StandInConfig._force_documentation_mode = False
    Failing.fail = True
    TRACE.clear()
    PLANS.clear()
    _NUMBERS.clear()
    _KEEP.clear()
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
        for cls in created:
            SingletonMixin._instances.pop(cls, None)
        for (module_name, attribute), cls in saved_classes.items():
            setattr(importlib.import_module(module_name), attribute, cls)
        for name, value in saved_globals.items():
            setattr(coreabc, name, value)
        _NUMBERS.clear()
        _KEEP.clear()


class _Started(StartMixin):
    """A class with ``StartMixin``."""


def _operation(op: list[Any]) -> Any:
    kind = op[0]
    if kind == "new":
        obj = CLASSES[op[1]](*op[2])
        return {"object": _number(obj), "attributes": _attributes(obj)}
    if kind == "attributes":
        return _attributes(CLASSES[op[1]]._instances[CLASSES[op[1]]])
    if kind == "reset":
        return CLASSES[op[1]].reset_instance()
    if kind == "has":
        return CLASSES[op[1]] in SingletonMixin._instances
    if kind == "fail":
        Failing.fail = op[1]
        return None
    if kind == "get":
        got = ACCESSORS[op[1]](init=op[2])
        return {"object": _number(got)}
    if kind == "get_default":
        return {"object": _number(ACCESSORS[op[1]]())}
    if kind == "plan":
        PLANS[STAND_INS[op[1]][2].__name__] = op[2]
        return None
    if kind == "documentation_mode":
        StandInConfig._force_documentation_mode = op[1]
        return coreabc.documentation_mode()
    if kind == "config_initialized":
        return coreabc.config_initialized()
    if kind == "init_config_eos":
        return dict(StandInConfig._init_config_eos)
    if kind == "singletons_init":
        return coreabc.singletons_init()
    if kind == "mixin":
        prop = {
            "config": "config",
            "adapter": "adapter",
            "measurement": "measurement",
            "prediction": "prediction",
            "ems": "ems",
            "database": "database",
        }[op[1]]
        mixin = {
            "config": coreabc.ConfigMixin,
            "adapter": coreabc.AdapterMixin,
            "measurement": coreabc.MeasurementMixin,
            "prediction": coreabc.PredictionMixin,
            "ems": coreabc.EnergyManagementSystemMixin,
            "database": coreabc.DatabaseMixin,
        }[op[1]]
        return {"object": _number(getattr(mixin, prop))}
    if kind == "ems_start_datetime":
        # The codec carries no date-times: its text.
        return _Started.ems_start_datetime.to_iso8601_string()
    raise KeyError(kind)


def run_script(ops: list[list[Any]]) -> list[Any]:
    """Run the operations in a fresh process state; return the outcome of each one."""
    outcomes: list[Any] = []
    with _fresh_process() as logs:
        for op in ops:
            TRACE.clear()
            outcome: dict[str, Any] = {}
            try:
                outcome["result"] = _operation(op)
            except Exception as raised:
                outcome["raises"] = [type(raised).__name__, str(raised)]
            outcome["trace"] = list(TRACE)
            outcome["logs"] = list(logs)
            logs.clear()
            outcomes.append(outcome)
    return outcomes


def run_singleton_script(ops: list[list[Any]]) -> list[Any]:
    """``run_script`` for the cases of ``SingletonMixin``."""
    return run_script(ops)


def run_accessor_script(ops: list[list[Any]]) -> list[Any]:
    """``run_script`` for the cases of the accessors, mixins and ``singletons_init``."""
    return run_script(ops)


def _singleton_case() -> Case:
    case = Case(
        "core/coreabc/singleton/run_singleton_script",
        run_singleton_script,
        "SingletonMixin: one instance per class, __init__ on every construction, the guard, "
        "reset_instance, arguments of a second construction, a subclass, a failing "
        "__init__ and object.__init__ with arguments.",
    )
    case.call(
        "plain: twice the same object, reset, a new object",
        [
            ["has", "Plain"],
            ["new", "Plain", []],
            ["new", "Plain", []],
            ["has", "Plain"],
            ["reset", "Plain"],
            ["has", "Plain"],
            ["reset", "Plain"],
            ["new", "Plain", []],
        ],
    )
    case.call(
        "plain: arguments reach object.__init__, the instance stays registered",
        [["new", "Plain", [1]], ["has", "Plain"], ["new", "Plain", []], ["new", "Plain", [2]]],
    )
    case.call(
        "guarded: a second construction with other arguments",
        [
            ["new", "Guarded", [1, 2]],
            ["new", "Guarded", [3]],
            ["new", "Guarded", []],
            ["attributes", "Guarded"],
        ],
    )
    case.call(
        "subclass: an instance of its own",
        [
            ["new", "SubGuarded", ["sub"]],
            ["new", "Guarded", ["base"]],
            ["new", "SubGuarded", []],
            ["reset", "Guarded"],
            ["has", "SubGuarded"],
            ["new", "Guarded", ["again"]],
            ["new", "SubGuarded", []],
        ],
    )
    case.call(
        "unguarded: the body runs every time",
        [
            ["new", "Unguarded", []],
            ["new", "Unguarded", []],
            ["new", "Unguarded", []],
            ["reset", "Unguarded"],
            ["new", "Unguarded", []],
        ],
    )
    case.call(
        "storing: state set again after a failed super().__init__",
        [
            ["new", "Storing", [1]],
            ["attributes", "Storing"],
            ["new", "Storing", [2, 3]],
            ["new", "Storing", []],
            ["new", "Storing", [4]],
            ["attributes", "Storing"],
        ],
    )
    case.call(
        "failing: registered, not initialized, initialized by the next construction",
        [
            ["new", "Failing", []],
            ["has", "Failing"],
            ["new", "Failing", []],
            ["fail", False],
            ["new", "Failing", []],
            ["fail", True],
            ["new", "Failing", []],
            ["reset", "Failing"],
            ["new", "Failing", []],
        ],
    )
    return case


def _accessor_case() -> Case:
    case = Case(
        "core/coreabc/accessors/run_accessor_script",
        run_accessor_script,
        "get_config, get_adapter, get_database, get_ems, get_measurement, get_prediction, "
        "get_resource_registry with their init arguments and errors, documentation mode, "
        "config_initialized, the configuration in setup, the mixins, ems_start_datetime and "
        "singletons_init, on stand-ins of the classes.",
    )
    names = list(ACCESSORS)
    case.call(
        "before init, each accessor raises",
        [["get", name, False] for name in names]
        + [["get_default", name] for name in names]
        + [["config_initialized"]],
    )
    case.call(
        "init creates once, later calls without init return it",
        [
            op
            for name in names
            for op in (["get", name, True], ["get", name, False], ["get", name, True])
        ]
        + [["config_initialized"]],
    )
    case.call(
        "documentation mode creates without init",
        [["documentation_mode", True]]
        + [["get", name, False] for name in names]
        + [["documentation_mode", False], ["config_initialized"]],
    )
    case.call(
        "config init dicts: an empty dict is false, a dict replaces _init_config_eos",
        [
            ["get", "config", {}],
            ["init_config_eos"],
            ["documentation_mode", True],
            ["plan", "config", [["init_config_eos"]]],
            ["get", "config", {"with_env_settings": False, "with_file_settings": True}],
            ["init_config_eos"],
            ["get", "config", {"with_init_settings": False}],
            ["init_config_eos"],
        ],
    )
    case.call(
        "config init dict without documentation mode",
        [
            ["plan", "config", [["init_config_eos"]]],
            ["get", "config", {"with_dotenv_settings": False}],
            ["init_config_eos"],
        ],
    )
    case.call(
        "the configuration in setup: before and after _initialized",
        [
            [
                "plan",
                "config",
                [
                    ["get", "config", True],
                    ["get", "config", False],
                    ["mark"],
                    ["get", "config", False],
                    ["get", "database", True],
                ],
            ],
            ["plan", "database", [["get", "config", False]]],
            ["get", "config", True],
            ["config_initialized"],
            ["get", "database", False],
        ],
    )
    case.call(
        "a failing constructor leaves the global unset",
        [
            ["plan", "config", [["raise"]]],
            ["get", "config", True],
            ["config_initialized"],
            ["plan", "config", []],
            ["get", "config", True],
            ["config_initialized"],
            ["plan", "measurement", [["raise"]]],
            ["get", "measurement", True],
            ["get", "measurement", False],
            ["plan", "measurement", []],
            ["get", "measurement", True],
        ],
    )
    case.call(
        "a constructor that fails during setup of the configuration",
        [
            ["plan", "config", [["mark"], ["raise"]]],
            ["get", "config", True],
            ["config_initialized"],
            ["plan", "config", []],
            ["get", "config", True],
            ["config_initialized"],
        ],
    )
    case.call(
        "accessors inside constructors",
        [
            [
                "plan",
                "prediction",
                [
                    ["get", "measurement", False],
                    ["get", "measurement", True],
                    ["get", "config", False],
                ],
            ],
            ["plan", "measurement", [["get", "prediction", False]]],
            ["get", "prediction", True],
            ["get", "measurement", False],
        ],
    )
    case.call(
        "mixins and ems_start_datetime",
        [
            ["mixin", name]
            for name in ("config", "adapter", "measurement", "prediction", "ems", "database")
        ]
        + [["ems_start_datetime"]]
        + [["get", name, True] for name in names]
        + [
            ["mixin", name]
            for name in ("config", "adapter", "measurement", "prediction", "ems", "database")
        ]
        + [["ems_start_datetime"]],
    )
    case.call(
        "singletons_init: the order and what exists",
        [
            ["get", "database", True],
            ["get", "prediction", True],
            ["singletons_init"],
            ["config_initialized"],
            ["singletons_init"],
        ]
        + [["get", name, False] for name in names],
    )
    case.call(
        "singletons_init: a recursive call returns, a failure stops it",
        [
            ["plan", "config", [["mark"]]],
            ["plan", "adapter", [["get", "ems", False], ["singletons_init"]]],
            ["plan", "database", [["raise"]]],
            ["singletons_init"],
        ]
        + [["get", name, False] for name in names]
        + [["plan", "database", []], ["singletons_init"]]
        + [["get", name, False] for name in names],
    )
    return case


def record() -> list[Case]:
    """Record the cases of ``coreabc``."""
    return [_singleton_case(), _accessor_case()]
