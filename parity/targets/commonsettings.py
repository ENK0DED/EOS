"""Golden cases of the settings models that belong to no device and no forecast provider.

``rust/crates/eos-commonsettings`` declares these models of ``akkudoktoreos`` again and
replays what they do: validation (Python values, the strings an environment variable gives,
JSON texts), assignment, the dumps of ``PydanticBaseModel`` with their keywords, the field
descriptions, and the functions of their modules.

What a model reads from outside it is set per call by ``_runtime`` and recorded as an
observation: the variables of ``os.environ`` (``HASSIO_TOKEN`` of a Home Assistant add-on),
``SettingsBaseModel.config``, ``get_ems`` and ``documentation_mode`` of the optimization,
the lookups of ``socket.gethostbyname`` and ``pwd.getpwnam`` (answered by stand-ins, so that
no case depends on the network or on the users of the machine; the stand-in of
``gethostbyname`` encodes the name with the ``idna`` codec first, as ``socket`` does), and the
log records of loguru. Values are in the tagged form of ``parity/pydanticcodec.py``.
"""

import contextlib
import math
import os
import pwd
import socket
from collections.abc import Iterator
from pathlib import Path
from typing import Any

from loguru import logger
from pydantic import BaseModel, ValidationError

from akkudoktoreos.config import configabc
from akkudoktoreos.config.configabc import ConfigSaveMode, ConfigScope, SettingsBaseModel
from akkudoktoreos.core import emsettings
from akkudoktoreos.core.emsettings import EnergyManagementCommonSettings, EnergyManagementMode
from akkudoktoreos.core.logsettings import LoggingCommonSettings
from akkudoktoreos.optimization.searchsettings import SearchCommonSettings, SearchEffort
from akkudoktoreos.utils.utils import UtilsCommonSettings
from parity.case import Case
from parity.pydanticcodec import attempt, decode, encode, error_outcome, instance_outcome
from parity.targets.pydanticmodels import describe_class

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        SettingsBaseModel,
        EnergyManagementCommonSettings,
        LoggingCommonSettings,
        UtilsCommonSettings,
        SearchCommonSettings,
    )
}
ENUMS: dict[str, Any] = {
    cls.__name__: cls for cls in (ConfigSaveMode, ConfigScope, EnergyManagementMode, SearchEffort)
}

# The variables of the environment a call may set; the recorder's environment has none.
ENVIRONMENT_NAMES = (
    "HASSIO_TOKEN",
    "SUPERVISOR_TOKEN",
    "HOMEASSISTANT_CONFIG",
    "HOMEASSISTANT_VERSION",
)

# The answers of the stand-in of `socket.gethostbyname`, by the name it is given.
HOSTS = {"localhost": "127.0.0.1", "eos.local": "192.168.1.5", "EOS.LOCAL.": "192.168.1.5"}
# The users of the stand-in of `pwd.getpwnam`.
USERS = ("root", "eos")


class _Stub:
    """An object with the given attributes, a stand-in for the configuration and the EMS."""

    def __init__(self, **attributes: Any) -> None:
        for name, value in attributes.items():
            setattr(self, name, value)


@contextlib.contextmanager
def _runtime(context: dict[str, Any] | None) -> Iterator[dict[str, list[Any]]]:
    """Set what the models read from outside for one call and observe what they do.

    ``context`` holds ``env`` (variables to set), ``config`` (``None`` for no configuration,
    else ``{"data_output_path": text or None}``), ``ems`` and ``documentation`` (for the
    optimization, see ``_ems``). Yields the observations: ``logs`` (level and message of
    every loguru record), ``lookups`` (each name given to ``gethostbyname`` and its answer)
    and ``users`` (each name given to ``getpwnam`` and its answer).
    """
    context = context or {}
    observed: dict[str, list[Any]] = {"logs": [], "lookups": [], "users": []}

    def sink(message: Any) -> None:
        record = message.record
        observed["logs"].append([record["level"].name, record["message"]])

    def gethostbyname(name: str) -> str:
        # `socket.gethostbyname` takes the name with the codec `idna` ("et" format).
        try:
            name.encode("idna")
        except UnicodeError as encode_error:
            observed["lookups"].append(
                [name, ["raised", type(encode_error).__name__, str(encode_error)]]
            )
            raise
        if name in HOSTS:
            observed["lookups"].append([name, HOSTS[name]])
            return HOSTS[name]
        lookup_error = socket.gaierror(-2, "Name or service not known")
        observed["lookups"].append(
            [name, ["raised", type(lookup_error).__name__, str(lookup_error)]]
        )
        raise lookup_error

    def getpwnam(name: str) -> Any:
        if "\x00" in name:
            observed["users"].append([name, ["raised", "ValueError", "embedded null byte"]])
            raise ValueError("embedded null byte")
        if name in USERS:
            observed["users"].append([name, True])
            return _Stub(pw_name=name)
        error = KeyError(f"getpwnam(): name not found: {name!r}")
        observed["users"].append([name, ["raised", "KeyError", str(error)]])
        raise error

    saved_env = {name: os.environ.get(name) for name in ENVIRONMENT_NAMES}
    for name in ENVIRONMENT_NAMES:
        os.environ.pop(name, None)
    os.environ.update(context.get("env", {}))
    saved_config = SettingsBaseModel.config
    config = context.get("config")
    if config is not None:
        path = config["data_output_path"]
        SettingsBaseModel.config = _Stub(
            general=_Stub(data_output_path=None if path is None else Path(path))
        )
    saved_lookup = socket.gethostbyname
    saved_getpwnam = pwd.getpwnam
    socket.gethostbyname = gethostbyname
    pwd.getpwnam = getpwnam
    handler = logger.add(sink, level=0, format="{message}")
    try:
        yield observed
    finally:
        logger.remove(handler)
        socket.gethostbyname = saved_lookup
        pwd.getpwnam = saved_getpwnam
        SettingsBaseModel.config = saved_config
        for name, value in saved_env.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value


def _with_observed(outcome: dict[str, Any], observed: dict[str, list[Any]]) -> dict[str, Any]:
    """Return ``outcome`` with the observations that are not empty."""
    for key, items in observed.items():
        if items:
            outcome[key] = items
    return outcome


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------


def validate(model: str, data: Any, kind: str, context: Any = None) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate`` of the decoded value) or ``json``
    (``model_validate_json`` of the text ``data``). An exception other than
    ``ValidationError`` is recorded as the raise of the call.
    """
    cls = MODELS[model]
    with _runtime(context) as observed:
        try:
            if kind == "python":
                instance = cls.model_validate(decode(data, ENUMS, MODELS))
            else:
                instance = cls.model_validate_json(data)
            outcome: dict[str, Any] = {"ok": instance_outcome(instance, private=False)}
        except ValidationError as error:
            outcome = {"error": error_outcome(error)}
    return _with_observed(outcome, observed)


def assign(model: str, data: Any, field: str, value: Any, context: Any = None) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``.

    The outcome holds the state after the assignment, also after a failed one.
    """
    with _runtime(context) as observed:
        instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
        outcome: dict[str, Any] = {"ok": True}
        try:
            setattr(instance, field, decode(value, ENUMS, MODELS))
        except ValidationError as error:
            outcome = {"error": error_outcome(error)}
        outcome["state"] = instance_outcome(instance, private=False)
    return _with_observed(outcome, observed)


def dump(model: str, data: Any, options: dict[str, Any], context: Any = None) -> dict[str, Any]:
    """Validate ``data``, then return the overridden ``model_dump`` and ``model_dump_json``.

    ``options`` holds the keywords of both (``include`` and ``exclude`` encoded), with
    ``mode`` only for ``model_dump`` and ``indent`` only for ``model_dump_json``.
    """
    with _runtime(context) as observed:
        instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
        keywords = {key: decode(value, ENUMS, MODELS) for key, value in options.items()}
        indent = keywords.pop("indent", None)
        python = attempt(lambda: encode(instance.model_dump(**keywords)))
        keywords.pop("mode", None)
        outcome = {
            "python": python,
            "json": attempt(lambda: instance.model_dump_json(indent=indent, **keywords)),
        }
    return _with_observed(outcome, observed)


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` and its configuration."""
    return describe_class(MODELS[model])


def is_home_assistant_addon_env(env: dict[str, str]) -> bool:
    """Return ``is_home_assistant_addon()`` with the variables ``env`` set."""
    with _runtime({"env": env}):
        return configabc.is_home_assistant_addon()


def runtime_environment_env(env: dict[str, str]) -> str:
    """Return ``runtime_environment()`` with the variables ``env`` set.

    The machine of the recording has no ``/.dockerenv``.
    """
    with _runtime({"env": env}):
        return configabc.runtime_environment()


def ems_default_mode_env(env: dict[str, str]) -> Any:
    """Return ``ems_default_mode()`` with the variables ``env`` set, encoded."""
    with _runtime({"env": env}):
        return encode(emsettings.ems_default_mode())


def logging_levels() -> list[str]:
    """Return ``LOGGING_LEVELS`` of ``core/logabc.py``."""
    from akkudoktoreos.core.logabc import LOGGING_LEVELS

    return list(LOGGING_LEVELS)


def enum_members(name: str) -> list[list[Any]]:
    """Return the names and values of the members of the enum class named ``name``."""
    return [[member.name, member.value] for member in ENUMS[name]]


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

# Values of every JSON type, the strings an environment variable gives, and a few Python
# values beyond JSON.
SCALARS: list[tuple[str, Any]] = [
    ("None", None),
    ("True", True),
    ("False", False),
    ("0", 0),
    ("1", 1),
    ("-1", -1),
    ("59", 59),
    ("60", 60),
    ("2**63", 2**63),
    ("-2**63-1", -(2**63) - 1),
    ("10**400", 10**400),
    ("0.0", 0.0),
    ("-0.0", -0.0),
    ("1.0", 1.0),
    ("0.95", 0.95),
    ("59.999999999999996", 59.999999999999996),
    ("60.0", 60.0),
    ("1e308", 1e308),
    ("nan", math.nan),
    ("inf", math.inf),
    ("-inf", -math.inf),
    ("str empty", ""),
    ("str 1", "1"),
    ("str 0", "0"),
    ("str 1.5", "1.5"),
    ("str true", "true"),
    ("str True", "True"),
    ("str off", "off"),
    ("str ' 5 '", " 5 "),
    ("str null", "null"),
    ("str None", "None"),
    ("str nan", "nan"),
    ("str inf", "inf"),
    ("str 1_000", "1_000"),
    ("str ٣", "٣"),
    ("str abc", "abc"),
    ("list empty", []),
    ("list [1]", [1]),
    ("dict empty", {}),
    ("dict {a: 1}", {"a": 1}),
    ("bytes", b"1"),
    ("tuple", (1,)),
]

JSON_TEXTS = [
    "null",
    "true",
    "0",
    "1",
    "-1",
    "1.5",
    "1e400",
    "NaN",
    "-Infinity",
    "9223372036854775808",
    '""',
    '"1"',
    '" 5 "',
    '"true"',
    '"null"',
    '"abc"',
    "[]",
    "{}",
]


def _field_calls(case: Case, model: str, fields: list[str], context: Any = None) -> None:
    """Record every scalar and JSON text for each field of ``model``."""
    for field in fields:
        for label, value in SCALARS:
            case.call(f"{field} python {label}", model, encode({field: value}), "python", context)
        for text in JSON_TEXTS:
            case.call(f"{field} json {text}", model, '{"%s": %s}' % (field, text), "json", context)


def _validate_case(folder: str, model: str, fields: list[str]) -> Case:
    case = Case(
        f"commonsettings/{folder}/validate",
        validate,
        f"{model}.model_validate and model_validate_json: the defaults, every field with "
        "values of every JSON type, the strings an environment variable gives and Python "
        "values beyond JSON, extra keys and the input types of a model.",
    )
    case.call("defaults", model, {}, "python")
    case.call("defaults json", model, "{}", "json")
    case.call("extra key", model, {"unknown": 1}, "python")
    case.call("not a dict", model, ["list", 1], "python")
    case.call("str input", model, "abc", "python")
    case.call("None input", model, None, "python")
    case.call("json array", model, "[]", "json")
    case.call("json invalid", model, "{", "json")
    _field_calls(case, model, fields)
    return case


def _ems_cases() -> list[Case]:
    model = "EnergyManagementCommonSettings"
    case = _validate_case("ems", model, ["startup_delay", "interval", "mode", "notify_url"])
    addon = {"env": {"HASSIO_TOKEN": "x"}}
    supervisor = {"env": {"SUPERVISOR_TOKEN": ""}}
    case.call("defaults add-on", model, {}, "python", addon)
    case.call("defaults supervisor", model, {}, "python", supervisor)
    case.call("mode given add-on", model, {"mode": "PREDICTION"}, "python", addon)
    case.call(
        "mode member", model, {"mode": ["enum", "EnergyManagementMode", "PREDICTION"]}, "python"
    )
    case.call("mode lower", model, {"mode": "optimization"}, "python")
    for url in [
        "http://a",
        "https://example.com/x",
        "  http://a  ",
        "　https://b　",
        "\t",
        "ftp://a",
        "HTTP://a",
        "http:/a",
        "http://",
        " ",
        "\x85",
    ]:
        case.call(f"notify_url {url!r}", model, {"notify_url": url}, "python")
    case.call(
        "all fields",
        model,
        {"startup_delay": 1.5, "interval": 61, "mode": "OPTIMIZATION", "notify_url": "https://x"},
        "python",
    )
    case.call("startup_delay 1", model, {"startup_delay": 1}, "python")
    case.call(
        "startup_delay 0.9999999999999999", model, {"startup_delay": 0.9999999999999999}, "python"
    )

    assign_case = Case(
        "commonsettings/ems/assign",
        assign,
        "Assignment to each field of EnergyManagementCommonSettings with validation "
        "(validate_assignment of PydanticBaseModel), valid and refused values, and the "
        "computed field.",
    )
    for field, value in [
        ("startup_delay", 2),
        ("startup_delay", 0.5),
        ("interval", "120"),
        ("interval", None),
        ("mode", "PREDICTION"),
        ("mode", "WRONG"),
        ("notify_url", " https://n "),
        ("notify_url", ""),
        ("notify_url", "x"),
        ("modes", ["list"]),
        ("unknown", 1),
    ]:
        assign_case.call(f"{field} {value!r}", model, {}, field, encode(value))
    return [case, assign_case]


def _logging_cases() -> list[Case]:
    model = "LoggingCommonSettings"
    case = _validate_case("logging", model, ["api_level", "console_level", "file_level"])
    for level in [
        "debug",
        "Info",
        "WARNING",
        "none",
        "NONE",
        "nOnE",
        "SUCCESS",
        "error ",
        "critical",
        "trace",
        "ﬁ",
        "straße",
        "",
    ]:
        for field in ("console_level", "file_level", "api_level"):
            case.call(f"{field} level {level!r}", model, {field: level}, "python")
    for path in ["/data/output", "relative/out", "/", "//net", "a//b/./c/", ""]:
        case.call(
            f"file_path config {path!r}",
            model,
            {},
            "python",
            {"config": {"data_output_path": path}},
        )
    case.call("file_path config None", model, {}, "python", {"config": {"data_output_path": None}})

    assign_case = Case(
        "commonsettings/logging/assign",
        assign,
        "Assignment to the levels of LoggingCommonSettings, valid and refused, and to the "
        "computed field.",
    )
    for field, value in [
        ("console_level", "info"),
        ("console_level", "none"),
        ("console_level", "bad"),
        ("file_level", None),
        ("file_level", 1),
        ("api_level", "anything"),
        ("file_path", "/x"),
    ]:
        assign_case.call(f"{field} {value!r}", model, {}, field, encode(value))
    return [case, assign_case]


def _search_cases() -> list[Case]:
    model = "SearchCommonSettings"
    case = _validate_case("search", model, ["time_budget_seconds", "effort"])
    for value in [5e-324, 1e-300, 30.0, 1e308, "30", " 30 ", "1e3"]:
        case.call(f"time_budget_seconds {value!r}", model, {"time_budget_seconds": value}, "python")
    for value in ["LOW", "low", "HIGH", ["enum", "SearchEffort", "HIGH"]]:
        case.call(f"effort {value!r}", model, {"effort": value}, "python")
    assign_case = Case(
        "commonsettings/search/assign",
        assign,
        "Assignment to the fields of SearchCommonSettings.",
    )
    for field, value in [
        ("time_budget_seconds", 10),
        ("time_budget_seconds", 0),
        ("time_budget_seconds", math.inf),
        ("effort", "LOW"),
        ("effort", "NONE"),
    ]:
        assign_case.call(f"{field} {value!r}", model, {}, field, encode(value))
    return [case, assign_case]


def _base_cases() -> list[Case]:
    cases = []
    for folder, model in [("settingsbase", "SettingsBaseModel"), ("utils", "UtilsCommonSettings")]:
        case = Case(
            f"commonsettings/{folder}/validate",
            validate,
            f"{model}: a model without fields, its config and extra keys.",
        )
        case.call("empty", model, {}, "python")
        case.call("extra", model, encode({"a": 1, "b": [1]}), "python")
        case.call("json", model, '{"a": 1}', "json")
        case.call("not a dict", model, 5, "python")
        cases.append(case)
    return cases


DUMP_OPTIONS: list[tuple[str, dict[str, Any]]] = [
    ("plain", {}),
    ("json mode", {"mode": "json"}),
    ("exclude_unset", {"exclude_unset": True}),
    ("exclude_defaults", {"exclude_defaults": True}),
    ("exclude_none", {"exclude_none": True}),
    ("by_alias", {"by_alias": True}),
    ("json exclude_unset", {"mode": "json", "exclude_unset": True}),
    ("no computed", {"include_computed_fields": False}),
    (
        "exclude computed false",
        {"include_computed_fields": False, "exclude_computed_fields": False},
    ),
    ("include", {"include": ["set", "mode", "notify_url", "effort", "console_level"]}),
    ("exclude", {"exclude": ["set", "mode", "file_path", "modes"]}),
    ("indent 2", {"indent": 2}),
]


def _dump_cases() -> list[Case]:
    case = Case(
        "commonsettings/dump",
        dump,
        "The overridden model_dump and model_dump_json of PydanticBaseModel on each model, "
        "with the defaults and with values, by keyword.",
    )
    data: dict[str, list[tuple[str, Any]]] = {
        "SettingsBaseModel": [("empty", {})],
        "UtilsCommonSettings": [("empty", {})],
        "EnergyManagementCommonSettings": [
            ("defaults", {}),
            (
                "values",
                {
                    "startup_delay": 7.25,
                    "interval": 600,
                    "mode": "PREDICTION",
                    "notify_url": "https://n",
                },
            ),
            ("default values given", {"startup_delay": 5, "interval": 300.0, "notify_url": None}),
        ],
        "LoggingCommonSettings": [
            ("defaults", {}),
            ("values", {"console_level": "debug", "file_level": "none", "api_level": "x"}),
        ],
        "SearchCommonSettings": [
            ("defaults", {}),
            ("values", {"time_budget_seconds": 0.1, "effort": "HIGH"}),
        ],
    }
    for model, samples in data.items():
        for sample, values in samples:
            for label, options in DUMP_OPTIONS:
                case.call(f"{model} {sample} {label}", model, values, encode(options))
    case.call(
        "LoggingCommonSettings with path",
        "LoggingCommonSettings",
        {},
        {},
        {"config": {"data_output_path": "/data/out"}},
    )
    case.call(
        "LoggingCommonSettings with path json mode",
        "LoggingCommonSettings",
        {},
        {"mode": "json"},
        {"config": {"data_output_path": "/data/out"}},
    )
    case.call(
        "EnergyManagementCommonSettings add-on default",
        "EnergyManagementCommonSettings",
        {},
        {"exclude_defaults": True},
        {"env": {"HASSIO_TOKEN": "t"}},
    )
    return [case]


def _module_cases() -> list[Case]:
    envs: list[tuple[str, dict[str, str]]] = [
        ("none", {}),
        ("HASSIO_TOKEN", {"HASSIO_TOKEN": "abc"}),
        ("HASSIO_TOKEN empty", {"HASSIO_TOKEN": ""}),
        ("SUPERVISOR_TOKEN", {"SUPERVISOR_TOKEN": "s"}),
        ("both", {"HASSIO_TOKEN": "a", "SUPERVISOR_TOKEN": "b"}),
        ("add-on with version", {"HASSIO_TOKEN": "a", "HOMEASSISTANT_VERSION": "2026.12.1"}),
        ("core", {"HOMEASSISTANT_CONFIG": "/config"}),
        ("core with version", {"HOMEASSISTANT_CONFIG": "", "HOMEASSISTANT_VERSION": ""}),
        ("version only", {"HOMEASSISTANT_VERSION": "1"}),
    ]
    addon = Case(
        "commonsettings/configabc/is_home_assistant_addon_env",
        is_home_assistant_addon_env,
        "is_home_assistant_addon with the variables of a Home Assistant add-on, set or not.",
    )
    runtime = Case(
        "commonsettings/configabc/runtime_environment_env",
        runtime_environment_env,
        "runtime_environment with the variables of an add-on, of Home Assistant Core and "
        "none; Python 3.13.13 on a machine without /.dockerenv.",
    )
    mode = Case(
        "commonsettings/ems/ems_default_mode_env",
        ems_default_mode_env,
        "ems_default_mode in and outside a Home Assistant add-on.",
    )
    for label, env in envs:
        addon.call(label, env)
        runtime.call(label, env)
        mode.call(label, env)
    levels = Case(
        "commonsettings/logging/logging_levels",
        logging_levels,
        "LOGGING_LEVELS of core/logabc.py.",
    )
    levels.call("levels")
    members = Case(
        "commonsettings/enum_members",
        enum_members,
        "The members of the enums of configabc, emsettings and searchsettings.",
    )
    for name in ENUMS:
        members.call(name, name)
    return [addon, runtime, mode, levels, members]


def _describe_case() -> Case:
    case = Case(
        "commonsettings/describe",
        describe,
        "model_fields, model_computed_fields, the config and the validators of each model, "
        "as the Rust declarations state them.",
    )
    for model in MODELS:
        case.call(model, model)
    return case


def record() -> list[Case]:
    """Record the cases of the settings models."""
    return [
        *_base_cases(),
        *_ems_cases(),
        *_logging_cases(),
        *_search_cases(),
        *_dump_cases(),
        *_module_cases(),
        _describe_case(),
    ]
