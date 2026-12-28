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
import ipaddress
import json
import math
import os
import pwd
import random
import socket
import re
import unicodedata
import urllib.parse
from collections.abc import Iterator
from enum import Enum, IntEnum
from pathlib import Path
from typing import Any

from loguru import logger
from pydantic import BaseModel, ValidationError

from akkudoktoreos.config import configabc
from akkudoktoreos.config.configabc import ConfigSaveMode, ConfigScope, SettingsBaseModel
from akkudoktoreos.core import emsettings
from akkudoktoreos.core.emsettings import EnergyManagementCommonSettings, EnergyManagementMode
from akkudoktoreos.core.logsettings import LoggingCommonSettings
from akkudoktoreos.optimization import optimization
from akkudoktoreos.optimization.optimization import OptimizationCommonSettings, TerminalValueMode
from akkudoktoreos.optimization.searchsettings import SearchCommonSettings, SearchEffort
from akkudoktoreos.server import server
from akkudoktoreos.server.dash import dashsettings
from akkudoktoreos.server.dash.dashsettings import EOSdashCommonSettings, EOSdashPlanSettings
from akkudoktoreos.server.server import ServerCommonSettings
from akkudoktoreos.utils.gridinterpolator import GridInterpolatorBackend
from akkudoktoreos.utils.utils import UtilsCommonSettings
from parity.case import Case
from parity.pydanticcodec import attempt, decode, encode, error_outcome, instance_outcome
from parity.targets.pydanticmodels import describe_class


class PortNumber(IntEnum):
    """An ``IntEnum`` of the inputs: ``int()`` and ``float()`` take its members as ints."""

    PORT = 8503
    LOW = 80


class HostText(str, Enum):  # noqa: UP042 - the (str, Enum) mixin is the input under test
    """A ``(str, Enum)`` of the inputs: its ``str`` and ``format`` show ``HostText.BAD``."""

    BAD = "bad host"
    LOCAL = "localhost"
    LEVEL = "notalevel"
    INFO = "info"
    IPV6 = "::1"
    IPV4 = "127.0.0.1"


MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        SettingsBaseModel,
        EnergyManagementCommonSettings,
        LoggingCommonSettings,
        UtilsCommonSettings,
        SearchCommonSettings,
        OptimizationCommonSettings,
        ServerCommonSettings,
        EOSdashPlanSettings,
        EOSdashCommonSettings,
    )
}
ENUMS: dict[str, Any] = {
    cls.__name__: cls
    for cls in (
        ConfigSaveMode,
        ConfigScope,
        EnergyManagementMode,
        SearchEffort,
        TerminalValueMode,
        GridInterpolatorBackend,
        PortNumber,
        HostText,
    )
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
# The answers of the stand-in of `gethostbyname` that encodes with the codec idna
# (context `idna`): numeric names besides the table.
IDNA_HOSTS = {**HOSTS, "127.0.0.1": "127.0.0.1"}
# `socket.gethostbyname` of the machine, before a call replaces it.
SYSTEM_GETHOSTBYNAME = socket.gethostbyname
# The users of the stand-in of `pwd.getpwnam`.
USERS = ("root", "eos")


class _Stub:
    """An object with the given attributes, a stand-in for the configuration and the EMS."""

    def __init__(self, **attributes: Any) -> None:
        for name, value in attributes.items():
            setattr(self, name, value)


def _get_ems(spec: dict[str, Any] | None) -> Any:
    """Return a stand-in of ``get_ems`` of the optimization.

    ``None`` raises as ``get_ems`` of an EMS that does not exist; ``{"solution": None}``
    is an EMS without a solution; ``{"columns": [...]}`` one whose solution has these
    columns; ``{"raises": message}`` one whose ``optimization_solution()`` raises
    ``RuntimeError(message)``.
    """

    def get_ems() -> Any:
        if spec is None:
            raise RuntimeError("EMS not initialized")
        if "raises" in spec:

            def optimization_solution() -> Any:
                raise RuntimeError(spec["raises"])

        elif "columns" in spec:
            frame = _Stub(columns=_Stub(tolist=lambda: list(spec["columns"])))
            solution = _Stub(solution=_Stub(to_dataframe=lambda: frame))

            def optimization_solution() -> Any:
                return solution

        else:

            def optimization_solution() -> Any:
                return None

        return _Stub(optimization_solution=optimization_solution)

    return get_ems


@contextlib.contextmanager
def _runtime(context: dict[str, Any] | None) -> Iterator[dict[str, list[Any]]]:
    """Set what the models read from outside for one call and observe what they do.

    ``context`` holds ``env`` (variables to set), ``config`` (``None`` for no configuration,
    else ``{"data_output_path": text or None}``), ``ems`` (see ``_get_ems``),
    ``documentation`` (what ``documentation_mode()`` returns) and ``ignored`` (the paths
    ``_ignored_search_settings`` of the optimization holds at the start). Yields the
    observations: ``logs`` (level and message of every loguru record), ``lookups`` (each
    name given to ``gethostbyname`` and its answer), ``users`` (each name given to
    ``getpwnam`` and its answer) and ``ignored`` (``_ignored_search_settings`` at the end,
    sorted).
    """
    context = context or {}
    observed: dict[str, list[Any]] = {"logs": [], "lookups": [], "users": [], "ignored": []}

    def sink(message: Any) -> None:
        record = message.record
        observed["logs"].append([record["level"].name, record["message"]])

    def gethostbyname(given: str) -> str:
        # The text of a str subclass (a member of a str enum), as the codec reads it.
        name = str.__str__(given)
        # `socket.gethostbyname` takes the name with the codec `idna` ("et" format). The
        # stand-in encodes ASCII names only and answers others as unknown: the port refuses
        # non-ASCII names at the system lookup (see `idna_encode_ascii`). With the context
        # `idna` it encodes every name with the codec and looks the result up in
        # `IDNA_HOSTS`, as the lookup of a port of the codec would.
        if context.get("idna"):
            try:
                encoded = name.encode("idna").decode("ascii")
            except UnicodeError as encode_error:
                observed["lookups"].append(
                    [name, ["raised", type(encode_error).__name__, str(encode_error)]]
                )
                raise
            if encoded in IDNA_HOSTS:
                observed["lookups"].append([name, IDNA_HOSTS[encoded]])
                return IDNA_HOSTS[encoded]
            unknown = socket.gaierror(-2, "Name or service not known")
            observed["lookups"].append([name, ["raised", type(unknown).__name__, str(unknown)]])
            raise unknown
        if not name.isascii():
            unknown = socket.gaierror(-2, "Name or service not known")
            observed["lookups"].append([name, ["raised", type(unknown).__name__, str(unknown)]])
            raise unknown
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

    def getpwnam(given: str) -> Any:
        name = str.__str__(given)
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
    saved_documentation_mode = optimization.documentation_mode
    saved_get_ems = optimization.get_ems
    documentation = bool(context.get("documentation", False))
    optimization.documentation_mode = lambda: documentation
    optimization.get_ems = _get_ems(context.get("ems"))
    optimization._ignored_search_settings.clear()
    optimization._ignored_search_settings.update(context.get("ignored", []))
    optimization._unknown_penalties.clear()
    handler = logger.add(sink, level=0, format="{message}")
    try:
        yield observed
    finally:
        logger.remove(handler)
        observed["ignored"] = sorted(optimization._ignored_search_settings)
        optimization._ignored_search_settings.clear()
        optimization.documentation_mode = saved_documentation_mode
        optimization.get_ems = saved_get_ems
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
    ``ValidationError`` is ``raised`` (class and message), with the observations.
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
        except Exception as error:
            outcome = {"raised": [type(error).__name__, str(error)]}
    return _with_observed(outcome, observed)


def assign(model: str, data: Any, field: str, value: Any, context: Any = None) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``.

    The outcome holds the state after the assignment, also after a failed one. An
    exception other than ``ValidationError`` is ``raised`` (class and message), with the
    state and the observations.
    """
    with _runtime(context) as observed:
        instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
        outcome: dict[str, Any] = {"ok": True}
        try:
            setattr(instance, field, decode(value, ENUMS, MODELS))
        except ValidationError as error:
            outcome = {"error": error_outcome(error)}
        except Exception as error:
            outcome = {"raised": [type(error).__name__, str(error)]}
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


def runtime_environment_env(env: dict[str, str], docker: bool | None = None) -> str:
    """Return ``runtime_environment()`` with the variables ``env`` set.

    ``docker`` is the answer of ``os.path.exists("/.dockerenv")``; ``None`` asks the
    machine of the recording, which has no ``/.dockerenv``.
    """
    exists = os.path.exists
    if docker is not None:
        os.path.exists = lambda path: docker if path == "/.dockerenv" else exists(path)
    try:
        with _runtime({"env": env}):
            return configabc.runtime_environment()
    finally:
        os.path.exists = exists


def ems_default_mode_env(env: dict[str, str]) -> Any:
    """Return ``ems_default_mode()`` with the variables ``env`` set, encoded."""
    with _runtime({"env": env}):
        return encode(emsettings.ems_default_mode())


def logging_levels() -> list[str]:
    """Return ``LOGGING_LEVELS`` of ``core/logabc.py``."""
    from akkudoktoreos.core.logabc import LOGGING_LEVELS

    return list(LOGGING_LEVELS)


def validate_level_observed(value: Any) -> dict[str, Any]:
    """Return ``LoggingCommonSettings.validate_level(value)`` or its exception."""
    return _observed_call(
        lambda: LoggingCommonSettings.validate_level(decode(value, ENUMS, MODELS)), None
    )


def enum_members(name: str) -> list[list[Any]]:
    """Return the names and values of the members of the enum class named ``name``."""
    return [[member.name, member.value] for member in ENUMS[name]]


def _observed_call(call: Any, context: Any) -> dict[str, Any]:
    """Run ``call`` in the runtime of ``context``; return its result or exception encoded.

    A ``ValidationError`` is ``error``, another exception ``raised`` (class and message),
    with the observations.
    """
    with _runtime(context) as observed:
        try:
            outcome: dict[str, Any] = {"ok": encode(call())}
        except ValidationError as error:
            outcome = {"error": error_outcome(error)}
        except Exception as error:
            outcome = {"raised": [type(error).__name__, str(error)]}
    return _with_observed(outcome, observed)


def normalize_optimization_settings_observed(
    value: Any, migration: bool, context: Any = None
) -> dict[str, Any]:
    """Return ``normalize_optimization_settings(value, migration)`` with logs and the set."""
    return _observed_call(
        lambda: optimization.normalize_optimization_settings(
            decode(value, ENUMS, MODELS), migration=migration
        ),
        context,
    )


def client_optimization_settings_observed(value: Any, context: Any = None) -> dict[str, Any]:
    """Return ``client_optimization_settings(value)`` with logs and the set."""
    return _observed_call(
        lambda: optimization.client_optimization_settings(decode(value, ENUMS, MODELS)), context
    )


def former_planning_values_observed(section: str, former: Any) -> dict[str, Any]:
    """Return ``former_planning_values(section, former)`` or its exception."""
    return _observed_call(
        lambda: optimization.former_planning_values(section, decode(former, ENUMS, MODELS)),
        None,
    )


def ignore_former_search_setting_observed(
    path: str, value: Any, context: Any = None
) -> dict[str, Any]:
    """Return ``ignore_former_search_setting(path, value)`` with logs and the set."""
    return _observed_call(
        lambda: optimization.ignore_former_search_setting(path, decode(value, ENUMS, MODELS)),
        context,
    )


def optimization_constants() -> dict[str, Any]:
    """Return the module constants of the optimization settings."""
    return {
        "FORMER_PLANNING_FIELDS": list(optimization.FORMER_PLANNING_FIELDS),
        "GENETIC0_MEASUREMENT_MAX_AGE_SECONDS": optimization.GENETIC0_MEASUREMENT_MAX_AGE_SECONDS,
        "FORMER_SEARCH_SETTINGS": list(optimization.FORMER_SEARCH_SETTINGS),
    }


def validate_ip_or_hostname_observed(value: str, context: Any = None) -> dict[str, Any]:
    """Return ``validate_ip_or_hostname(value)`` or its exception, with the lookups."""
    return _observed_call(lambda: server.validate_ip_or_hostname(value), context)


def system_gethostbyname(name: str) -> dict[str, Any]:
    """Return ``socket.gethostbyname(name)`` of the machine or its exception.

    The names are ones the resolver is not asked for: the codec idna, a NUL, the empty
    name, ``<broadcast>`` and numeric addresses.
    """
    try:
        return {"ok": SYSTEM_GETHOSTBYNAME(name)}
    except Exception as error:
        return {"raised": [type(error).__name__, str(error)]}


def ip_address_version(text: str) -> int:
    """Return the version of ``ipaddress.ip_address(text)``."""
    return ipaddress.ip_address(text).version


def urlsplit_parts(url: str) -> dict[str, Any]:
    """Return the parts of ``urlsplit(url)`` and the properties of its result.

    ``port`` is the outcome of the property, which may raise.
    """
    parts = urllib.parse.urlsplit(url)
    return {
        "scheme": parts.scheme,
        "netloc": parts.netloc,
        "path": parts.path,
        "query": parts.query,
        "fragment": parts.fragment,
        "username": parts.username,
        "password": parts.password,
        "hostname": parts.hostname,
        "port": attempt(lambda: parts.port),
    }


def idna_encode_ascii(name: str) -> str:
    """Return ``name.encode("idna")`` of an ASCII name as text."""
    return name.encode("idna").decode("ascii")


def netloc_nfkc_delimiters() -> list[int]:
    """Return the code points other than ``/?#@:`` whose NFKC form holds one of them."""
    return [
        code
        for code in range(0x110000)
        if not 0xD800 <= code < 0xE000
        and chr(code) not in "/?#@:"
        and any(c in unicodedata.normalize("NFKC", chr(code)) for c in "/?#@:")
    ]


def hostname_characters() -> list[list[int]]:
    r"""Return the ranges of the code points ``[A-Z\d-]`` with ``re.IGNORECASE`` matches.

    The character class of the host name pattern of ``validate_ip_or_hostname``; each range
    is ``[first, last]``.
    """
    pattern = re.compile(r"[A-Z\d-]", re.IGNORECASE)
    ranges: list[list[int]] = []
    for code in range(0x110000):
        if 0xD800 <= code < 0xE000 or not pattern.fullmatch(chr(code)):
            continue
        if ranges and ranges[-1][1] == code - 1:
            ranges[-1][1] = code
        else:
            ranges.append([code, code])
    return ranges


def server_defaults() -> list[Any]:
    """Return ``get_default_host()`` and ``get_default_port()``."""
    return [server.get_default_host(), server.get_default_port()]


def model_docs() -> dict[str, Any]:
    """Return ``__doc__`` of each model class, as Python 3.13 stores it."""
    return {name: cls.__doc__ for name, cls in MODELS.items()}


def dash_constants() -> list[Any]:
    """Return the constants of ``server/dash/dashsettings.py``."""
    return [
        dashsettings.EOSDASH_MODE_KEY_PREFIX,
        dashsettings.EOSDASH_ALIAS_MAX_LEN,
        dashsettings.EOSDASH_LINE_WIDTH_MAX,
    ]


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
    direct = Case(
        "commonsettings/logging/validate_level_observed",
        validate_level_observed,
        "LoggingCommonSettings.validate_level called directly: values field validation "
        "never hands over (members of a str mixin, a bool, an int past 4300 digits).",
    )
    for value in [
        None,
        "info",
        "nOnE",
        "notalevel",
        HostText.LEVEL,
        HostText.INFO,
        SearchEffort.LOW,
        True,
        5,
        1.5,
        [1],
        b"info",
    ]:
        direct.call(repr(value), encode(value))
    # `repr` of the int raises: its `format` in the message does too.
    direct.call("10**4300", encode(10**4300))
    return [case, assign_case, direct]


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
        assign_case = Case(
            f"commonsettings/{folder}/assign",
            assign,
            f"Assignment to {model}: a model without fields refuses unknown names.",
        )
        for field, value in [("a", 1), ("b", None)]:
            assign_case.call(f"{field} {value!r}", model, {}, field, encode(value))
        cases.append(assign_case)
    # The class variable `config` of SettingsBaseModel: Python refuses its assignment on an
    # instance with AttributeError.
    classvar = Case(
        "commonsettings/configabc/assign_classvar",
        assign,
        "Assignment of the class variable config on an instance of each model.",
    )
    for model in MODELS:
        for value in (None, 1):
            classvar.call(f"{model} config {value!r}", model, {}, "config", value)
    cases.append(classvar)
    return cases


OPTIMIZATION_FIELDS = [
    "interval_sec",
    "horizon_hours",
    "measurement_max_age_seconds",
    "tail_horizon_hours",
    "terminal_value_mode",
    "terminal_value_euro_per_kwh",
    "terminal_value_window_hours",
    "penalties",
    "search",
    "self_consumption_interpolator",
]

SEARCH_INSTANCE = SearchCommonSettings(effort=SearchEffort.LOW)

# Inputs of normalize_optimization_settings and of the model validator: former sections,
# their search settings and the keys of 0.4.0rc3 and before, with values of every kind.
LEGACY_INPUTS: list[tuple[str, Any]] = [
    ("empty", {}),
    ("current keys", {"interval_sec": 900, "horizon_hours": 12, "penalties": {"a": 1}}),
    ("algorithm GENETIC", {"algorithm": "GENETIC"}),
    ("algorithm OHMRAKEL42", {"algorithm": "OHMRAKEL42"}),
    ("algorithm None", {"algorithm": None}),
    ("algorithm lower", {"algorithm": "genetic"}),
    ("algorithm 1", {"algorithm": 1}),
    ("algorithm GENETIC0", {"algorithm": "GENETIC0"}),
    (
        "algorithm GENETIC0 with values",
        {
            "algorithm": "GENETIC0",
            "genetic0": {
                "penalties": '{"ev_soc_miss": 3}',
                "horizon_hours": 5,
                "individuals": 300,
                "interval_sec": 900,
                "tail_horizon_hours": 0,
            },
            "genetic": {"horizon_hours": 7},
        },
    ),
    (
        "algorithm GENETIC0 user values",
        {"algorithm": "GENETIC0", "interval_sec": 900, "measurement_max_age_seconds": 60},
    ),
    (
        "genetic planning",
        {
            "genetic": {
                "interval_sec": 900,
                "horizon_hours": 12,
                "tail_horizon_hours": 6,
                "measurement_max_age_seconds": 30,
                "terminal_value_mode": "FIXED",
                "terminal_value_euro_per_kwh": 0.1,
                "terminal_value_window_hours": 6,
                "penalties": {"ev_soc_miss": 1},
                "unknown": 1,
            }
        },
    ),
    ("genetic beside current", {"horizon_hours": 30, "genetic": {"horizon_hours": 12}}),
    ("genetic penalties text", {"genetic": {"penalties": '{"a": 2.5}'}}),
    ("genetic penalties text str", {"genetic": {"penalties": '"abc"'}}),
    ("genetic penalties not json", {"genetic": {"penalties": "[1"}}),
    ("genetic penalties empty text", {"genetic": {"penalties": ""}}),
    ("genetic penalties number", {"genetic": {"penalties": 5}}),
    ("genetic0 penalties without algorithm", {"genetic0": {"penalties": {"a": 1}}}),
    (
        "genetic search settings",
        {
            "genetic": {
                "individuals": 300,
                "generations": 400,
                "seed": 0,
                "fitness_cache_max_entries": 0,
                "workers": 2,
                "pin_workers": False,
            }
        },
    ),
    ("genetic individuals 9", {"genetic": {"individuals": 9}}),
    ("genetic individuals None", {"genetic": {"individuals": None}}),
    ("genetic individuals text", {"genetic": {"individuals": " 12 "}}),
    ("genetic individuals 10.0", {"genetic": {"individuals": 10.0}}),
    ("genetic individuals 10.5", {"genetic": {"individuals": 10.5}}),
    ("genetic seed -1", {"genetic": {"seed": -1}}),
    ("genetic seed True", {"genetic": {"seed": True}}),
    ("genetic workers 0", {"genetic": {"workers": "0"}}),
    ("genetic pin_workers yes", {"genetic": {"pin_workers": "yes"}}),
    ("genetic pin_workers None", {"genetic": {"pin_workers": None}}),
    ("genetic pin_workers 2", {"genetic": {"pin_workers": 2}}),
    ("genetic0 individuals 3", {"genetic0": {"individuals": 3}}),
    ("genetic0 workers", {"genetic0": {"workers": 0}}),
    ("genetic str", {"genetic": "abc"}),
    ("genetic str with name", {"genetic": "my penalties"}),
    ("genetic list", {"genetic": ["x"]}),
    ("genetic list with name", {"genetic": ["penalties"]}),
    ("genetic tuple with name", {"genetic": ("interval_sec",)}),
    ("genetic set with name", {"genetic": {"penalties"}}),
    ("genetic frozenset with name", {"genetic": frozenset({"penalties"})}),
    ("genetic set", {"genetic": {"x"}}),
    ("genetic int", {"genetic": 5}),
    ("genetic float", {"genetic": 0.5}),
    ("genetic True", {"genetic": True}),
    ("genetic bytes", {"genetic": b"x"}),
    ("genetic model", {"genetic": SEARCH_INSTANCE}),
    ("genetic enum", {"genetic": SearchEffort.NORMAL}),
    ("genetic 0", {"genetic": 0}),
    ("genetic empty str", {"genetic": ""}),
    ("genetic None", {"genetic": None}),
    ("genetic0 str with name", {"algorithm": "GENETIC0", "genetic0": "penalties"}),
    ("genetic0 not used str", {"genetic0": "penalties"}),
    ("hours", {"hours": 12}),
    ("hours with genetic", {"hours": 12, "genetic": {"x": 1}}),
    ("hours with empty genetic0", {"hours": 12, "genetic0": {}}),
    ("hours with algorithm", {"hours": 12, "algorithm": "GENETIC"}),
    ("hours and horizon_hours", {"hours": 12, "horizon_hours": 6}),
    ("interval", {"interval": 900}),
    ("interval and interval_sec", {"interval": 900, "interval_sec": 3600}),
    ("interval classic", {"interval": 900, "hours": 3}),
    ("penalty", {"penalty": 5}),
    ("penalty and penalties", {"penalty": 5, "penalties": {"a": 1}}),
    ("penalty str", {"penalty": " 1_0 "}),
    ("penalty str bad", {"penalty": "abc"}),
    ("penalty str nan", {"penalty": "nan"}),
    ("penalty str 1e400", {"penalty": "1e400"}),
    ("penalty True", {"penalty": True}),
    ("penalty float", {"penalty": 2.5}),
    ("penalty None", {"penalty": None}),
    ("penalty list", {"penalty": [1]}),
    ("penalty dict", {"penalty": {}}),
    ("penalty huge", {"penalty": 10**400}),
    ("penalty 2**63", {"penalty": 2**63 + 1}),
    ("penalty enum", {"penalty": SearchEffort.LOW}),
    ("penalty model", {"penalty": SEARCH_INSTANCE}),
    ("key order", {"z": 1, "penalty": 2, "interval": 900, "a": 3, "hours": 1}),
    ("int key", {1: 2}),
    (
        "every former key",
        {
            "algorithm": "GENETIC",
            "genetic": {"individuals": 300, "penalties": {"x": 1}},
            "genetic0": {"seed": 5},
            "interval": 900,
            "hours": 5,
            "penalty": 2,
        },
    ),
    ("penalty int enum", {"penalty": PortNumber.PORT}),
    *(
        (f"penalty bytes {value!r}", {"penalty": value})
        for value in [
            b"3.25",
            b"x",
            b"\x00",
            b"",
            b" \t3.25\n\x0b\x0c\r",
            b"\x1c3.25",
            b"3.25\x00",
            b"1_0.2_5e1_0",
            b"1__0",
            b"_1",
            b"1_",
            b"-iNfInItY",
            b"+inf",
            b"nan",
            b"-NaN",
            b"1e400",
            b"0x10",
            b"\xd9\xa3",
            b"\xc2\xa03.25",
            b"3.25\xff",
            b"\x7f",
        ]
    ),
]


# The lower bound of each former search setting that is an int (`ge`); `pin_workers` is
# a bool.
LEGACY_BOUNDS = {
    "genetic/individuals": 10,
    "genetic/generations": 10,
    "genetic/seed": 0,
    "genetic/fitness_cache_max_entries": 0,
    "genetic/workers": 1,
    "genetic0/individuals": 10,
    "genetic0/generations": 10,
    "genetic0/seed": 0,
}


def _legacy_bound_inputs() -> list[tuple[str, Any]]:
    """Return every former search setting at and below its bound, with each algorithm.

    The paths are checked against ``FORMER_SEARCH_SETTINGS``, so that a new one fails here.
    """
    paths = set(optimization.FORMER_SEARCH_SETTINGS) - {"algorithm"}
    if paths != set(LEGACY_BOUNDS) | {"genetic/pin_workers"}:
        raise ValueError(f"LEGACY_BOUNDS misses paths of {sorted(paths)}")
    values: list[tuple[str, Any]] = [
        (path, value) for path, bound in LEGACY_BOUNDS.items() for value in (bound, bound - 1)
    ]
    values += [("genetic/pin_workers", True), ("genetic/pin_workers", "maybe")]
    inputs = []
    for path, value in values:
        section, name = path.split("/")
        for algorithm in (None, "GENETIC", "GENETIC0", "OHMRAKEL42"):
            data: dict[str, Any] = {section: {name: value}}
            if algorithm is not None:
                data["algorithm"] = algorithm
            inputs.append((f"bound {path} {value!r} algorithm {algorithm}", data))
    return inputs


LEGACY_INPUTS += _legacy_bound_inputs()


def _optimization_cases() -> list[Case]:
    model = "OptimizationCommonSettings"
    case = _validate_case("optimization", model, OPTIMIZATION_FIELDS)
    for label, value in LEGACY_INPUTS:
        case.call(f"legacy {label}", model, encode(value), "python")
    case.call(
        "legacy ignored before",
        model,
        {"algorithm": "GENETIC"},
        "python",
        {"ignored": ["algorithm"]},
    )
    # Former penalties as JSON text that Python's json reads and the reader of eos-coremodel
    # does not (a lone surrogate escape, 9500 nested lists), behind penalties given now.
    limits = Case(
        "commonsettings/optimization/validate_json_limits",
        validate,
        "OptimizationCommonSettings with former penalties as JSON text beyond the reader "
        "of eos-coremodel (pyjson), as Python values and as JSON text.",
    )
    for label, text in [
        ("lone surrogate", '{"a":"\\ud800"}'),
        ("nested 9500", "[" * 9500 + "0" + "]" * 9500),
    ]:
        for section in ("genetic", "genetic0"):
            data = {"penalties": {"k": 5}, "algorithm": section.upper()}
            data[section] = {"penalties": text}
            limits.call(f"{section} {label}", model, data, "python")
            limits.call(f"{section} {label} json", model, json.dumps(data), "json")
    case.call(
        "legacy json",
        model,
        '{"algorithm": "GENETIC0", "genetic0": {"penalties": "{\\"a\\": 1}"}, "hours": 3}',
        "json",
    )
    for value in [{"a": 1}, {"a": "1"}, {"a": 1.5}, {"a": True}, {"a": None}, {"a": [1]}]:
        case.call(f"penalties {value!r}", model, encode({"penalties": value}), "python")
    for price in PENALTY_PRICES:
        case.call(
            f"penalty {price!r}", model, encode({"penalties": {"ev_soc_miss": price}}), "python"
        )
    unknown = {
        "penalties": {"former": -1, "ev_soc_miss": "5", "older": "x", "battery_reserve_miss": 0}
    }
    case.call("penalties unknown names", model, encode(unknown), "python")
    case.call("penalties int key", model, encode({"penalties": {1: 1}}), "python")
    case.call("penalties json", model, '{"penalties": {"a": 1, "b": 1.0, "c": "x"}}', "json")
    for value in [{"effort": "LOW"}, {"time_budget_seconds": 0}, SEARCH_INSTANCE]:
        case.call(f"search {value!r}", model, encode({"search": value}), "python")
    for hours in [0, 1, 7, 2**53 + 1, 2**63, 10**300, 10**305]:
        for interval in [900, 3600]:
            case.call(
                f"horizon {hours} {interval}",
                model,
                encode({"horizon_hours": hours, "interval_sec": interval}),
                "python",
            )
    for label, context in [
        ("documentation", {"documentation": True, "ems": {"columns": ["b"]}}),
        ("no solution", {"ems": {"solution": None}}),
        ("columns", {"ems": {"columns": ["b", "a", "b", "é", "Z", "a1"]}}),
        ("no columns", {"ems": {"columns": []}}),
    ]:
        case.call(f"keys {label}", model, {}, "python", context)

    assign_case = Case(
        "commonsettings/optimization/assign",
        assign,
        "Assignment to the fields of OptimizationCommonSettings, with the legacy model "
        "validator on assignment, and to the computed fields.",
    )
    for field, value in [
        ("interval_sec", 900),
        ("interval_sec", "900"),
        ("interval_sec", 901),
        ("horizon_hours", -1),
        ("horizon_hours", 48),
        ("penalties", {"x": 1}),
        ("search", {"effort": "HIGH"}),
        ("terminal_value_mode", "fixed"),
        ("terminal_value_mode", "FIXED"),
        ("self_consumption_interpolator", "numpy"),
        ("horizon", 5),
        ("keys", []),
        ("hours", 5),
        ("interval", 900),
        ("algorithm", "GENETIC"),
        ("genetic", {"individuals": 300}),
    ]:
        assign_case.call(f"{field} {value!r}", model, {}, field, encode(value))

    normalize = Case(
        "commonsettings/optimization/normalize_optimization_settings_observed",
        normalize_optimization_settings_observed,
        "normalize_optimization_settings with and without migration: former sections, "
        "their search settings and keys of every kind, with the warnings and the set of "
        "ignored settings.",
    )
    for value in [None, 5, "abc", [1], SEARCH_INSTANCE]:
        normalize.call(f"not a dict {value!r}", encode(value), True)
    for label, value in LEGACY_INPUTS:
        for migration in (True, False):
            normalize.call(f"{label} migration {migration}", encode(value), migration)
    normalize.call(
        "ignored before",
        {"algorithm": "GENETIC", "genetic": {"seed": 1}},
        True,
        {"ignored": ["genetic/seed"]},
    )
    client = Case(
        "commonsettings/optimization/client_optimization_settings_observed",
        client_optimization_settings_observed,
        "client_optimization_settings: normalize_optimization_settings without migration.",
    )
    for label, value in LEGACY_INPUTS[:12]:
        client.call(label, encode(value))
    former = Case(
        "commonsettings/optimization/former_planning_values_observed",
        former_planning_values_observed,
        "former_planning_values of a former section, of either name and another.",
    )
    full = {
        "interval_sec": 900,
        "horizon_hours": 5,
        "penalties": '{"x": 1}',
        "individuals": 3,
        "measurement_max_age_seconds": 1,
    }
    for section in ["genetic", "genetic0", "other"]:
        former.call(f"{section} full", section, full)
        former.call(f"{section} empty", section, {})
        former.call(f"{section} penalties bad", section, {"penalties": "x"})
        former.call(f"{section} str", section, "horizon_hours")
    ignore = Case(
        "commonsettings/optimization/ignore_former_search_setting_observed",
        ignore_former_search_setting_observed,
        "ignore_former_search_setting: the check of the value, the warning once per path "
        "and an unknown path.",
    )
    for path, value in [
        ("algorithm", "GENETIC"),
        ("algorithm", "OHMRAKEL42"),
        ("algorithm", None),
        ("algorithm", "x"),
        ("genetic/seed", 0),
        ("genetic/seed", None),
        ("genetic/seed", -1),
        ("genetic/pin_workers", "OHMRAKEL42"),
        ("genetic/pin_workers", True),
        ("genetic0/workers", 1),
        ("unknown", 1),
        ("", None),
    ]:
        ignore.call(f"{path} {value!r}", path, encode(value))
    ignore.call("known path", "genetic/seed", 1, {"ignored": ["genetic/seed"]})
    ignore.call("other path known", "genetic/seed", 1, {"ignored": ["genetic0/seed"]})
    paths = Case(
        "commonsettings/optimization/planning_setting_path",
        optimization.planning_setting_path,
        "planning_setting_path: paths of the former sections, of the settings that still "
        "plan and of others.",
    )
    for path in [
        "optimization/genetic/interval_sec",
        "/optimization/genetic/horizon_hours/",
        "//optimization/genetic/penalties/ev_soc_miss//",
        "optimization/genetic/individuals",
        "optimization/genetic0/penalties",
        "optimization/genetic0/penalties/x",
        "optimization/genetic0/horizon_hours",
        "optimization/genetic",
        "optimization/genetic/",
        "optimization//genetic/interval_sec",
        "Optimization/genetic/interval_sec",
        " optimization/genetic/interval_sec",
        "optimization/genetic/interval_sec ",
        "devices/genetic/interval_sec",
        "optimization/search/effort",
        "",
        "/",
        "///",
    ]:
        paths.call(repr(path), path)
    constants = Case(
        "commonsettings/optimization/optimization_constants",
        optimization_constants,
        "FORMER_PLANNING_FIELDS, GENETIC0_MEASUREMENT_MAX_AGE_SECONDS and the paths of "
        "FORMER_SEARCH_SETTINGS.",
    )
    constants.call("constants")
    return [case, limits, assign_case, normalize, client, former, ignore, paths, constants]


SERVER_FIELDS = [
    "host",
    "port",
    "verbose",
    "startup_eosdash",
    "eosdash_host",
    "eosdash_port",
    "eosdash_public_url",
    "eosdash_supervise_interval_sec",
    "run_as_user",
    "mdns_enabled",
    "mdns_host",
    "reload",
]

# Prices of a known penalty: finite, at least 0, and a number where it is text.
PENALTY_PRICES = [
    0,
    -0.0,
    -1,
    -1e-300,
    1e308,
    math.inf,
    math.nan,
    2**1023,
    "3",
    " 2.5 ",
    "-1",
    "inf",
    "nan",
    "abc",
    "",
]

# Addresses to announce: reachable ones, the refused kinds, and forms `str()` changes.
MDNS_HOSTS = [
    None,
    "198.51.100.10",
    "2001:DB8:0:0:1:0:0:1",
    "2001:db8:0:1:1:1:1:1",
    "::ffff:198.51.100.10",
    "::ffff:127.0.0.1",
    "::198.51.100.10",
    "2001:db8::1%eth0",
    "fe80::1%eth0",
    "febf::1",
    "fec0::1",
    "ff02::1",
    "::",
    "::1",
    "0.0.0.0",  # noqa: S104 - an address to check
    "127.1.2.3",
    "169.254.1.1",
    "224.0.0.251",
    "239.255.255.255",
    "240.0.0.1",
    "255.255.255.255",
    "010.0.0.1",
    "eos.local",
    "",
    5,
]

# Host names for validate_ip_or_hostname: addresses, names the stand-in of gethostbyname
# knows and does not know, and the limits of the pattern.
HOST_NAMES = [
    "127.0.0.1",
    "::1",
    "fe80::1%eth0",
    "1.2.3.4/32",
    "localhost",
    "LOCALHOST",
    "eos.local",
    "EOS.LOCAL.",
    "a" * 63,
    "a" * 64,
    ".".join(["a" * 63] * 3) + "." + "a" * 61,
    ".".join(["a" * 63] * 3) + "." + "a" * 62,
    ".".join(["a" * 63] * 3) + "." + "a" * 61 + ".",
    "a." * 127,
    "-a",
    "a-",
    "a--b",
    "a.-b",
    "a-.b",
    "a_b",
    "a..b",
    ".a",
    "a.",
    "a..",
    ".",
    "",
    " a",
    "a\n",
    "a\nb",
    "١٢٣",
    "İ",
    "ı",
    "ſ",
    "K",
    "é",
    "1.2.3",
    "300.1.1.1",
    "192.0.2.300",
    "a.1.",
    "a.1b",
    "a.٣",
    "a b",
    "xn--bcher-kva",
]

PUBLIC_URLS = [
    "https://energy.example.com/dashboard",
    "http://a",
    "http://a/",
    "http://a///",
    "https://A.Example.COM/Path/",
    "https://a:8080/x/",
    "http://a:0",
    "http://a:00080",
    "http://a:65535",
    "http://a:65536",
    "http://a:99999999999999999999",
    "http://a:-1",
    "http://a:x",
    "http://a:",
    "http://a:٣",
    "http://a:¹",
    "http://a:8080:90",
    "ftp://a",
    "HTTP://a",
    "Https://a",
    "http:/a",
    "http:a",
    "http://",
    "http:///x",
    "http://@a",
    "http://u@a",
    "http://u:p@a",
    "http://:@a",
    "http://a?x",
    "http://a?",
    "http://a#f",
    "http://a#",
    "http://a\\b",
    "http://a b",
    "http://a\tb",
    " http://a",
    "http://a\x00",
    "http://\u00a0a",
    "http://a\u2028",
    "http://[::1]",
    "http://[::1]:8080/",
    "http://[1.2.3.4]",
    "http://[v1.x]",
    "http://[v1.]",
    "http://[vz.x]",
    "http://[V1.x]",
    "http://[::1",
    "http://::1]",
    "http://a[::1]",
    "http://[::1]x",
    "http://[::1]:x",
    "http://[]",
    "http://[",
    "http://[fe80::1%eth0]",
    "http://[fe80::1%]",
    "http://[::ffff:1.2.3.4]",
    "http://u@[::1]:1",
    "http://℀",
    "http://ａ.com",
    "http://a／b",
    "http://a＠b",
    "https://例え.jp",
    "http://a.b..c",
    "1http://a",
    "h_t://a",
    "",
    "/",
    "http://a%2F",
]

# Ports at Python's limit of 4300 digits for `int()`, which `SplitResult.port` applies
# before its range check: zeros and nines, 4300 and 4301 digits.
LONG_PORT_URLS = [
    "http://a:" + digits
    for digits in [
        "0" * 4300,
        "0" * 4301,
        "0" * 4299 + "1",
        "0" * 4300 + "1",
        "9" * 4300,
        "9" * 4301,
    ]
]
PUBLIC_URLS += LONG_PORT_URLS

URL_PARTS = PUBLIC_URLS + [
    "http:",
    "mailto:x",
    "//a",
    ":a",
    "a:b:c",
    "\x00http://a",
    "\x1f http://a",
    "ht\ttp://a",
    "\nhttp://a",
    "http://a/b?c#d",
    "http://a#b?c",
    "http://a?b#c?d",
    "http://u:p:q@h:1",
    "http://a@b@c:2",
    "http://[::1]@a",
    "http://h:1/p;x?q",
    "HTTP+S.x-y://h",
    "http://H%ZONE",
    "http://[FE80::1%ZoNe]",
    "http://İ",
    "http://ẞ",
    "http://a\r\n/b",
    "http://a/\x85",
]

IP_TEXTS = [
    "1.2.3.4",
    "0.0.0.0",  # noqa: S104 - a text to parse, nothing binds
    "255.255.255.255",
    "256.0.0.1",
    "01.2.3.4",
    "0.0.0.00",
    "1.2.3",
    "1.2.3.4.5",
    "1.2.3.",
    "1..3.4",
    "١.٢.٣.٤",
    "1.2.3.4/32",
    "1234.1.1.1",
    " 1.2.3.4",
    "1.2.3.4 ",
    "+1.2.3.4",
    "",
    "::",
    "::1",
    "1::",
    ":1",
    "1:",
    ":::",
    "1::2::3",
    "1:2:3:4:5:6:7:8",
    "1:2:3:4:5:6:7:8:9",
    "1:2:3:4:5:6:7:8:9:10:11",
    "1:2:3:4:5:6:7::",
    "::1:2:3:4:5:6:7",
    "1:2:3:4:5:6:7:8::",
    "::1:2:3:4:5:6:7:8",
    "1::2:3:4:5:6:7",
    "1::2:3:4:5:6:7:8",
    "1:2:3:4:5:6:7",
    ":1:2:3:4:5:6:7:8",
    "1:2:3:4:5:6:7:8:",
    "::ffff:1.2.3.4",
    "::1.2.3.4",
    "1.2.3.4::",
    "::ffff:1.2.3",
    "::ffff:01.2.3.4",
    "1:2:3:4:5:6:1.2.3.4",
    "1:2:3:4:5:6:7:1.2.3.4",
    "::1:2:3:4:5:6:1.2.3.4",
    "fe80::1%eth0",
    "fe80::1%",
    "fe80::1%a%b",
    "fe80::1%/",
    "%eth0",
    "::%x",
    "12345::",
    "g::",
    "Ab:CD::eF",
    "::0000",
    "::00000",
    "::١",
    "1:2:3:4:5:6:7:8%" + "z" * 50,
    "0000:0000:0000:0000:0000:0000:0000:0000",
    "0000:0000:0000:0000:0000:0000:0000:00000",
    "0000:0000:0000:0000:0000:0000:255.255.255.255",
    "::" + "0" * 44,
    "::" + "0" * 43,
    "a" * 120,
]

IDNA_NAMES = [
    "",
    "a",
    "a.",
    "a..b",
    ".",
    "..",
    ".a",
    "a" * 63,
    "a" * 64,
    "a" * 63 + ".",
    "a" * 64 + ".b",
    "b." + "a" * 64,
    "b." + "a" * 70 + ".c",
    "-",
    "A.B",
    "a b",
    "a\x00b",
]


def _long_bytes_probes() -> list[bytes]:
    """Return the review's random bytes whose shown ``repr`` depends on the 200-byte cut.

    These are the bytes where ``repr(value[:200])[:200]`` differs from
    ``repr(value)[:200]``. ``int(bytes)`` shows ``repr(value[:200])[:200]``; the 13 probes catch both the full
    bytes and the uncut repr. The generator replays the seed of the review's probes.
    """
    generator = random.Random(8822)  # noqa: S311 - a fixed sample, no secret
    for _ in range(2500):
        # The draws of the review's decimal texts, which come first.
        generator.getrandbits(generator.randrange(1, 130) * 8)
        generator.choice(["+", "-", "\t", "\x1c", " "])
        generator.choice(["\t", " ", "", "\x1c", "\x00"])
    probes = []
    for _ in range(500):
        value = bytes(generator.randrange(256) for _ in range(generator.randrange(30, 300)))
        if repr(value[:200])[:200] != repr(value)[:200]:
            probes.append(value)
    return probes


def _server_cases() -> list[Case]:
    model = "ServerCommonSettings"
    case = _validate_case("server", model, SERVER_FIELDS)
    addon = {"env": {"HASSIO_TOKEN": "x"}}
    for host in HOST_NAMES:
        for field in ("host", "eosdash_host"):
            case.call(f"{field} {host!r}", model, {field: host}, "python")
    for member in (HostText.BAD, HostText.LOCAL):
        for field in ("host", "eosdash_host", "run_as_user"):
            case.call(f"{field} {member!r}", model, encode({field: member}), "python")
    for url in PUBLIC_URLS:
        case.call(f"eosdash_public_url {url!r}", model, {"eosdash_public_url": url}, "python")
    for address in MDNS_HOSTS:
        case.call(f"mdns_host {address!r}", model, {"mdns_host": address}, "python")
    port_values: list[Any] = [
        "8503",
        " 8504 ",
        "٨٥٠٣",
        "8_503",
        "8__503",
        8503.9,
        1023,
        1024,
        49151,
        49152,
        -0.5,
        b" 8503\n",
        b"8_503",
        b"\x1c8503",
        b"8503\x00",
        b"\xc2\x85 8503",
        b"\xd9\xa3",
        b"x",
        SearchEffort.LOW,
        "1" * 4301,
        b"x" * 201,
        b"\t" * 110 + b"z" * 99,
        b"9" * 4301 + b"\x00\xff",
        b"9" * 4300 + b"\x00\xff",
        b"9" * 4301 + b"\xff",
        *_long_bytes_probes(),
        PortNumber.PORT,
        PortNumber.LOW,
    ]
    for field in ("port", "eosdash_port"):
        for value in port_values:
            shown = repr(value)
            if len(shown) > 60:
                shown = f"{shown:.40}...{shown[-12:]} (length {len(value)})"
            case.call(f"{field} {shown}", model, encode({field: value}), "python")
        for value in [None, 8503, 8504, 8000, "8504"]:
            case.call(f"{field} {value!r} add-on", model, encode({field: value}), "python", addon)
    for user in ["root", "eos", "nobody2", "", "a\x00b", " root"]:
        case.call(f"run_as_user {user!r}", model, {"run_as_user": user}, "python")
    case.call("defaults add-on", model, {}, "python", addon)
    case.call(
        "all fields",
        model,
        {
            "host": "eos.local",
            "port": "9000",
            "verbose": "yes",
            "startup_eosdash": None,
            "eosdash_host": "::1",
            "eosdash_port": 9001.0,
            "eosdash_public_url": "https://e.example/x//",
            "eosdash_supervise_interval_sec": "5",
            "run_as_user": "eos",
            "reload": 0,
        },
        "python",
    )

    assign_case = Case(
        "commonsettings/server/assign",
        assign,
        "Assignment to the fields of ServerCommonSettings: the validators run on assignment.",
    )
    for field, value in [
        ("host", "localhost"),
        ("host", "unknown.host"),
        ("host", "a b"),
        ("port", "8600"),
        ("port", None),
        ("port", 80),
        ("eosdash_port", 49151),
        ("eosdash_public_url", "https://x/"),
        ("eosdash_public_url", "x"),
        ("eosdash_public_url", None),
        ("run_as_user", "root"),
        ("run_as_user", "nobody2"),
        ("verbose", None),
    ]:
        assign_case.call(f"{field} {value!r}", model, {}, field, encode(value))
    assign_case.call("port add-on", model, {}, "port", 9000, addon)
    # `ipaddress.ip_address` takes `str(address)`: a member of a str mixin with an address
    # as its value is no address (`HostText.IPV6`), it goes on to the pattern and the
    # lookup with its text.
    for member in (HostText.IPV6, HostText.IPV4):
        for field in ("host", "eosdash_host"):
            case.call(f"{field} {member!r}", model, encode({field: member}), "python")
            assign_case.call(f"{field} {member!r}", model, {}, field, encode(member))

    hostname = Case(
        "commonsettings/server/validate_ip_or_hostname_observed",
        validate_ip_or_hostname_observed,
        "validate_ip_or_hostname: IP addresses, host names within and beyond the pattern, "
        "known and unknown to the stand-in of gethostbyname.",
    )
    for host in HOST_NAMES:
        hostname.call(repr(host), host)
    system = Case(
        "commonsettings/server/system_gethostbyname",
        system_gethostbyname,
        "socket.gethostbyname of the machine for names that need no resolver.",
    )
    for name in [
        "",
        "\x00",
        "a\x00b",
        "a" * 64 + "\x00",
        "a..b",
        "a" * 64,
        "<broadcast>",
        "127.0.0.1",
        "255.255.255.255",
        "127.1",
        "0177.0.0.1",
        "0x7f.1",
    ]:
        system.call(repr(name), name)
    # Names beyond ASCII that the pattern lets through: CPython's codec idna maps or
    # refuses them before the lookup. The port has no codec (see `SystemHostLookup`); the
    # cases are ready for one.
    idna_context = {"idna": True}
    idna_hosts = Case(
        "commonsettings/server/validate_ip_or_hostname_observed_idna",
        validate_ip_or_hostname_observed,
        "validate_ip_or_hostname of names beyond ASCII with the codec idna of CPython and "
        "a table of answers (IDNA_HOSTS); not replayed: the codec is not ported.",
    )
    idna_validate = Case(
        "commonsettings/server/validate_idna",
        validate,
        "ServerCommonSettings with hosts beyond ASCII, with the codec idna of CPython; not "
        "replayed: the codec is not ported.",
    )
    for name in ["localhoſt", "１２７.０.０.１", "İ" * 63]:
        shown = repr(name) if len(name) < 20 else f"'İ' * {len(name)}"
        idna_hosts.call(shown, name, idna_context)
        for field in ("host", "eosdash_host"):
            idna_validate.call(f"{field} {shown}", model, {field: name}, "python", idna_context)
    ip = Case(
        "commonsettings/server/ip_address_version",
        ip_address_version,
        "ipaddress.ip_address of texts at the rules of IPv4Address and IPv6Address.",
    )
    for text in IP_TEXTS:
        ip.call(repr(text), text)
    parts = Case(
        "commonsettings/server/urlsplit_parts",
        urlsplit_parts,
        "urllib.parse.urlsplit: the parts, user name, password, host name and port.",
    )
    for url in URL_PARTS:
        parts.call(repr(url), url)
    idna = Case(
        "commonsettings/server/idna_encode_ascii",
        idna_encode_ascii,
        "The codec idna of ASCII names, as socket.gethostbyname encodes a host name.",
    )
    for name in IDNA_NAMES:
        idna.call(repr(name), name)
    tables = [
        Case(
            "commonsettings/server/netloc_nfkc_delimiters",
            netloc_nfkc_delimiters,
            "The characters _checknetloc refuses: their NFKC form holds one of /?#@:.",
        ),
        Case(
            "commonsettings/server/hostname_characters",
            hostname_characters,
            "The character class [A-Z\\d-] of the host name pattern with re.IGNORECASE.",
        ),
        Case(
            "commonsettings/server/server_defaults",
            server_defaults,
            "get_default_host and get_default_port.",
        ),
    ]
    for table in tables:
        table.call("all")
    return [
        case,
        assign_case,
        hostname,
        system,
        idna_hosts,
        idna_validate,
        ip,
        parts,
        idna,
        *tables,
    ]


PLAN_FIELDS = [
    "visible",
    "alias",
    "color",
    "style",
    "width",
    "line_dash",
    "device_alias",
    "plan_table_open",
    "energy_kwh",
    "factor_percent",
    "price_minor_unit",
]

# Values of the dicts of EOSdashPlanSettings, by field: valid and refused at each rule of
# their annotation.
PLAN_ITEMS: dict[str, list[Any]] = {
    "visible": [True, False, "yes", "off", 1, 0, 2, 0.0, None, [True]],
    "alias": [
        "Battery",
        "  Battery  ",
        "",
        " ",
        "　x　",
        "\x85x",
        "a" * 32,
        "a" * 33,
        " " + "a" * 32 + " ",
        "ä" * 32,
        5,
        None,
    ],
    "color": [
        "#DAA520",
        "#daa520",
        "DAA520",
        "#DAA5201",
        "#DAA52G",
        "#DAA520\n",
        "#ＤAA520",
        " #DAA520",
        "#٣٣٣٣٣٣",
        "",
        0xDAA520,
    ],
    "style": ["line", "bar", "Line", "area", "", None, 1],
    "width": [1, 5, 0, 6, -1, "3", " 3 ", 3.0, 3.5, True, "٣", 2**63, None],
    "line_dash": ["solid", "dashed", "dotted", "Dotted", "dash", None],
    "device_alias": ["House battery", "  x", "", "a" * 33],
}


def _dash_cases() -> list[Case]:
    plan = "EOSdashPlanSettings"
    case = _validate_case("dash/plan", plan, PLAN_FIELDS)
    for field, items in PLAN_ITEMS.items():
        for item in items:
            label = f"{field} item {item!r:.40}"
            case.call(label, plan, encode({field: {"key": item}}), "python")
        case.call(f"{field} int key", plan, encode({field: {1: items[0]}}), "python")
        case.call(
            f"{field} two keys", plan, encode({field: {"a": items[0], "b": items[-1]}}), "python"
        )
        case.call(
            f"{field} json",
            plan,
            '{"%s": {"k": %s}}' % (field, json.dumps(items[0])),
            "json",
        )
    case.call(
        "all fields",
        plan,
        {
            "visible": {"grid_feedin_energy_wh": False},
            "alias": {"mode_SELF_CONSUMPTION": " Self consumption "},
            "color": {"battery1_soc_factor": "#DAA520"},
            "style": {"pvforecast_ac_energy_wh": "bar"},
            "width": {"loadforecast_energy_wh": 3},
            "line_dash": {"elec_price_amt_kwh": "dotted"},
            "device_alias": {"battery1": "House battery"},
            "plan_table_open": True,
            "energy_kwh": False,
            "factor_percent": "false",
            "price_minor_unit": 0,
        },
        "python",
    )
    common = "EOSdashCommonSettings"
    common_case = _validate_case("dash/common", common, ["plan"])
    for label, value in [
        ("plan dict", {"alias": {"a": " b "}}),
        ("plan instance", EOSdashPlanSettings(width={"a": 2})),
        ("plan refused", {"width": {"a": 9}}),
        ("plan extra", {"unknown": 1}),
    ]:
        common_case.call(label, common, encode({"plan": value}), "python")

    assign_case = Case(
        "commonsettings/dash/assign",
        assign,
        "Assignment to the fields of EOSdashPlanSettings and EOSdashCommonSettings.",
    )
    for model, field, value in [
        (plan, "alias", {"a": " x "}),
        (plan, "alias", {"a": ""}),
        (plan, "width", {"a": 5}),
        (plan, "width", {"a": 6}),
        (plan, "color", {"a": "#000000"}),
        (plan, "plan_table_open", "yes"),
        (plan, "visible", None),
        (common, "plan", {"style": {"a": "bar"}}),
        (common, "plan", {"style": {"a": "pie"}}),
        (common, "plan", None),
        (plan, "visible", {"a": "off"}),
        (plan, "visible", {"a": 2}),
        (plan, "color", {"a": "#00000"}),
        (plan, "style", {"a": "bar"}),
        (plan, "style", {"a": "Line"}),
        (plan, "line_dash", {"a": "dotted"}),
        (plan, "line_dash", {"a": "dash"}),
        (plan, "device_alias", {"a": "  House  "}),
        (plan, "device_alias", {"a": "a" * 33}),
        (plan, "plan_table_open", "maybe"),
        (plan, "energy_kwh", 1),
        (plan, "energy_kwh", 2),
        (plan, "factor_percent", "off"),
        (plan, "factor_percent", None),
        (plan, "price_minor_unit", True),
        (plan, "price_minor_unit", []),
    ]:
        assign_case.call(f"{model} {field} {value!r}", model, {}, field, encode(value))
    constants = Case(
        "commonsettings/dash/dash_constants",
        dash_constants,
        "EOSDASH_MODE_KEY_PREFIX, EOSDASH_ALIAS_MAX_LEN and EOSDASH_LINE_WIDTH_MAX.",
    )
    constants.call("constants")
    return [case, common_case, assign_case, constants]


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
        "EOSdashPlanSettings": [
            ("defaults", {}),
            (
                "values",
                {
                    "alias": {"a": " A "},
                    "width": {"a": 2},
                    "visible": {"a": False},
                    "plan_table_open": True,
                },
            ),
        ],
        "EOSdashCommonSettings": [
            ("defaults", {}),
            ("values", {"plan": {"color": {"a": "#ABCDEF"}, "energy_kwh": False}}),
        ],
        "ServerCommonSettings": [
            ("defaults", {}),
            (
                "values",
                {
                    "host": "localhost",
                    "port": 9000,
                    "verbose": None,
                    "eosdash_public_url": "http://[::1]:8080/eos/",
                    "run_as_user": "eos",
                    "reload": True,
                },
            ),
        ],
        "OptimizationCommonSettings": [
            ("defaults", {}),
            (
                "values",
                {
                    "interval_sec": 900,
                    "horizon_hours": 12,
                    "terminal_value_mode": "FIXED",
                    "penalties": {"a": 1, "b": 2.0, "c": "x"},
                    "search": {"effort": "HIGH"},
                    "self_consumption_interpolator": "numpy",
                },
            ),
            ("legacy", {"algorithm": "GENETIC0", "hours": 3}),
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
    for label, context in [
        ("columns", {"ems": {"columns": ["y", "x"]}}),
        ("raises", {"ems": {"raises": "no solution"}}),
        ("documentation", {"documentation": True, "ems": {"raises": "never"}}),
    ]:
        case.call(
            f"OptimizationCommonSettings keys {label}",
            "OptimizationCommonSettings",
            {},
            {},
            context,
        )
    case.call(
        "OptimizationCommonSettings huge horizon",
        "OptimizationCommonSettings",
        encode({"horizon_hours": 10**400}),
        {},
    )
    case.call(
        "OptimizationCommonSettings keys duplicate columns",
        "OptimizationCommonSettings",
        {},
        {},
        {"ems": {"columns": ["y", "x", "y", "x"]}},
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
        "none; Python 3.13.13 on a machine without /.dockerenv, and with /.dockerenv "
        "answered present and absent.",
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
    for label, env in envs:
        for docker in (True, False):
            runtime.call(f"{label} docker {docker}", env, docker)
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


def _docs_case() -> Case:
    case = Case(
        "commonsettings/model_docs",
        model_docs,
        "The docstrings of the model classes.",
    )
    case.call("docs")
    return case


def record() -> list[Case]:
    """Record the cases of the settings models."""
    return [
        *_base_cases(),
        *_ems_cases(),
        *_logging_cases(),
        *_search_cases(),
        *_optimization_cases(),
        *_server_cases(),
        *_dash_cases(),
        *_dump_cases(),
        *_module_cases(),
        _describe_case(),
        _docs_case(),
    ]
