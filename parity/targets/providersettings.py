"""Golden cases of the settings models of the forecast providers, measurements and adapters.

``rust/crates/eos-providersettings`` declares the ``SettingsBaseModel`` classes of
``akkudoktoreos/prediction``, ``akkudoktoreos/measurement`` and ``akkudoktoreos/adapter`` in
Rust and replays what pydantic does with them: validation of every field with values of
every JSON type and with the strings an environment variable gives (``"1"``, ``"true"``,
``" 5 "``, ``""``, ``"null"``, JSON text), labelled inputs that reach each validator, the
assignment with ``validate_assignment``, the overridden dumps of ``PydanticBaseModel`` with
their options, and the field descriptions.

The models run against the real singletons of the reference: the provider ids come from
the provider classes (``prediction_provider_ids``), and ``provider_ids`` records them for
the Rust stand-in of that seam. Values are in the tagged form of ``parity/pydanticcodec.py``;
the random ``_uuid`` of every instance is left out.

Paths: the import file validators call ``Path.resolve()`` and ``Path.is_file()`` on the
file system of the recording machine. The cases use paths that exist on every Linux system
(``/etc/passwd``, ``/``, ``/proc/version``) or that cannot exist, and ``/root/x``, which a
user other than root may not look into (``PermissionError``); a recording as root differs.
"""

import enum
import inspect
import json
import math
import os
import socket
import subprocess
import sys
import tempfile
from collections.abc import Callable, Iterator
from contextlib import ExitStack, contextmanager
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

from pydantic import BaseModel, ValidationError

from akkudoktoreos.adapter.adapter import AdapterCommonSettings, adapter_providers
from akkudoktoreos.adapter.homeassistant import HomeAssistantAdapterCommonSettings
from akkudoktoreos.adapter.mqtt import MQTTAdapterCommonSettings
from akkudoktoreos.adapter.nodered import NodeREDAdapterCommonSettings
from akkudoktoreos.devices.profile.profilecurve import OutOfRangeBehavior
from akkudoktoreos.core.dataabc import DataRecord
from akkudoktoreos.measurement.batterycapacity import BatteryCapacityEstimationSettings
from akkudoktoreos.measurement.household import HouseholdInput, HouseholdSettings
from akkudoktoreos.measurement.measurement import (
    MeasurementChannelSettings,
    MeasurementCommonSettings,
)
from akkudoktoreos.prediction.elecfee import ElecFeeCommonSettings
from akkudoktoreos.prediction.elecfeeabc import ElecFeeProvider
from akkudoktoreos.prediction.elecfeefixed import ElecFeeFixedCommonSettings
from akkudoktoreos.prediction.elecfeeimport import ElecFeeImportCommonSettings
from akkudoktoreos.prediction.elecprice import ElecPriceCommonSettings
from akkudoktoreos.prediction.elecpriceabc import ElecPriceProvider
from akkudoktoreos.prediction.elecpriceakkudoktor import ElecPriceAkkudoktorCommonSettings
from akkudoktoreos.prediction.elecpriceenergycharts import (
    ElecPriceEnergyChartsCommonSettings,
    EnergyChartsBiddingZones,
)
from akkudoktoreos.prediction.elecpricefixed import ElecPriceFixedCommonSettings
from akkudoktoreos.prediction.elecpriceimport import ElecPriceImportCommonSettings
from akkudoktoreos.prediction.elecpricesmard import ElecPriceSMARDCommonSettings
from akkudoktoreos.prediction.elecpricetibber import ElecPriceTibberCommonSettings
from akkudoktoreos.prediction.feedintariff import FeedInTariffCommonSettings
from akkudoktoreos.prediction.feedintariffabc import FeedInTariffProvider
from akkudoktoreos.prediction.feedintariffakkudoktor import FeedInTariffAkkudoktorCommonSettings
from akkudoktoreos.prediction.feedintariffdvhubonline import (
    FeedInTariffDvhubOnlineCommonSettings,
)
from akkudoktoreos.prediction.feedintariffenergycharts import (
    FeedInTariffEnergyChartsCommonSettings,
)
from akkudoktoreos.prediction.feedintarifffixed import FeedInTariffFixedCommonSettings
from akkudoktoreos.prediction.feedintariffimport import FeedInTariffImportCommonSettings
from akkudoktoreos.prediction.feedintariffsmard import FeedInTariffSMARDCommonSettings
from akkudoktoreos.prediction.feedintarifftibber import FeedInTariffTibberCommonSettings
from akkudoktoreos.prediction.load import LoadCommonSettings
from akkudoktoreos.prediction.loadabc import LoadProvider
from akkudoktoreos.prediction.loadakkudoktor import LoadAkkudoktorCommonSettings
from akkudoktoreos.prediction.loadimport import LoadImportCommonSettings
from akkudoktoreos.prediction.loadvrm import LoadVrmCommonSettings
from akkudoktoreos.prediction.prediction import PredictionCommonSettings, prediction_provider_ids
from akkudoktoreos.prediction.presence import (
    PresenceAbsence,
    PresenceCommonSettings,
    PresenceZoneSettings,
)
from akkudoktoreos.prediction.pvakkuadapt import PVForecastAdaptiveAkkudoktorCommonSettings
from akkudoktoreos.prediction.pvforecast import PVForecastCommonSettings, PVForecastPlaneSetting
from akkudoktoreos.prediction.pvforecastabc import PVForecastProvider
from akkudoktoreos.prediction.pvforecastakkudoktorlocal import (
    PVForecastAkkudoktorLocalCommonSettings,
    normalize_akkudoktor_settings,
)
from akkudoktoreos.prediction.pvforecastforecastsolar import (
    PVForecastForecastSolarCommonSettings,
)
from akkudoktoreos.prediction.pvforecasthomeassistant import (
    PVForecastHomeAssistantCommonSettings,
)
from akkudoktoreos.prediction.pvforecastimport import PVForecastImportCommonSettings
from akkudoktoreos.prediction.pvforecastpvlib import PVForecastPVLibCommonSettings
from akkudoktoreos.prediction.pvforecastpvnode import PVForecastPVNodeCommonSettings
from akkudoktoreos.prediction.pvforecastsolcast import PVForecastSolcastCommonSettings
from akkudoktoreos.prediction.pvforecastvrm import PVForecastVrmCommonSettings
from akkudoktoreos.prediction.weather import WeatherCommonSettings
from akkudoktoreos.prediction.weatherabc import WeatherProvider
from akkudoktoreos.prediction.weatherimport import WeatherImportCommonSettings
from parity.case import Case
from parity.pydanticcodec import (
    attempt,
    decode,
    encode,
    error_outcome,
    instance_outcome,
    register_ext,
)
from parity.targets.pydanticfeatures import BadZone, Samples, Stamp
from parity.targets.pydanticmodels import describe_class

# --------------------------------------------------------------------------------------
# The classes
# --------------------------------------------------------------------------------------

# The models of each step of the port, in the order of their modules.
PRICE_MODELS: list[type[BaseModel]] = [
    ElecPriceAkkudoktorCommonSettings,
    ElecPriceEnergyChartsCommonSettings,
    ElecPriceFixedCommonSettings,
    ElecPriceImportCommonSettings,
    ElecPriceSMARDCommonSettings,
    ElecPriceTibberCommonSettings,
    ElecPriceCommonSettings,
    ElecFeeFixedCommonSettings,
    ElecFeeImportCommonSettings,
    ElecFeeCommonSettings,
    FeedInTariffAkkudoktorCommonSettings,
    FeedInTariffDvhubOnlineCommonSettings,
    FeedInTariffEnergyChartsCommonSettings,
    FeedInTariffFixedCommonSettings,
    FeedInTariffImportCommonSettings,
    FeedInTariffSMARDCommonSettings,
    FeedInTariffTibberCommonSettings,
    FeedInTariffCommonSettings,
]

LOAD_WEATHER_MODELS: list[type[BaseModel]] = [
    LoadAkkudoktorCommonSettings,
    LoadImportCommonSettings,
    LoadVrmCommonSettings,
    LoadCommonSettings,
    WeatherImportCommonSettings,
    WeatherCommonSettings,
]

PV_MODELS: list[type[BaseModel]] = [
    PVForecastAkkudoktorLocalCommonSettings,
    PVForecastAdaptiveAkkudoktorCommonSettings,
    PVForecastForecastSolarCommonSettings,
    PVForecastHomeAssistantCommonSettings,
    PVForecastImportCommonSettings,
    PVForecastPVLibCommonSettings,
    PVForecastPVNodeCommonSettings,
    PVForecastSolcastCommonSettings,
    PVForecastVrmCommonSettings,
    PVForecastPlaneSetting,
    PVForecastCommonSettings,
]

PREDICTION_MODELS: list[type[BaseModel]] = [
    PredictionCommonSettings,
    PresenceZoneSettings,
    PresenceAbsence,
    PresenceCommonSettings,
]

MEASUREMENT_MODELS: list[type[BaseModel]] = [
    HouseholdInput,
    HouseholdSettings,
    MeasurementChannelSettings,
    MeasurementCommonSettings,
    BatteryCapacityEstimationSettings,
]

ADAPTER_MODELS: list[type[BaseModel]] = [
    HomeAssistantAdapterCommonSettings,
    NodeREDAdapterCommonSettings,
    MQTTAdapterCommonSettings,
    AdapterCommonSettings,
]

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in PRICE_MODELS
    + LOAD_WEATHER_MODELS
    + PV_MODELS
    + PREDICTION_MODELS
    + MEASUREMENT_MODELS
    + ADAPTER_MODELS
}


class NodeREDHost(str, enum.Enum):
    """Hosts as members of a ``(str, Enum)``: ``f"{member}"`` is ``NodeREDHost.BAD``."""

    BAD = "bad host"
    LOCAL = "localhost"


# Members of ``(str, Enum)`` classes: the checks take the str, the messages its format.
_ENUM_HOSTS: list[Any] = [
    OutOfRangeBehavior.CLAMP_TO_NEAREST,
    NodeREDHost.BAD,
    NodeREDHost.LOCAL,
]


ENUMS: dict[str, type[enum.Enum]] = {
    "EnergyChartsBiddingZones": EnergyChartsBiddingZones,
    "OutOfRangeBehavior": OutOfRangeBehavior,
    "NodeREDHost": NodeREDHost,
}

# The provider base classes of ``prediction_provider_ids``.
PROVIDER_KINDS: dict[str, type] = {
    "ElecPriceProvider": ElecPriceProvider,
    "ElecFeeProvider": ElecFeeProvider,
    "FeedInTariffProvider": FeedInTariffProvider,
    "LoadProvider": LoadProvider,
    "WeatherProvider": WeatherProvider,
    "PVForecastProvider": PVForecastProvider,
}

# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------


def _decode(value: Any) -> Any:
    return decode(value, ENUMS, MODELS)


def _validated(cls: type[BaseModel], data: Any, kind: str) -> BaseModel:
    """``model_validate`` (``kind`` python) or ``model_validate_json`` (``kind`` json)."""
    if kind == "python":
        return cls.model_validate(_decode(data))
    return cls.model_validate_json(data)


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate`` of the decoded value) or ``json``
    (``model_validate_json`` of the text ``data``). Exceptions other than
    ``ValidationError`` (the ``OSError`` of ``Path.is_file``) are recorded as raised.
    """
    try:
        instance = _validated(MODELS[model], data, kind)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, private=False)}


def validate_field(model: str, field: str, value: Any, kind: str) -> dict[str, Any]:
    """Validate ``{field: value}`` and return the validated field, or the errors.

    ``value`` is encoded (kind python) or JSON text of the value (kind json). The outcome is
    the field alone, so that the sweep over values and fields stays small.
    """
    cls = MODELS[model]
    try:
        if kind == "python":
            instance = cls.model_validate({field: _decode(value)})
        else:
            instance = cls.model_validate_json(f'{{"{field}": {value}}}')
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": encode(getattr(instance, field))}


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate(_decode(data))
    outcome: dict[str, Any] = {"ok": True}
    try:
        setattr(instance, field, _decode(value))
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    outcome["state"] = instance_outcome(instance, private=False)
    return outcome


def computed(model: str, data: Any) -> dict[str, Any]:
    """Return each computed field of the validated ``data`` on its own, or what it raises.

    The dumps and ``repr`` hold the computed fields too, but where an instance lacks a
    date field in the port those are not compared; this pins the computed values alone.
    """
    instance = MODELS[model].model_validate(_decode(data))
    return {
        name: attempt(lambda name=name: encode(getattr(instance, name)))  # type: ignore[misc]
        for name in type(instance).model_computed_fields
    }


def normalize(data: Any) -> dict[str, Any]:
    """Return ``normalize_akkudoktor_settings(data)`` encoded, or what it raises.

    Called directly: the PV settings model ignores an extra ``provider_settings`` that
    the migration should have removed, so validation does not show it.
    """
    return attempt(lambda: encode(normalize_akkudoktor_settings(_decode(data))))


def validate_power(model: str, field: str, exponent: int, sign: int) -> dict[str, Any]:
    """Validate ``{field: sign * 10**exponent}`` (Python input) and return the outcome.

    The int is built here, so that a case past the 4300 digits of ``str(int)`` holds only
    the exponent.
    """
    try:
        instance = MODELS[model].model_validate({field: sign * 10**exponent})
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, private=False)}


def assign_power(model: str, field: str, exponent: int, sign: int) -> dict[str, Any]:
    """Assign ``sign * 10**exponent`` to ``field`` of a default instance; the outcome."""
    instance = MODELS[model]()
    outcome: dict[str, Any] = {"ok": True}
    try:
        setattr(instance, field, sign * 10**exponent)
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    outcome["state"] = instance_outcome(instance, private=False)
    return outcome


def _unformatted_value(exponent: int, tuples: int) -> Any:
    """Return ``10**exponent`` in ``tuples`` one-tuples (``exponent`` 0: ``1``)."""
    value: Any = 10**exponent
    for _ in range(tuples):
        value = (value,)
    return value


def unformatted(model: str, field: str, exponent: int, tuples: int) -> dict[str, Any]:
    """Validate a household whose ``field`` was set to a value ``repr`` cannot write.

    The value is ``10**exponent`` in ``tuples`` one-tuples, built here: ``repr`` raises
    ``ValueError`` past 4300 digits and ``RecursionError`` for deep tuples, so neither
    the label nor the golden form can hold it. ``model`` is ``HouseholdSettings``
    (``model_validate`` of the household) or ``MeasurementCommonSettings`` (the household
    with ``load_emr_keys=["site"]``). The outcome holds the type, location and message of
    each line error, or the class of an exception and its ``str()``, or what ``str()``
    raises (``str(KeyError(x))`` is ``repr(x)``).
    """
    item = HouseholdInput.model_validate(_SITE)
    household = HouseholdSettings(topology="direct", inputs=[item])
    value = _unformatted_value(exponent, tuples)
    setattr(household if field == "topology" else item, field, value)
    try:
        if model == "HouseholdSettings":
            HouseholdSettings.model_validate(household)
        else:
            MeasurementCommonSettings(household=household, load_emr_keys=["site"])
    except ValidationError as error:
        return {
            "errors": [
                [line["type"], [str(part) for part in line["loc"]], line["msg"]]
                for line in error.errors(include_input=False, include_context=False)
            ]
        }
    except Exception as error:  # noqa: BLE001 - the outcome is the exception
        try:
            return {"raised": type(error).__name__, "message": str(error)}
        except Exception as failure:  # noqa: BLE001 - str() of the exception raises
            return {
                "raised": type(error).__name__,
                "str_raises": [type(failure).__name__, str(failure)],
            }
    return {"ok": True}


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Return the overridden ``model_dump`` and ``model_dump_json`` of a validated model.

    Both get every option (``mode`` too, ``model_dump_json`` passes it on to
    ``model_dump``); ``indent`` only ``model_dump_json``.
    """
    instance = MODELS[model].model_validate(_decode(data))
    keywords = {key: _decode(value) for key, value in options.items()}
    indent = keywords.pop("indent", None)
    return {
        "python": attempt(lambda: encode(instance.model_dump(**keywords))),
        "json": attempt(lambda: instance.model_dump_json(indent=indent, **keywords)),
    }


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` and its configuration.

    With them its docstring as ``inspect.cleandoc`` gives it (the description of its JSON
    Schema).
    """
    cls = MODELS[model]
    return {**describe_class(cls), "doc": inspect.cleandoc(cls.__doc__ or "")}


def record_attribute(key: str) -> bool:
    """Return ``hasattr(DataRecord, key) or key in DataRecord.model_fields``.

    The test of ``MeasurementCommonSettings.validate_channels`` for a reserved channel key;
    ``hasattr`` raises what a class property raises (``config`` before the configuration).
    """
    return hasattr(DataRecord, key) or key in DataRecord.model_fields


def idna(name: str) -> str:
    """Return ``name.encode("idna")`` as text, which the MQTT adapter connects to."""
    return name.encode("idna").decode("ascii")


def _idna_case() -> Case:
    case = Case(
        "providersettings/adapter/idna",
        idna,
        "The ASCII form of a host name by the codec idna of CPython (IDNA 2003).",
    )
    for name in _IDNA_NAMES:
        case.call(ascii(name), name)
    return case


def adapter_provider_ids() -> list[str]:
    """Return the ids of ``adapter_providers()``, which ``AdapterCommonSettings`` checks."""
    return [provider.provider_id() for provider in adapter_providers()]


class _Resolver:
    """A stand-in of ``socket`` for ``server.validate_ip_or_hostname``: no name lookup.

    ``gethostbyname`` resolves ``localhost`` in any case to ``127.0.0.1`` and raises
    ``socket.gaierror(-2, "Name or service not known")`` for every other name, so that a
    recording sends no name to a resolver. The Rust stand-in of the seam does the same.
    """

    @staticmethod
    def gethostbyname(name: str) -> str:
        if name.lower() == "localhost":
            return "127.0.0.1"
        raise socket.gaierror(-2, "Name or service not known")


@contextmanager
def _offline() -> Iterator[None]:
    """Keep the adapter recording on this machine; restore the module state after.

    ``server.validate_ip_or_hostname`` gets the stand-in resolver, and the Home Assistant
    adapter no ``SUPERVISOR_TOKEN``, so that ``homeassistant_entity_ids`` raises (and
    answers ``[]``) before it sends a request to the supervisor.
    """
    from akkudoktoreos.server import server

    saved_socket, saved_token = server.socket, os.environ.pop("SUPERVISOR_TOKEN", None)
    server.socket = _Resolver  # type: ignore[assignment]
    try:
        yield
    finally:
        server.socket = saved_socket
        if saved_token is not None:
            os.environ["SUPERVISOR_TOKEN"] = saved_token


# The keys `record_attribute` answers otherwise once the configuration and the energy
# management are initialized: `config` and `ems` raise before, are attributes after.
INITIALIZED_KEYS: list[str] = ["config", "ems", "ems_start_datetime", "date_time", "pv", "keys"]

# The runtime states of the Home Assistant computed fields: none (no token, no solution,
# no plan), a runtime (entity states, solution columns, plan resources), and a provider
# `HomeAssistant` that is no `HomeAssistantAdapter`.
HOMEASSISTANT_SCENARIOS: list[str] = ["offline", "runtime", "wrong provider"]


def _initialized_outcome(scenario: str) -> dict[str, Any]:
    """Return the outcome of ``scenario`` with initialized singletons, in this process.

    Called by ``python -m parity.targets.providersettings`` in a child process (see
    ``initialized``). The configuration reads no settings source; the stand-ins of
    ``_offline`` stay in place, and the Home Assistant states come from a stand-in of
    ``requests.get``, so nothing leaves the machine.
    """
    from akkudoktoreos.adapter import homeassistant
    from akkudoktoreos.core import coreabc

    with _offline():
        sources = ["env", "dotenv", "file", "file_secret", "init"]
        coreabc.get_config(init={f"with_{source}_settings": False for source in sources})
        adapter = coreabc.get_adapter(init=True)
        ems = coreabc.get_ems(init=True)
        if scenario == "record attributes":
            return {
                key: {
                    "record_attribute": attempt(lambda key=key: record_attribute(key)),  # type: ignore[misc]
                    "channel": validate(
                        "MeasurementCommonSettings",
                        encode({"channels": {key: _METER}}),
                        "python",
                    ),
                }
                for key in INITIALIZED_KEYS
            }
        settings = HomeAssistantAdapterCommonSettings()
        with ExitStack() as stack:
            if scenario == "runtime":
                columns = SimpleNamespace(tolist=lambda: ["test_b", "test_a"])
                frame = SimpleNamespace(columns=columns)
                solution = SimpleNamespace(solution=SimpleNamespace(to_dataframe=lambda: frame))
                plan = SimpleNamespace(get_resources=lambda: ["battery1", "abc"])
                states = [{"entity_id": name} for name in ["sensor.pv", "sensor.eos_x", "a.b"]]
                response = SimpleNamespace(ok=True, json=lambda: states)
                stack.enter_context(
                    patch.object(type(ems), "optimization_solution", return_value=solution)
                )
                stack.enter_context(patch.object(type(ems), "plan", return_value=plan))
                stack.enter_context(patch.dict(os.environ, {"SUPERVISOR_TOKEN": "stand-in"}))
                stack.enter_context(
                    patch.object(homeassistant.requests, "get", return_value=response)
                )
            elif scenario == "wrong provider":
                stack.enter_context(
                    patch.object(type(adapter), "provider_by_id", return_value=None)
                )
            return {
                name: attempt(lambda name=name: encode(getattr(settings, name)))  # type: ignore[misc]
                for name in type(settings).model_computed_fields
            }


def initialized(scenario: str) -> Any:
    """Return ``_initialized_outcome(scenario)``, run in a child process.

    The singletons of the configuration, the energy management and the adapter are
    initialized there, so that the other cases of this and every other target see them
    uninitialized. The child gets an empty temporary ``HOME`` and working folder and no
    ``EOS_*`` variable.
    """
    root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory() as home:
        env = {key: value for key, value in os.environ.items() if not key.startswith("EOS")}
        env.update(HOME=home, PYTHONPATH=str(root))
        child = subprocess.run(  # noqa: S603 - the interpreter of this process
            [sys.executable, "-m", "parity.targets.providersettings", scenario],
            cwd=home,
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
    return json.loads(child.stdout.splitlines()[-1])


def provider_ids(kind: str) -> list[str]:
    """Return ``prediction_provider_ids`` of the provider base class named ``kind``."""
    return prediction_provider_ids(PROVIDER_KINDS[kind])


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

# Values of every JSON type and the strings an environment variable gives.
FIELD_VALUES: list[Any] = [
    None,
    True,
    False,
    0,
    1,
    -1,
    2**63,
    1.5,
    -0.0,
    math.nan,
    math.inf,
    "",
    "1",
    "true",
    "off",
    " 5 ",
    "null",
    "None",
    "[1, 2]",
    '{"a": 1}',
    "x",
    [],
    ["a"],
    {},
    {"a": 1},
]

# Paths for the import file validators: a file, a folder, missing parts, a file used as a
# folder, normalization, a NUL byte, a name too long, a folder that may not be read.
FILE_PATHS: list[Any] = [
    "/etc/passwd",
    "/etc/passwd/",
    "//etc//passwd",
    "/etc/./passwd",
    "/etc/../etc/passwd",
    "/proc/version",
    "/",
    "",
    ".",
    "/nonexistent/prices.json",
    "relative/prices.json",
    "/etc/passwd/x",
    "a\x00b",
    "/etc/pass\x00wd",
    "/" + "a" * 300,
    "/root/x",
    "/dev/null",
    " /etc/passwd",
]


def _json_value(value: Any) -> str:
    """Return the JSON text of a value, NaN and infinity as jiter reads them."""
    return json.dumps(value)


def _field_calls(case: Case, cls: type[BaseModel], values: list[Any]) -> None:
    """Record ``validate_field`` of the fields of ``cls`` with each value, both kinds."""
    for field in FIELD_SUBSETS.get(cls, list(cls.model_fields)):
        for value in values:
            case.call(
                f"{cls.__name__}.{field} python {value!r:.60}",
                cls.__name__,
                field,
                encode(value),
                "python",
            )
            case.call(
                f"{cls.__name__}.{field} json {_json_value(value):.60}",
                cls.__name__,
                field,
                _json_value(value),
                "json",
            )


def _calls(case: Case, cls: type[BaseModel], inputs: list[tuple[str, Any]]) -> None:
    """Record ``validate`` of ``cls`` for each labelled input, Python and JSON."""
    for label, data in inputs:
        case.call(f"{cls.__name__} python {label}", cls.__name__, encode(data), "python")
        try:
            text = json.dumps(data)
        except TypeError:
            continue
        case.call(f"{cls.__name__} json {label}", cls.__name__, text, "json")


def _import_inputs() -> list[tuple[str, Any]]:
    """Return the labelled inputs of an import settings model."""
    inputs: list[tuple[str, Any]] = [("empty", {})]
    inputs += [(f"path {path!r:.40}", {"import_file_path": path}) for path in FILE_PATHS]
    inputs += [
        ("path object file", {"import_file_path": Path("/etc/passwd")}),
        ("path object folder", {"import_file_path": Path("/etc")}),
        ("path int", {"import_file_path": 5}),
        ("path bytes", {"import_file_path": b"/etc/passwd"}),
        ("json text", {"import_json": '{"a": [1, 2]}'}),
        ("json not json", {"import_json": "not json"}),
        ("json dict", {"import_json": {"a": 1}}),
        ("both", {"import_file_path": "/etc/passwd", "import_json": "{}"}),
        ("extra", {"import_file": "/etc/passwd"}),
    ]
    return inputs


# --------------------------------------------------------------------------------------
# The cases of step 1: electricity price, fee and feed-in tariff
# --------------------------------------------------------------------------------------

PRICE_INPUTS: dict[type[BaseModel], list[tuple[str, Any]]] = {
    ElecPriceAkkudoktorCommonSettings: [("empty", {}), ("extra", {"x": 1})],
    ElecPriceEnergyChartsCommonSettings: [
        ("empty", {}),
        *[
            (f"zone {zone.value}", {"bidding_zone": zone.value})
            for zone in EnergyChartsBiddingZones
        ],
        ("zone member", {"bidding_zone": EnergyChartsBiddingZones.SI}),
        ("zone name", {"bidding_zone": "DE_LU"}),
        ("zone lower", {"bidding_zone": "de-lu"}),
        ("zone padded", {"bidding_zone": " AT"}),
    ],
    ElecPriceFixedCommonSettings: [("empty", {})],
    ElecPriceImportCommonSettings: _import_inputs(),
    ElecPriceSMARDCommonSettings: [
        ("empty", {}),
        ("filter", {"filter_id": 4170, "region": "AT"}),
        ("filter zero", {"filter_id": 0}),
        ("filter negative", {"filter_id": -5}),
        ("filter text", {"filter_id": "4169"}),
        ("filter float", {"filter_id": 4169.0}),
        ("filter fraction", {"filter_id": 4169.5}),
        ("filter huge", {"filter_id": 10**30}),
        ("region short", {"region": "D"}),
        ("region two", {"region": "DE"}),
        ("region blanks", {"region": "  "}),
        ("region two code points", {"region": "éé"}),
        ("region one wide", {"region": "\U0001f600"}),
        ("both bad", {"filter_id": 0, "region": ""}),
    ],
    ElecPriceTibberCommonSettings: [
        ("empty", {}),
        ("token", {"access_token": "tibber_pat_123", "home_id": "home"}),
        ("token blank", {"access_token": ""}),
        ("token int", {"access_token": 5}),
    ],
    ElecPriceCommonSettings: [
        ("empty", {}),
        ("provider tibber", {"provider": "ElecPriceTibber"}),
        ("provider residual", {"provider": "ElecPriceResidualLoad"}),
        ("provider unknown", {"provider": "Tibber"}),
        ("provider lower", {"provider": "elecpricetibber"}),
        ("provider padded", {"provider": " ElecPriceTibber"}),
        ("provider empty", {"provider": ""}),
        ("provider int", {"provider": 1}),
        ("nested", {"tibber": {"access_token": "t"}, "energycharts": {"bidding_zone": "AT"}}),
        ("nested errors", {"smard": {"filter_id": 0}, "provider": "x"}),
        ("nested wrong", {"tibber": "token"}),
        ("nested list", {"smard": [4169]}),
        ("import file", {"elecpriceimport": {"import_file_path": "/etc/passwd"}}),
        ("import missing", {"elecpriceimport": {"import_file_path": "/nonexistent"}}),
        ("extra", {"unknown": 1}),
        ("computed given", {"providers": ["x"]}),
    ],
    ElecFeeFixedCommonSettings: [("empty", {})],
    ElecFeeImportCommonSettings: _import_inputs(),
    ElecFeeCommonSettings: [
        ("empty", {}),
        ("provider fixed", {"provider": "ElecFeeFixed"}),
        ("provider import", {"provider": "ElecFeeImport"}),
        ("provider unknown", {"provider": "ElecPriceFixed"}),
        ("import file", {"elecfeeimport": {"import_file_path": "/proc/version"}}),
        ("import folder", {"elecfeeimport": {"import_file_path": "/"}}),
    ],
    FeedInTariffAkkudoktorCommonSettings: [("empty", {})],
    FeedInTariffDvhubOnlineCommonSettings: [
        ("empty", {}),
        ("url", {"base_url": "http://localhost:8080/", "zone": "AT"}),
        ("url blank", {"base_url": "", "zone": ""}),
        ("url int", {"base_url": 1}),
    ],
    FeedInTariffEnergyChartsCommonSettings: [
        ("empty", {}),
        ("zone", {"bidding_zone": "NO2"}),
        ("zone unknown", {"bidding_zone": "XX"}),
    ],
    FeedInTariffFixedCommonSettings: [("empty", {})],
    FeedInTariffImportCommonSettings: _import_inputs(),
    FeedInTariffSMARDCommonSettings: [("empty", {}), ("extra", {"filter_id": 1})],
    FeedInTariffTibberCommonSettings: [("empty", {})],
    FeedInTariffCommonSettings: [
        ("empty", {}),
        ("direct marketing", {"direct_marketing_enabled": True}),
        ("direct marketing text", {"direct_marketing_enabled": "yes"}),
        ("direct marketing bad", {"direct_marketing_enabled": "maybe"}),
        ("provider dvhub", {"provider": "FeedInTariffDvhubOnline"}),
        ("provider misspelled", {"provider": "FeedInTarifImport"}),
        ("nested", {"dvhub": {"zone": "AT"}, "energycharts": {"bidding_zone": "PL"}}),
        ("nested bad", {"dvhubonline": {"base_url": None}}),
        ("akkudoktor extra", {"akkudoktor": {}}),
    ],
}

PRICE_ASSIGNMENTS: list[tuple[type[BaseModel], dict[str, Any], str, Any]] = [
    (ElecPriceCommonSettings, {}, "provider", "ElecPriceSMARD"),
    (ElecPriceCommonSettings, {}, "provider", "SMARD"),
    (ElecPriceCommonSettings, {}, "provider", None),
    (ElecPriceCommonSettings, {}, "tibber", {"access_token": "x"}),
    (ElecPriceCommonSettings, {}, "smard", {"filter_id": 0}),
    (ElecPriceCommonSettings, {}, "providers", ["x"]),
    (ElecPriceCommonSettings, {}, "unknown", 1),
    (ElecPriceEnergyChartsCommonSettings, {}, "bidding_zone", "FR"),
    (ElecPriceEnergyChartsCommonSettings, {}, "bidding_zone", "fr"),
    (ElecPriceImportCommonSettings, {}, "import_file_path", "/etc/passwd"),
    (ElecPriceImportCommonSettings, {}, "import_file_path", "/etc"),
    (ElecPriceSMARDCommonSettings, {}, "filter_id", "12"),
    (ElecPriceSMARDCommonSettings, {}, "region", "X"),
    (ElecFeeCommonSettings, {}, "provider", "ElecFeeImport"),
    (ElecFeeCommonSettings, {}, "provider", "x"),
    (FeedInTariffCommonSettings, {}, "direct_marketing_enabled", "on"),
    (FeedInTariffCommonSettings, {}, "provider", "FeedInTariffTibber"),
    (FeedInTariffCommonSettings, {}, "provider", "FeedInTariffResidual"),
    (FeedInTariffDvhubOnlineCommonSettings, {}, "zone", 5),
]

PRICE_DUMP_DATA: list[tuple[type[BaseModel], dict[str, Any]]] = [
    (ElecPriceAkkudoktorCommonSettings, {}),
    (ElecPriceEnergyChartsCommonSettings, {}),
    (ElecPriceEnergyChartsCommonSettings, {"bidding_zone": "AT"}),
    (ElecPriceImportCommonSettings, {}),
    (ElecPriceImportCommonSettings, {"import_file_path": "/etc/passwd", "import_json": "{}"}),
    (ElecPriceImportCommonSettings, {"import_file_path": Path("/proc/version")}),
    (ElecPriceSMARDCommonSettings, {}),
    (ElecPriceSMARDCommonSettings, {"filter_id": "7"}),
    (ElecPriceTibberCommonSettings, {"access_token": "secret"}),
    (ElecPriceCommonSettings, {}),
    (ElecPriceCommonSettings, {"provider": "ElecPriceTibber", "tibber": {"home_id": "h"}}),
    (ElecFeeCommonSettings, {"provider": "ElecFeeFixed"}),
    (ElecFeeImportCommonSettings, {"import_json": "[]"}),
    (FeedInTariffDvhubOnlineCommonSettings, {"zone": "AT"}),
    (FeedInTariffEnergyChartsCommonSettings, {}),
    (FeedInTariffCommonSettings, {"direct_marketing_enabled": True}),
]

LOAD_WEATHER_INPUTS: dict[type[BaseModel], list[tuple[str, Any]]] = {
    LoadAkkudoktorCommonSettings: [
        ("empty", {}),
        ("energy", {"loadakkudoktor_year_energy_kwh": 40421}),
        ("energy float", {"loadakkudoktor_year_energy_kwh": 3500.5}),
        ("energy text", {"loadakkudoktor_year_energy_kwh": "3500"}),
        ("energy padded", {"loadakkudoktor_year_energy_kwh": " 3500 "}),
        ("energy comma", {"loadakkudoktor_year_energy_kwh": "3500,5"}),
        ("energy negative", {"loadakkudoktor_year_energy_kwh": -1}),
        ("energy nan text", {"loadakkudoktor_year_energy_kwh": "nan"}),
        ("energy infinity text", {"loadakkudoktor_year_energy_kwh": "-Infinity"}),
        ("energy huge", {"loadakkudoktor_year_energy_kwh": 10**400}),
        ("energy bool", {"loadakkudoktor_year_energy_kwh": True}),
    ],
    LoadImportCommonSettings: _import_inputs(),
    LoadVrmCommonSettings: [
        ("empty", {}),
        ("site", {"token": "abc", "site_id": 99}),
        ("site text", {"site_id": "99"}),
        ("site float", {"site_id": 99.0}),
        ("site fraction", {"site_id": 99.5}),
        ("site negative", {"site_id": -1}),
        ("site padded", {"site_id": " 99 "}),
        ("site underscore", {"site_id": "1_000"}),
        ("token none", {"token": None}),
        ("token int", {"token": 123}),
    ],
    LoadCommonSettings: [
        ("empty", {}),
        ("provider akkudoktor", {"provider": "LoadAkkudoktor"}),
        ("provider adjusted", {"provider": "LoadAkkudoktorAdjusted"}),
        ("provider vrm", {"provider": "LoadVrm"}),
        ("provider unknown", {"provider": "LoadVRM"}),
        ("provider of weather", {"provider": "WeatherImport"}),
        ("nested", {"loadakkudoktor": {"loadakkudoktor_year_energy_kwh": 1000}}),
        ("nested vrm", {"vrm": {"token": "t", "site_id": "5"}, "provider": "LoadVrm"}),
        ("nested errors", {"vrm": {"site_id": "x"}, "provider": "x"}),
        ("import file", {"loadimport": {"import_file_path": "/etc/passwd"}}),
        ("import missing", {"loadimport": {"import_file_path": "relative/load.json"}}),
        ("nested wrong", {"loadimport": None}),
    ],
    WeatherImportCommonSettings: _import_inputs(),
    WeatherCommonSettings: [
        ("empty", {}),
        ("provider brightsky", {"provider": "BrightSky"}),
        ("provider openmeteo", {"provider": "OpenMeteo"}),
        ("provider import", {"provider": "WeatherImport"}),
        ("provider unknown", {"provider": "Brightsky"}),
        ("provider none text", {"provider": "None"}),
        ("import json", {"weatherimport": {"import_json": '{"weather_temp_air": [1]}'}}),
        ("import folder", {"weatherimport": {"import_file_path": "/etc"}}),
        ("nested wrong", {"weatherimport": []}),
    ],
}

LOAD_WEATHER_ASSIGNMENTS: list[tuple[type[BaseModel], dict[str, Any], str, Any]] = [
    (LoadCommonSettings, {}, "provider", "LoadImport"),
    (LoadCommonSettings, {}, "provider", "ElecPriceImport"),
    (LoadCommonSettings, {}, "vrm", {"site_id": "7"}),
    (LoadCommonSettings, {}, "loadimport", {"import_file_path": "/nonexistent"}),
    (LoadAkkudoktorCommonSettings, {}, "loadakkudoktor_year_energy_kwh", "12.5"),
    (LoadAkkudoktorCommonSettings, {}, "loadakkudoktor_year_energy_kwh", None),
    (LoadVrmCommonSettings, {}, "site_id", "abc"),
    (LoadVrmCommonSettings, {}, "token", "new"),
    (LoadImportCommonSettings, {}, "import_file_path", Path("/etc/passwd")),
    (WeatherCommonSettings, {}, "provider", "ClearOutside"),
    (WeatherCommonSettings, {}, "provider", "clearoutside"),
    (WeatherImportCommonSettings, {}, "import_json", 5),
]

LOAD_WEATHER_DUMP_DATA: list[tuple[type[BaseModel], dict[str, Any]]] = [
    (LoadAkkudoktorCommonSettings, {}),
    (LoadAkkudoktorCommonSettings, {"loadakkudoktor_year_energy_kwh": 40421}),
    (LoadImportCommonSettings, {"import_file_path": "/etc/passwd"}),
    (LoadVrmCommonSettings, {}),
    (LoadVrmCommonSettings, {"token": "secret", "site_id": "8"}),
    (LoadCommonSettings, {}),
    (LoadCommonSettings, {"provider": "LoadVrm", "vrm": {"token": "t"}}),
    (WeatherImportCommonSettings, {"import_json": "{}"}),
    (WeatherCommonSettings, {}),
    (WeatherCommonSettings, {"provider": "OpenMeteo"}),
]

_LEGACY = "PVForecastAkkudoktorLocal"

# The fields validated alone where a class repeats the declarations of its base: the
# adaptive PV settings redeclare two fields of the local ones and add their own; the other
# fields are the base's (one Rust function declares them for both), recorded on the base,
# except those ``validate_adaptive`` reads.
FIELD_SUBSETS: dict[type[BaseModel], list[str]] = {
    PVForecastAdaptiveAkkudoktorCommonSettings: [
        "backend",
        "resolution_minutes",
        "shift_to_interval_start",
        "calibration_enabled",
        "weather_models",
        *(
            name
            for name in PVForecastAdaptiveAkkudoktorCommonSettings.model_fields
            if name not in PVForecastAkkudoktorLocalCommonSettings.model_fields
        ),
    ],
}

PV_INPUTS: dict[type[BaseModel], list[tuple[str, Any]]] = {
    PVForecastAkkudoktorLocalCommonSettings: [
        ("empty", {}),
        ("backend local", {"backend": "local"}),
        ("backend capital", {"backend": "Local"}),
        ("resolution 60", {"resolution_minutes": 60}),
        ("resolution 30", {"resolution_minutes": 30}),
        ("resolution text", {"resolution_minutes": "15"}),
        ("resolution float", {"resolution_minutes": 15.0}),
        ("resolution bool", {"resolution_minutes": True}),
        ("resolution huge", {"resolution_minutes": 10**30}),
        ("resolution negative", {"resolution_minutes": -15}),
        ("transposition isotropic", {"transposition_model": "isotropic"}),
        ("transposition capital", {"transposition_model": "Perez"}),
        ("transposition int", {"transposition_model": 5}),
        ("both validators fail", {"resolution_minutes": 5, "transposition_model": "x"}),
        ("forecast days", {"forecast_days": 16, "past_days": 92}),
        ("forecast days out", {"forecast_days": 0, "past_days": 93}),
        ("forecast days bound", {"forecast_days": 17, "past_days": -1}),
        ("weather models empty", {"weather_models": []}),
        ("weather models two", {"weather_models": ["icon_seamless", "gfs_seamless"]}),
        ("weather models text", {"weather_models": "best_match"}),
        ("weather models tuple", {"weather_models": ("a",)}),
        ("weather models int", {"weather_models": [1]}),
        ("albedo", {"albedo": 1.0, "inverter_efficiency": 1.0}),
        ("albedo out", {"albedo": 1.5, "inverter_efficiency": 0}),
        ("albedo text", {"albedo": "0.3", "inverter_efficiency": " 0.9 "}),
        ("albedo negative zero", {"albedo": -0.0}),
        ("calibration inverted", {"calibration_min_factor": 2.0}),
        ("calibration equal", {"calibration_min_factor": 1.5, "calibration_max_factor": 1.5}),
        ("calibration zero", {"calibration_min_factor": 0, "calibration_max_factor": 0.1}),
        ("calibration nan", {"calibration_min_factor": "nan"}),
        ("calibration inf", {"calibration_max_factor": "inf", "calibration_min_factor": "inf"}),
        ("calibration inverted int", {"calibration_min_factor": 3, "calibration_max_factor": 2}),
        ("calibration field and model", {"calibration_min_factor": 2.0, "calibration_days": 0}),
        ("outage threshold", {"calibration_outage_threshold": 1.0}),
        ("azimuth bin", {"calibration_azimuth_bin_degrees": 181}),
        ("reference days", {"calibration_reference_days": 2}),
        ("snow", {"snow_enabled": "true", "snow_feedback_gain": 1.0, "snow_lookback_days": 92}),
        ("snow out", {"snow_feedback_min_fraction": 1.0, "snow_detection_ratio": 0}),
        ("extra", {"provider": "x"}),
    ],
    PVForecastAdaptiveAkkudoktorCommonSettings: [
        ("empty", {}),
        ("backend remote", {"backend": "remote"}),
        ("resolution 60", {"resolution_minutes": 60}),
        ("no shift", {"shift_to_interval_start": False}),
        ("calibration", {"calibration_enabled": True}),
        ("training days", {"min_training_days": 14, "learning_days": 7}),
        ("training days equal", {"min_training_days": 7, "learning_days": 7}),
        ("validation days", {"min_validation_days": 5, "validation_days": 3}),
        ("guard key only", {"total_learning_guard_key": "soc"}),
        ("guard max only", {"total_learning_guard_max": 90}),
        ("guard both", {"total_learning_guard_key": "soc", "total_learning_guard_max": 90}),
        (
            "guard and curtailment",
            {
                "total_learning_guard_key": "soc",
                "total_learning_guard_max": 90,
                "total_curtailment_key": "flag",
            },
        ),
        ("curtailment", {"total_curtailment_key": "flag", "total_curtailment_sensitive": 1}),
        ("guard inf", {"total_learning_guard_key": "soc", "total_learning_guard_max": "inf"}),
        ("guard nan", {"total_learning_guard_max": float("nan")}),
        ("regional none", {"regional_weather_model": None}),
        ("regional other", {"regional_weather_model": "icon_eu"}),
        ("regional empty", {"regional_weather_model": ""}),
        ("regional only", {"weather_models": ["icon_d2"], "regional_weather_model": None}),
        ("regional listed", {"weather_models": ["icon_d2"]}),
        ("regional listed second", {"weather_models": ["x", "icon_d2"]}),
        ("regional added", {"weather_models": ["icon_eu", "gfs"]}),
        ("weather models empty", {"weather_models": []}),
        ("horizon", {"regional_horizon_hours": 48, "max_ac_power_w": 0.5}),
        ("horizon out", {"regional_horizon_hours": 0, "max_ac_power_w": -1}),
        ("horizon text", {"regional_horizon_hours": "48.5"}),
        ("correction trend", {"correction_mode": "trend"}),
        ("correction bad", {"correction_mode": "Auto"}),
        ("peak power", {"nominal_total_peakpower_kw": 0}),
        ("keys", {"total_measurement_key": "", "total_curtailment_key": "a" * 129}),
        ("keys bound", {"total_measurement_key": "a" * 128}),
        ("samples", {"min_validation_samples": 7, "min_validation_improvement": 0.6}),
        ("gap", {"total_learning_guard_max_gap_seconds": 3601, "training_delay_minutes": 121}),
        ("calibration inverted", {"calibration_min_factor": 2.0}),
        ("calibration inverted and remote", {"calibration_min_factor": 2.0, "backend": "remote"}),
        ("archive", {"archive_retention_days": 30, "diagnostics_days": 31}),
    ],
    PVForecastForecastSolarCommonSettings: [
        ("empty", {}),
        ("key", {"api_key": "k"}),
        ("key int", {"api_key": 5}),
    ],
    PVForecastHomeAssistantCommonSettings: [
        ("empty", {}),
        ("unit kw", {"value_unit": "kW"}),
        ("unit lower", {"value_unit": "kw"}),
        ("unit padded", {"value_unit": "W "}),
        ("url", {"base_url": "http://homeassistant.local:8123", "token": "t"}),
        ("entity none", {"entity_id": None, "attribute": 1}),
    ],
    PVForecastImportCommonSettings: _import_inputs(),
    PVForecastPVLibCommonSettings: [("empty", {}), ("extra", {"model": "x"})],
    PVForecastPVNodeCommonSettings: [
        ("empty", {}),
        ("days", {"forecast_days": 7, "api_key": "pvn", "site_id": "s"}),
        ("days out", {"forecast_days": 0}),
        ("days over", {"forecast_days": 8}),
        ("days text", {"forecast_days": "3"}),
        ("site int", {"site_id": 5}),
    ],
    PVForecastSolcastCommonSettings: [
        ("empty", {}),
        ("key", {"api_key": "k", "site_id": "s"}),
        ("key none", {"api_key": None}),
    ],
    PVForecastVrmCommonSettings: [("empty", {}), ("site text", {"site_id": "x"})],
    PVForecastPlaneSetting: [
        ("empty", {}),
        ("two axis", {"trackingtype": 2, "surface_tilt": None}),
        ("two axis no azimuth", {"trackingtype": 2, "surface_azimuth": None}),
        ("no tilt", {"surface_tilt": None}),
        ("no azimuth", {"surface_azimuth": None, "trackingtype": 0}),
        ("tracking out", {"trackingtype": 6}),
        ("tracking text", {"trackingtype": "2", "surface_tilt": None}),
        ("tracking bool", {"trackingtype": True}),
        ("mounting free", {"mountingplace": "free"}),
        ("mounting roof", {"mountingplace": "roof"}),
        ("mounting none", {"mountingplace": None, "pvtechchoice": None}),
        ("tech cis", {"pvtechchoice": "CIS"}),
        ("tech lower", {"pvtechchoice": "cis", "mountingplace": "Free"}),
        ("guard key only", {"learning_guard_key": "soc"}),
        ("guard max only", {"learning_guard_max": 80.0}),
        ("guard both", {"learning_guard_key": "soc", "learning_guard_max": 80}),
        (
            "guard and curtailment",
            {"learning_guard_key": "soc", "learning_guard_max": 80, "curtailment_key": "c"},
        ),
        ("measurement is curtailment", {"measurement_key": "p", "curtailment_key": "p"}),
        (
            "measurement is guard",
            {"measurement_key": "p", "learning_guard_key": "p", "learning_guard_max": 1},
        ),
        ("measurement empty", {"measurement_key": "", "curtailment_key": "c"}),
        ("keys empty", {"curtailment_key": "", "correction_group": ""}),
        ("guard inf", {"learning_guard_key": "soc", "learning_guard_max": float("inf")}),
        ("tilt out", {"surface_tilt": 91, "surface_azimuth": -1}),
        ("horizon", {"userhorizon": [1, "2", 3.5]}),
        ("horizon text", {"userhorizon": "1,2"}),
        ("values text", {"peakpower": "5", "loss": None, "optimal_surface_tilt": "yes"}),
        ("paco huge", {"inverter_paco": 10**30}),
        ("name int", {"name": 5}),
        ("errors and orientation", {"surface_tilt": None, "mountingplace": "x"}),
    ],
    PVForecastCommonSettings: [
        ("empty", {}),
        ("provider akkudoktor", {"provider": "PVForecastAkkudoktor"}),
        ("provider adaptive", {"provider": "PVForecastAdaptiveAkkudoktor"}),
        ("provider unknown", {"provider": "PVForecastAkkudoktorRemote"}),
        ("provider legacy", {"provider": _LEGACY}),
        ("legacy settings", {"provider_settings": {_LEGACY: {"resolution_minutes": 60}}}),
        (
            "legacy and current",
            {
                "provider_settings": {_LEGACY: {"resolution_minutes": 60, "albedo": 0.3}},
                "akkudoktor": {"resolution_minutes": 15},
            },
        ),
        ("legacy and others", {"provider_settings": {_LEGACY: {}, "Other": {"a": 1}}}),
        ("legacy not a dict", {"provider_settings": {_LEGACY: 5}}),
        ("legacy none", {"provider_settings": {_LEGACY: None}}),
        ("legacy invalid", {"provider_settings": {_LEGACY: {"resolution_minutes": 5}}}),
        ("providers not a dict", {"provider_settings": "x", "provider": _LEGACY}),
        ("legacy provider akkudoktor none", {"provider": _LEGACY, "akkudoktor": None}),
        ("legacy provider akkudoktor list", {"provider": _LEGACY, "akkudoktor": [1]}),
        (
            "legacy provider akkudoktor instance",
            {"provider": _LEGACY, "akkudoktor": PVForecastAkkudoktorLocalCommonSettings()},
        ),
        ("akkudoktor instance", {"akkudoktor": PVForecastAkkudoktorLocalCommonSettings()}),
        (
            "legacy backend remote",
            {"provider": _LEGACY, "provider_settings": {_LEGACY: {"backend": "remote"}}},
        ),
        ("current backend remote", {"provider": _LEGACY, "akkudoktor": {"backend": "remote"}}),
        ("akkudoktor none", {"akkudoktor": None}),
        ("planes one", {"planes": [{}]}),
        (
            "planes values",
            {
                "planes": [
                    {
                        "peakpower": 5,
                        "surface_azimuth": 90,
                        "surface_tilt": 10,
                        "userhorizon": [1, 2],
                        "inverter_paco": 5000,
                    },
                    {"trackingtype": 2, "surface_tilt": None},
                ]
            },
        ),
        ("planes empty", {"planes": []}),
        ("planes text", {"planes": "x"}),
        ("planes error", {"planes": [{}, {"surface_tilt": None}]}),
        ("planes paco huge", {"planes": [{"inverter_paco": 10**400}]}),
        ("max planes", {"max_planes": -1}),
        ("max planes none", {"max_planes": None}),
        ("adaptive remote", {"adaptive": {"backend": "remote"}}),
        ("adaptive regional", {"adaptive": {"weather_models": ["icon_d2"]}}),
        ("nested wrong", {"vrm": None, "homeassistant": {"value_unit": "kw"}}),
        ("list", [1]),
    ],
}

PV_ASSIGNMENTS: list[tuple[type[BaseModel], dict[str, Any], str, Any]] = [
    (PVForecastAkkudoktorLocalCommonSettings, {}, "resolution_minutes", 30),
    (PVForecastAkkudoktorLocalCommonSettings, {}, "resolution_minutes", "60"),
    (PVForecastAkkudoktorLocalCommonSettings, {}, "transposition_model", "king"),
    (PVForecastAkkudoktorLocalCommonSettings, {}, "calibration_max_factor", 0.4),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}, "regional_weather_model", None),
    (
        PVForecastAdaptiveAkkudoktorCommonSettings,
        {"regional_weather_model": None, "weather_models": ["x"]},
        "regional_weather_model",
        "icon_d2",
    ),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}, "weather_models", ["icon_d2"]),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}, "weather_models", ["x"]),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}, "backend", "remote"),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}, "calibration_min_factor", 1.6),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}, "total_learning_guard_key", "soc"),
    (PVForecastPlaneSetting, {}, "trackingtype", 2),
    (PVForecastPlaneSetting, {}, "surface_azimuth", None),
    (PVForecastPlaneSetting, {}, "mountingplace", "roof"),
    (PVForecastCommonSettings, {}, "provider", "PVForecastVrm"),
    (PVForecastCommonSettings, {}, "provider", _LEGACY),
    (PVForecastCommonSettings, {}, "planes", [{"peakpower": 2}]),
    (PVForecastCommonSettings, {}, "planes_tilt", [1.0]),
    (PVForecastCommonSettings, {}, "adaptive", {"backend": "remote"}),
    (PVForecastHomeAssistantCommonSettings, {}, "value_unit", "kW"),
]

PV_DUMP_DATA: list[tuple[type[BaseModel], dict[str, Any]]] = [
    (PVForecastAkkudoktorLocalCommonSettings, {}),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {}),
    (PVForecastAdaptiveAkkudoktorCommonSettings, {"regional_weather_model": None}),
    (PVForecastPlaneSetting, {}),
    (PVForecastPlaneSetting, {"peakpower": 5, "userhorizon": [1, 2]}),
    (PVForecastHomeAssistantCommonSettings, {"value_unit": "kW"}),
    (PVForecastPVNodeCommonSettings, {"api_key": "secret"}),
    (PVForecastCommonSettings, {}),
    (
        PVForecastCommonSettings,
        {
            "provider": _LEGACY,
            "planes": [
                {"peakpower": 4.5, "inverter_paco": 3000, "userhorizon": [1.0, 2.0]},
                {"trackingtype": 2, "surface_tilt": None},
            ],
        },
    ),
    (PVForecastCommonSettings, {"planes": [{"inverter_paco": 10**400}]}),
]

_ZONE = {"measurement_key": "pir"}
_ABSENCE = {"start": "2026-12-24T08:00:00+01:00", "end": "2026-12-28T18:00:00+01:00"}

PREDICTION_INPUTS: dict[type[BaseModel], list[tuple[str, Any]]] = {
    PredictionCommonSettings: [
        ("empty", {}),
        ("hours", {"hours": 0, "historic_hours": 10**20}),
        ("hours negative", {"hours": -1}),
        ("hours none", {"hours": None, "historic_hours": None}),
        ("hours text", {"hours": "24", "historic_hours": " 12 "}),
        ("hours fraction", {"hours": 1.5}),
        ("extra", {"days": 2}),
    ],
    PresenceZoneSettings: [
        ("empty", {}),
        ("key", _ZONE),
        ("key empty", {"measurement_key": ""}),
        ("key blank", {"measurement_key": " "}),
        ("key int", {"measurement_key": 5}),
        ("extra", {"measurement_key": "pir", "x": 1}),
        ("windows", {"measurement_key": "pir", "ignore_windows": [["01:00", "03:00"]]}),
        ("windows offset", {"measurement_key": "pir", "ignore_windows": [["01:00+01:00", "x"]]}),
        ("list", ["pir"]),
    ],
    PresenceAbsence: [
        ("empty", {}),
        ("period", _ABSENCE),
        ("period reversed", {"start": _ABSENCE["end"], "end": _ABSENCE["start"]}),
        ("period mixed", {"start": "2026-12-24T08:00:00", "end": _ABSENCE["end"]}),
        ("label long", {**_ABSENCE, "label": "x" * 81, "zone_ids": ["a"] * 17}),
        ("text", "x"),
    ],
    PresenceCommonSettings: [
        ("empty", {}),
        ("provider without zones", {"provider": "PresenceHistory"}),
        ("provider with zones", {"provider": "PresenceHistory", "zones": {"living": _ZONE}}),
        ("provider lower", {"provider": "presencehistory"}),
        ("zones", {"zones": {"living_room-1": _ZONE, "2nd": _ZONE}}),
        ("zone id blank", {"zones": {"bad key": _ZONE}}),
        ("zone id hyphen first", {"zones": {"-x": _ZONE}}),
        ("zone id underscore first", {"zones": {"_x": _ZONE}}),
        ("zone id umlaut", {"zones": {"wohnzimmer\u00e4": _ZONE}}),
        ("zone id digit", {"zones": {"\u0661": _ZONE}}),
        ("zone id empty", {"zones": {"": _ZONE}}),
        ("zone id newline", {"zones": {"a\n": _ZONE}}),
        ("zone key padded", {"zones": {"a": {"measurement_key": " pir"}}}),
        ("zone key separator", {"zones": {"a": {"measurement_key": "\x1cpir"}}}),
        ("zone key no break", {"zones": {"a": {"measurement_key": "pir\u00a0"}}}),
        ("zone key zero width", {"zones": {"a": {"measurement_key": "pir\u200b"}}}),
        ("zone id and key", {"zones": {"a b": {"measurement_key": " pir"}}}),
        ("zone extra", {"zones": {"a": {"measurement_key": "k", "x": 1}}}),
        ("zone windows", {"zones": {"a": {"measurement_key": "k", "ignore_windows": []}}}),
        ("zones list", {"zones": [1]}),
        ("strict ints", {"history_days": 56, "minimum_support_days": 89}),
        ("strict text", {"history_days": "56"}),
        ("strict float", {"history_days": 56.0}),
        ("strict bool", {"minimum_support_days": True}),
        ("strict bounds", {"history_days": 6, "sample_max_age_seconds": 0}),
        ("strict huge", {"absence_delay_seconds": 10**30}),
        ("floats", {"recency_half_life_days": "1e3", "minimum_bucket_coverage": 1}),
        ("floats inf", {"recency_half_life_days": "inf"}),
        ("floats nan", {"minimum_bucket_coverage": float("nan")}),
        ("threshold", {"absence_probability_threshold": 0.5}),
        ("setback", {"allow_provisional_setback": "yes"}),
        ("absences empty", {"absences": []}),
        ("absences", {"absences": [_ABSENCE]}),
        ("absences text", {"absences": "x"}),
        ("holds", {"occupancy_hold_seconds": 0, "absence_return_hold_minutes": 721}),
        ("correction", {"local_correction_seconds": 899}),
        ("errors and bindings", {"history_days": 1, "provider": "PresenceHistory"}),
        ("extra", {"x": 1}),
    ],
}

PREDICTION_ASSIGNMENTS: list[tuple[type[BaseModel], dict[str, Any], str, Any]] = [
    (PredictionCommonSettings, {}, "hours", -1),
    (PredictionCommonSettings, {}, "hours", None),
    (PredictionCommonSettings, {}, "historic_hours", "72"),
    (PresenceZoneSettings, _ZONE, "measurement_key", ""),
    (PresenceZoneSettings, _ZONE, "measurement_key", "radar"),
    (PresenceCommonSettings, {}, "provider", "PresenceHistory"),
    (PresenceCommonSettings, {"zones": {"a": _ZONE}}, "provider", "PresenceHistory"),
    (PresenceCommonSettings, {}, "zones", {"bad key": _ZONE}),
    (PresenceCommonSettings, {}, "zones", {"a": {"measurement_key": "pir "}}),
    (PresenceCommonSettings, {}, "history_days", "60"),
    (PresenceCommonSettings, {}, "history_days", 60),
    (PresenceCommonSettings, {}, "absences", [_ABSENCE]),
    (PresenceCommonSettings, {}, "x", 1),
]

PREDICTION_DUMP_DATA: list[tuple[type[BaseModel], dict[str, Any]]] = [
    (PredictionCommonSettings, {}),
    (PredictionCommonSettings, {"hours": 24}),
    (PresenceZoneSettings, _ZONE),
    (PresenceAbsence, _ABSENCE),
    (PresenceCommonSettings, {}),
    (PresenceCommonSettings, {"history_days": 30, "recency_half_life_days": 7}),
    (PresenceCommonSettings, {"provider": "PresenceHistory", "zones": {"a": _ZONE}}),
]


def _channel(**fields: Any) -> dict[str, Any]:
    return dict(fields)


_POWER = _channel(quantity="power", unit="W", integration_method="hold", max_gap_seconds=60)
_METER = _channel(quantity="cumulative_energy", unit="kWh")
_INTERVAL = _channel(
    quantity="interval_energy", unit="Wh", interval_seconds=900, timestamp_reference="start"
)
_SITE = {"key": "site", "branch": "main", "role": "site"}

# Values assigned to a field of a valid household instance before it is validated again:
# both models are plain ``BaseModel``s without ``validate_assignment``, so the validators of
# ``model_validate(instance)`` see them as they are (unhashable, of another type, missing).
# An EOS model has the hash of its ``_uuid`` (``PydanticBaseModel.__hash__``), also in a
# tuple; the plain household models have none.
_EOS_MODELS: list[Any] = [
    FeedInTariffAkkudoktorCommonSettings(),
    (FeedInTariffAkkudoktorCommonSettings(),),
    (HouseholdInput.model_validate(_SITE),),
]


def _private_name_model() -> FeedInTariffAkkudoktorCommonSettings:
    """Return a settings model with ``_only`` in its ``__dict__``, which iteration skips."""
    settings = FeedInTariffAkkudoktorCommonSettings()
    settings._only = 1  # type: ignore[attr-defined]
    return settings


# ``iter()`` of an iterable of another package (``Samples``, whose items the golden form
# holds as they are, so no model) yields its items; a model yields its fields without the
# names that start with an underscore, then its extras.
_ITERATED_INPUTS: list[Any] = [Samples(), Samples({"key": "site"})]
# Bytes, sets and dicts iterate ints (the bytes, the members, the keys), which have no
# ``key``; the sets are built from lists when the module loads.
_ITERATED_INTS: list[Any] = [b"x", set([1]), frozenset([1]), {1: "x"}]
_REUSED_ITEM_VALUES: list[tuple[str, list[Any]]] = [
    ("key", [[], {}, 17, None, 1.5, *_EOS_MODELS]),
    ("branch", [[], {}, 17, *_EOS_MODELS]),
    ("role", [[], {}, 17, "ev", *_EOS_MODELS]),
]
_REUSED_HOUSEHOLD_VALUES: list[tuple[str, list[Any]]] = [
    (
        "topology",
        ["other", [], {}, 17, EnergyChartsBiddingZones.DE_LU, "separate_ac", *_EOS_MODELS],
    ),
    (
        "inputs",
        [
            None,
            [{}],
            [3],
            "x",
            {"a": 1},
            (),
            5,
            *_ITERATED_INPUTS,
            *_ITERATED_INTS,
            _private_name_model(),
        ],
    ),
]


def _reused_households() -> list[tuple[str, BaseModel]]:
    """Return labelled valid household instances with one field assigned afterwards.

    Also an instance holding a whole ``HouseholdInput`` as ``inputs`` (iterating a model
    gives ``(name, value)`` tuples), and two inputs whose keys ``1`` and ``True`` are one
    set member.
    """
    reused: list[tuple[str, BaseModel]] = []
    for field, values in _REUSED_ITEM_VALUES + _REUSED_HOUSEHOLD_VALUES:
        for value in values:
            item = HouseholdInput.model_validate(_SITE)
            household = HouseholdSettings(topology="direct", inputs=[item])
            setattr(household if field in ("topology", "inputs") else item, field, value)
            reused.append((f"reused {field}={value!r}", household))
    item = HouseholdInput.model_validate(_SITE)
    household = HouseholdSettings(topology="direct", inputs=[item])
    household.inputs = item  # type: ignore[assignment]
    reused.append(("reused inputs=HouseholdInput", household))
    first = HouseholdInput.model_validate(_SITE)
    second = HouseholdInput(key="ev", branch="b", role="ev")
    household = HouseholdSettings(topology="direct", inputs=[first, second])
    first.key, second.key = 1, True  # type: ignore[assignment]
    reused.append(("reused keys 1 and True", household))
    # The set comprehension of the roles hashes each role as it reads it: the first role
    # raises TypeError before the second input, which has no role, is read.
    first = HouseholdInput.model_validate(_SITE)
    household = HouseholdSettings(topology="direct", inputs=[first])
    first.role = []  # type: ignore[assignment]
    household.inputs = [first, HouseholdInput.model_construct(key="ev", branch="b")]  # type: ignore[call-arg]
    reused.append(("reused role [] before an input without role", household))
    # Two members with one hash are compared when the second is added to the set: the
    # ``==`` of two ``Stamp``s (hash 0, each in its own ``BadZone``) raises ``ValueError``.
    for field in ("key", "branch", "role"):
        first = HouseholdInput.model_validate(_SITE)
        second = HouseholdInput(key="ev", branch="b", role="ev")
        household = HouseholdSettings(topology="direct", inputs=[first, second])
        setattr(first, field, Stamp(2020, 1, 1, tzinfo=BadZone()))
        setattr(second, field, Stamp(2020, 1, 1, tzinfo=BadZone()))
        reused.append((f"reused two Stamps as {field}", household))
    return reused


MEASUREMENT_INPUTS: dict[type[BaseModel], list[tuple[str, Any]]] = {
    HouseholdInput: [
        ("empty", {}),
        ("site", _SITE),
        ("polarity", {**_SITE, "polarity": -1}),
        ("polarity two", {**_SITE, "polarity": 2}),
        ("polarity text", {**_SITE, "polarity": "1"}),
        ("polarity float", {**_SITE, "polarity": 1.0}),
        ("polarity bool", {**_SITE, "polarity": True}),
        ("branch empty", {**_SITE, "branch": ""}),
        ("role", {**_SITE, "role": "Site"}),
        ("key int", {**_SITE, "key": 1}),
        ("extra", {**_SITE, "x": 1}),
    ],
    HouseholdSettings: [
        ("empty", {}),
        ("direct", {"topology": "direct", "inputs": [_SITE]}),
        (
            "direct with ev",
            {"topology": "direct", "inputs": [_SITE, {"key": "ev", "branch": "b", "role": "ev"}]},
        ),
        ("direct with grid", {"topology": "direct", "inputs": [{**_SITE, "role": "grid"}]}),
        (
            "separate",
            {
                "topology": "separate_ac",
                "inputs": [
                    {"key": "g", "branch": "g", "role": "grid"},
                    {"key": "p", "branch": "p", "role": "pv"},
                ],
            },
        ),
        ("separate without grid", {"topology": "separate_ac", "inputs": [{**_SITE, "role": "pv"}]}),
        (
            "hybrid",
            {
                "topology": "hybrid_ac",
                "inputs": [
                    {"key": "g", "branch": "g", "role": "grid"},
                    {"key": "i", "branch": "i", "role": "inverter"},
                ],
            },
        ),
        (
            "hybrid without inverter",
            {"topology": "hybrid_ac", "inputs": [{**_SITE, "role": "grid"}]},
        ),
        (
            "duplicate key",
            {"topology": "direct", "inputs": [_SITE, {**_SITE, "branch": "other", "role": "ev"}]},
        ),
        (
            "duplicate branch",
            {"topology": "direct", "inputs": [_SITE, {**_SITE, "key": "other", "role": "ev"}]},
        ),
        ("inputs empty", {"topology": "direct", "inputs": []}),
        ("topology", {"topology": "Direct", "inputs": [_SITE]}),
        ("extra", {"topology": "direct", "inputs": [_SITE], "x": 1}),
        ("input extra", {"topology": "direct", "inputs": [{**_SITE, "x": 1}]}),
        *_reused_households(),
    ],
    MeasurementChannelSettings: [
        ("empty", {}),
        ("power", _POWER),
        ("power kw linear", {**_POWER, "unit": "kW", "integration_method": "linear"}),
        ("power wh", {**_POWER, "unit": "Wh"}),
        ("power without method", {"quantity": "power", "unit": "W", "max_gap_seconds": 60}),
        ("power without gap", {"quantity": "power", "unit": "W", "integration_method": "hold"}),
        ("power interval", {**_POWER, "interval_seconds": 900}),
        ("meter", _METER),
        ("meter gap", {**_METER, "max_gap_seconds": 3600}),
        ("meter method", {**_METER, "integration_method": "hold"}),
        ("meter w", {**_METER, "unit": "W"}),
        ("meter interval", {**_METER, "interval_seconds": 900}),
        ("meter reference", {**_METER, "timestamp_reference": "end"}),
        ("interval", _INTERVAL),
        ("interval without reference", {**_INTERVAL, "timestamp_reference": None}),
        ("interval gap", {**_INTERVAL, "max_gap_seconds": 60}),
        ("temperature", {"quantity": "temperature", "unit": "degC"}),
        ("temperature w", {"quantity": "temperature", "unit": "W"}),
        ("temperature gap", {"quantity": "temperature", "unit": "degC", "max_gap_seconds": 1}),
        ("presence", {"quantity": "presence", "unit": "1"}),
        ("presence degc", {"quantity": "presence", "unit": "degC"}),
        ("presence reference", {"quantity": "presence", "unit": "1", "timestamp_reference": "end"}),
        ("strict text", {**_POWER, "max_gap_seconds": "60"}),
        ("strict float", {**_POWER, "max_gap_seconds": 60.0}),
        ("strict bool", {**_POWER, "max_gap_seconds": True}),
        ("strict zero", {**_POWER, "max_gap_seconds": 0}),
        ("unit lower", {**_METER, "unit": "kwh"}),
        ("quantity", {"quantity": "energy", "unit": "kWh"}),
        ("extra", {**_METER, "x": 1}),
    ],
    MeasurementCommonSettings: [
        ("empty", {}),
        ("hours", {"historic_hours": -1}),
        ("hours none", {"historic_hours": None}),
        (
            "channels",
            {"channels": {"pv_power": _POWER, "temp": {"quantity": "temperature", "unit": "degC"}}},
        ),
        ("channel wrong", {"channels": {"pv_power": {"quantity": "power", "unit": "W"}}}),
        ("channel key empty", {"channels": {"": _METER}}),
        ("channel key padded", {"channels": {" a": _METER}}),
        ("channel key separator", {"channels": {"a\x1f": _METER}}),
        ("channel key private", {"channels": {"_a": _METER}}),
        ("channel key keys", {"channels": {"keys": _METER}}),
        ("channel key model dump", {"channels": {"model_dump": _METER}}),
        ("channel key mro", {"channels": {"mro": _METER}}),
        ("channel key date time", {"channels": {"date_time": _METER}}),
        ("channel key configured data", {"channels": {"configured_data": _METER}}),
        ("channel key sample quality", {"channels": {"sample_quality": _METER}}),
        ("channel key config", {"channels": {"config": _METER}}),
        ("channel key ems", {"channels": {"ems": _METER}}),
        ("channel keys second bad", {"channels": {"ok": _METER, "": _METER}}),
        (
            "legacy meter",
            {"load_emr_keys": ["load0_emr"], "channels": {"load0_emr": _METER}},
        ),
        (
            "legacy meter wh",
            {"load_emr_keys": ["load0_emr"], "channels": {"load0_emr": {**_METER, "unit": "Wh"}}},
        ),
        (
            "legacy meter power",
            {"pv_production_emr_keys": ["pv"], "channels": {"pv": _POWER}},
        ),
        (
            "keys",
            {
                "channels": {"b": _METER, "a": _METER},
                "load_emr_keys": ["c", "a"],
                "grid_import_emr_keys": [],
                "pv_production_emr_keys": ["Z"],
            },
        ),
        ("household unknown", {"household": {"topology": "direct", "inputs": [_SITE]}}),
        (
            "household channel",
            {"household": {"topology": "direct", "inputs": [_SITE]}, "channels": {"site": _POWER}},
        ),
        (
            "household meter key",
            {
                "household": {"topology": "direct", "inputs": [_SITE]},
                "grid_export_emr_keys": ["site"],
            },
        ),
        ("household bad", {"household": {"topology": "direct", "inputs": []}}),
        ("household none", {"household": None}),
        ("context", {"energy_context_seconds": 604800}),
        ("context out", {"energy_context_seconds": 604801}),
        ("context text", {"energy_context_seconds": "86400"}),
        ("gap none", {"emr_max_gap_seconds": None}),
        ("gap zero", {"emr_max_gap_seconds": 0}),
        ("gap text", {"emr_max_gap_seconds": "10"}),
        ("meter keys text", {"grid_export_emr_keys": "x"}),
        ("extra", {"x": 1}),
        *[
            (label, {"household": household, "load_emr_keys": ["site"]})
            for label, household in _reused_households()
        ],
    ],
    BatteryCapacityEstimationSettings: [
        ("empty", {}),
        ("charging", {"power_key": "bat_p", "positive_power": "charging"}),
        ("key empty", {"power_key": "", "positive_power": "discharging"}),
        ("power", {"power_key": "p", "positive_power": "charge"}),
        (
            "boundary",
            {"power_key": "p", "positive_power": "charging", "measurement_boundary": "ac"},
        ),
        (
            "bounds",
            {
                "power_key": "p",
                "positive_power": "charging",
                "min_soc_change_percentage": 100,
                "max_duration_hours": 744,
            },
        ),
        (
            "bounds out",
            {
                "power_key": "p",
                "positive_power": "charging",
                "min_soc_change_percentage": 0,
                "max_duration_hours": 745,
            },
        ),
        (
            "bounds text",
            {"power_key": "p", "positive_power": "charging", "min_soc_change_percentage": "20.5"},
        ),
    ],
}

_HOSTS: list[str] = [
    "127.0.0.1",
    "0.0.0.0",  # noqa: S104 - a host text to validate, not an address to bind
    "::1",
    "::",
    "fe80::1%eth0",
    "fe80::1%",
    "fe80::1%a%b",
    "1.2.3",
    "1.2.3.4.5",
    "01.2.3.4",
    "256.0.0.1",
    "1.2.3.4/24",
    "\u0661.2.3.4",
    "1:2:3:4:5:6:7:8",
    "1:2:3:4:5:6:7:8:9",
    "1::2::3",
    "::ffff:1.2.3.4",
    "::ffff:1.2.3",
    "1:2:3:4:5:6:1.2.3.4",
    ":1::",
    "1::",
    "1:::2",
    "12345::",
    "g::1",
    "1:2:3:4:5:6:7::",
    "::1:2:3:4:5:6:7:8",
    "a" * 46 + "::",
    "localhost",
    "LOCALHOST",
    "example",
    "eos.example",
    "-bad",
    "bad-",
    "a..b",
    "a.",
    ".",
    "",
    "x" * 254,
    "a" * 64,
    "a" * 63,
    ".".join(["a" * 63] * 4),
    "under_score",
    "\u00fcber",
    "\u212a",
    "\u0130",
    "\u0131",
    "\u017f",
    "\u0661\u0662",
    "a\n",
    " localhost",
]

# Hosts the MQTT settings treat otherwise than the other settings do.
_BROKER_HOSTS: list[str] = [
    "core-mosquitto",
    "mqtt://broker",
    "broker:1883",
    "broker/path",
    "[::1]",
    "a\u2003b",
    "a\x1fb",
    "a\u200bb.example",
    "b\u00fccher.example",
    "\u4ed6\u4eec\u4e3a\u4ec0\u4e48\u4e0d\u8bf4\u4e2d\u6587",
    "\u00fc..a",
    "\u00fc" * 200,
    "a#b",
]

# Names for the codec idna. Every character is one Unicode 3.2 has.
_IDNA_NAMES: list[str] = [
    "",
    "mqtt.local",
    "MQTT.local.",
    "a..b",
    "a",
    "a.",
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
    # Case folding and compatibility forms: other names than those lower-cased.
    "stra\u00dfe.example",
    "STRASSE.example",
    "\u1e9b\u0323.example",
    "\u0130.example",
    "\u0131.example",
    "\u03c3\u03c2.example",
    "\u0390.example",
    "\ufb01.example",
    "\u2460\u00bd.example",
    "localho\u017ft",
    "\uff2d\uff31\uff34\uff34\uff0eexample",
    "\uff11\uff12\uff17.\uff10.\uff10.\uff11",
    "\u33c6.example",
    # Combining characters: composed, reordered, or left.
    "u\u0308ber.example",
    "b\u00fccher.example",
    "a\u0323\u0307.example",
    "a\u0307\u0323.example",
    "\u1100\u1161\u11a8.example",
    "\uac01.example",
    "\u0958.example",
    "\u0308.example",
    "\u00fc\u0340.example",
    # Characters that are removed.
    "a\u00adb\u200b.example",
    "\u00ad\u00fc.example",
    "\u00ad.example",
    "\u00fc\ufe0f.\ufeffb",
    # Dots and empty labels.
    "m\u00fcnchen\u3002local.",
    "\u00fc\uff61b",
    "\u00fc.",
    "\u00fc..",
    "\u00fc..a",
    ".\u00fc",
    "a.b.\u00fc..c",
    # Prohibited characters.
    "\u00fc\u3000x.example",
    "a.\u00fc\u1680",
    "\u00fc\u0085",
    "\u00fc\u200e.example",
    "a.\ue000",
    "\ufdd0",
    "\ufffd.example",
    "\u2ff0",
    "\U000e0001",
    "\u00a0.example",
    "\u00fc \x01_/.example",
    # Right to left.
    "\u05d0\u05d1.example",
    "\u05d0a.example",
    "b.a\u0627",
    "\u0627\u0660",
    "\u0660\u0627",
    "\u06271\u0628",
    "\ufdfa\u0660",
    # Classes that changed after Unicode 3.2.
    "\u05d0\u302e\u05d1.example",
    "\u05d0\u2801\u05d1.example",
    "\u05d0\u17b4\u05d1.example",
    # Punycode and lengths.
    "xn--\u00fc.example",
    "a.XN--\u00fc",
    "xn--bcher-kva.example",
    "\u043f\u0440\u0438\u043c\u0435\u0440.\u0438\u0441\u043f\u044b\u0442\u0430\u043d\u0438\u0435",
    "\u4ed6\u4eec\u4e3a\u4ec0\u4e48\u4e0d\u8bf4\u4e2d\u6587",
    "\U00020000\u00fc-1.example",
    "\U0001d400.example",
    "\u00fc_a b.example",
    "\u00fc" * 57,
    "\u00fc" * 58,
    "b." + "\u00fc" * 200,
    "a" * 64 + ".\u00fc",
    "\u00fc." + "a" * 64,
    "\u00df" * 32 + ".example",
    "\u00df" * 31 + ".example",
]

_TOPICS: list[str] = ["a", "a/b", "a/", "/", "", "a#", "a+b", "eos 2", "\u00fc", "a\n", "a/b/"]

ADAPTER_INPUTS: dict[type[BaseModel], list[tuple[str, Any]]] = {
    HomeAssistantAdapterCommonSettings: [
        ("empty", {}),
        ("config ids", {"config_entity_ids": {"devices/batteries/b1/x": "sensor.x"}}),
        ("config ids list", {"config_entity_ids": ["sensor.x"]}),
        ("config ids int", {"config_entity_ids": {"a": 1}}),
        ("solution", {"solution_entity_ids": ["sensor.eos_battery1_idle_op_mode"]}),
        ("solution prefix", {"solution_entity_ids": ["sensor.eos_", "sensor.x"]}),
        ("solution empty", {"solution_entity_ids": [""]}),
        ("solution upper", {"solution_entity_ids": ["SENSOR.EOS_X"]}),
        ("instruction", {"device_instruction_entity_ids": ["sensor.eos_battery1"]}),
        ("instruction prefix", {"device_instruction_entity_ids": ["switch.eos_b"]}),
        ("both prefixes", {"device_instruction_entity_ids": ["x"], "solution_entity_ids": ["y"]}),
        ("measurement ids", {"device_measurement_entity_ids": {"ev11-soc-factor": "sensor.x"}}),
        ("measurement ids int", {"device_measurement_entity_ids": {"k": 5}}),
        ("meter ids text", {"load_emr_entity_ids": "sensor.x"}),
        (
            "meter ids",
            {"pv_production_emr_entity_ids": ["sensor.pv"], "grid_import_emr_entity_ids": []},
        ),
        ("access", {"base_url": "http://ha.test:8123/", "token": "stand-in"}),
        ("access empty", {"base_url": "", "token": ""}),
        ("access int", {"base_url": 1, "token": 2}),
    ],
    NodeREDAdapterCommonSettings: [
        ("empty", {}),
        *[(f"host {host!r}", {"host": host}) for host in _HOSTS],
        ("host none", {"host": None}),
        ("host int", {"host": 5}),
        ("host bytes", {"host": b"localhost"}),
        ("host str enum", {"host": EnergyChartsBiddingZones.AT}),
        *[(f"host {host!r}", {"host": host}) for host in _ENUM_HOSTS],
        ("port", {"port": 1024}),
        ("port top", {"port": 49151}),
        ("port low", {"port": 1023}),
        ("port high", {"port": 49152}),
        ("port text", {"port": "1880"}),
        ("port none", {"port": None}),
        ("host and port", {"host": "-x", "port": 1}),
    ],
    MQTTAdapterCommonSettings: [
        ("empty", {}),
        *[(f"host {host!r}", {"host": host}) for host in _HOSTS + _BROKER_HOSTS],
        ("host none", {"host": None}),
        ("host int", {"host": 5}),
        ("port", {"port": 1}),
        ("port top", {"port": 65535}),
        ("port low", {"port": 0}),
        ("port high", {"port": 65536}),
        ("port text", {"port": "1883"}),
        ("login", {"host": "broker", "username": "user", "password": "stand-in"}),
        ("password int", {"password": 5}),
        *[
            (f"{name} {topic!r}", {name: topic})
            for name in ("discovery_prefix", "base_topic")
            for topic in _TOPICS
        ],
        ("discovery off", {"homeassistant_discovery": False}),
        ("discovery text", {"homeassistant_discovery": "maybe"}),
        ("solution keys", {"solution_keys": ["costs_amt"], "device_ids": []}),
        ("solution keys text", {"solution_keys": "costs_amt", "device_ids": [1]}),
    ],
    AdapterCommonSettings: [
        ("empty", {}),
        ("provider", {"provider": ["HomeAssistant"]}),
        ("providers", {"provider": ["HomeAssistant", "NodeRED", "MQTT"]}),
        ("provider unknown", {"provider": ["HomeAssistant", "HA"]}),
        ("provider lower", {"provider": ["nodered"]}),
        ("provider empty", {"provider": []}),
        ("provider text", {"provider": "HomeAssistant"}),
        ("provider none", {"provider": None}),
        ("nested", {"homeassistant": {"solution_entity_ids": ["x"]}, "nodered": {"port": 80}}),
        ("nested host", {"nodered": {"host": "localhost"}}),
        ("nested wrong", {"nodered": None}),
        ("nested mqtt", {"mqtt": {"host": "a b", "port": 0}}),
    ],
}

MEASUREMENT_ASSIGNMENTS: list[tuple[type[BaseModel], dict[str, Any], str, Any]] = [
    (MeasurementCommonSettings, {}, "channels", {"pv": _POWER}),
    (MeasurementCommonSettings, {}, "channels", {"_pv": _POWER}),
    (MeasurementCommonSettings, {"channels": {"m": _METER}}, "load_emr_keys", ["m"]),
    (MeasurementCommonSettings, {"channels": {"m": _POWER}}, "load_emr_keys", ["m"]),
    (MeasurementCommonSettings, {}, "household", {"topology": "direct", "inputs": [_SITE]}),
    (MeasurementCommonSettings, {}, "keys", ["x"]),
    (MeasurementCommonSettings, {}, "energy_context_seconds", 60.0),
    (MeasurementChannelSettings, _METER, "unit", "Wh"),
    (MeasurementChannelSettings, _METER, "unit", "W"),
    (
        BatteryCapacityEstimationSettings,
        {"power_key": "p", "positive_power": "charging"},
        "power_key",
        "",
    ),
    (HouseholdInput, _SITE, "role", "grid"),
]

ADAPTER_ASSIGNMENTS: list[tuple[type[BaseModel], dict[str, Any], str, Any]] = [
    (NodeREDAdapterCommonSettings, {}, "host", "localhost"),
    (NodeREDAdapterCommonSettings, {}, "host", "bad host"),
    (NodeREDAdapterCommonSettings, {}, "host", "example"),
    (NodeREDAdapterCommonSettings, {}, "host", EnergyChartsBiddingZones.AT),
    *[(NodeREDAdapterCommonSettings, {}, "host", host) for host in _ENUM_HOSTS],
    (NodeREDAdapterCommonSettings, {}, "port", 80),
    (MQTTAdapterCommonSettings, {}, "host", "broker.example"),
    (MQTTAdapterCommonSettings, {}, "host", "http://broker"),
    (MQTTAdapterCommonSettings, {}, "port", 70000),
    (MQTTAdapterCommonSettings, {}, "base_topic", "eos/#"),
    (AdapterCommonSettings, {}, "provider", ["NodeRED"]),
    (AdapterCommonSettings, {}, "provider", ["x"]),
    (AdapterCommonSettings, {}, "providers", []),
    (HomeAssistantAdapterCommonSettings, {}, "solution_entity_ids", ["sensor.eos_a"]),
    (HomeAssistantAdapterCommonSettings, {}, "solution_entity_ids", ["a"]),
    (HomeAssistantAdapterCommonSettings, {}, "homeassistant_entity_ids", []),
]


def _reused_dump_data() -> HouseholdSettings:
    """Return a household whose input key was set to an int.

    The dumps of the reference write the int and warn
    (``PydanticSerializationUnexpectedValue``).
    """
    household = HouseholdSettings.model_validate({"topology": "direct", "inputs": [_SITE]})
    household.inputs[0].key = 17  # type: ignore[assignment]
    return household


MEASUREMENT_DUMP_DATA: list[tuple[type[BaseModel], Any]] = [
    (HouseholdSettings, {"topology": "direct", "inputs": [_SITE]}),
    (HouseholdSettings, _reused_dump_data()),
    (MeasurementChannelSettings, _POWER),
    (MeasurementCommonSettings, {}),
    (
        MeasurementCommonSettings,
        {
            "channels": {"b": _METER, "site": _POWER},
            "load_emr_keys": ["b", "a"],
            "household": {"topology": "direct", "inputs": [_SITE]},
        },
    ),
    (BatteryCapacityEstimationSettings, {"power_key": "p", "positive_power": "charging"}),
]

ADAPTER_DUMP_DATA: list[tuple[type[BaseModel], dict[str, Any]]] = [
    (HomeAssistantAdapterCommonSettings, {}),
    (HomeAssistantAdapterCommonSettings, {"solution_entity_ids": ["sensor.eos_x"]}),
    (NodeREDAdapterCommonSettings, {}),
    (NodeREDAdapterCommonSettings, {"host": "localhost", "port": None}),
    (MQTTAdapterCommonSettings, {}),
    (MQTTAdapterCommonSettings, {"host": "broker", "password": "stand-in", "device_ids": ["b"]}),
    (AdapterCommonSettings, {}),
    (AdapterCommonSettings, {"provider": ["NodeRED"]}),
]

DUMP_OPTIONS: list[dict[str, Any]] = [
    {},
    {"mode": "json"},
    {"by_alias": True},
    {"exclude_unset": True},
    {"exclude_defaults": True},
    {"exclude_none": True},
    {"include_computed_fields": False},
    {"exclude_computed_fields": False, "include_computed_fields": False},
    {"mode": "json", "exclude_defaults": True, "exclude_none": True},
    {"indent": 2},
]


def _valid_data(cls: type[BaseModel], inputs: list[tuple[str, Any]]) -> dict[str, Any] | None:
    """Return ``{}`` or the first labelled dict input that validates, ``None`` without one."""
    candidates: list[dict[str, Any]] = [{}]
    candidates += [data for _, data in inputs if isinstance(data, dict)]
    for data in candidates:
        try:
            cls.model_validate(data)
        except ValidationError:
            continue
        return data
    return None


def _config_assignments(
    models: list[type[BaseModel]], inputs: dict[type[BaseModel], list[tuple[str, Any]]]
) -> list[tuple[type[BaseModel], dict[str, Any], str, Any]]:
    """Assignment of ``"a"`` to ``config`` of an instance of every model.

    ``config`` is the class variable ``ClassVar[Any]`` of ``SettingsBaseModel``: pydantic
    raises ``AttributeError`` ("'config' is a ClassVar of ..."); of the plain household
    models it is an unknown attribute.
    """
    assignments = []
    for cls in models:
        data = _valid_data(cls, inputs[cls])
        if data is not None:
            assignments.append((cls, data, "config", "a"))
    return assignments


def _step_cases(
    group: str,
    models: list[type[BaseModel]],
    inputs: dict[type[BaseModel], list[tuple[str, Any]]],
    assignments: list[tuple[type[BaseModel], dict[str, Any], str, Any]],
    dump_data: list[tuple[type[BaseModel], dict[str, Any]]],
    extra_field_values: Callable[[type[BaseModel]], list[Any]],
) -> list[Case]:
    """Return the cases of one step: validate, validate_field, assign, dump, describe."""
    validate_case = Case(
        f"providersettings/{group}/validate",
        validate,
        "model_validate and model_validate_json of labelled inputs that reach every "
        "validator: provider ids, file paths, enum values, constraints, nested models.",
    )
    for cls in models:
        _calls(validate_case, cls, inputs[cls])
    field_case = Case(
        f"providersettings/{group}/validate_field",
        validate_field,
        "Each field validated alone with values of every JSON type and the strings an "
        "environment variable gives, Python and JSON input: the field or the errors.",
    )
    for cls in models:
        _field_calls(field_case, cls, FIELD_VALUES + extra_field_values(cls))
    assign_case = Case(
        f"providersettings/{group}/assign",
        assign,
        "Assignment with validate_assignment: validators, nested models, computed fields "
        "and unknown attributes.",
    )
    for cls, data, field, value in assignments + _config_assignments(models, inputs):
        assign_case.call(
            f"{cls.__name__} {field}={value!r}" + (f" on {data!r}" if data else ""),
            cls.__name__,
            encode(data),
            field,
            encode(value),
        )
    dump_case = Case(
        f"providersettings/{group}/dump",
        dump,
        "The overridden model_dump and model_dump_json of PydanticBaseModel with the options "
        "callers pass: mode, by_alias, exclude_unset, exclude_defaults, exclude_none, "
        "include_computed_fields, indent.",
    )
    for index, (cls, data) in enumerate(dump_data):
        for option in DUMP_OPTIONS:
            dump_case.call(
                f"{cls.__name__} #{index} {option!r}", cls.__name__, encode(data), option
            )
    describe_case = Case(
        f"providersettings/{group}/describe",
        describe,
        "model_fields and model_computed_fields of each model: defaults, factories, "
        "constraints, descriptions, examples and json_schema_extra, validators by name.",
    )
    for cls in models:
        describe_case.call(cls.__name__, cls.__name__)
    return [validate_case, field_case, assign_case, dump_case, describe_case]


def _price_field_values(cls: type[BaseModel]) -> list[Any]:
    """Return the values beyond ``FIELD_VALUES`` for the fields of a price model."""
    if "import_file_path" in cls.model_fields:
        return ["/etc/passwd", "/nonexistent"]
    if "bidding_zone" in cls.model_fields:
        return ["AT", "IT-NORTH"]
    if "provider" in cls.model_fields:
        return prediction_provider_ids(ElecPriceProvider)[:1] + ["FeedInTariffFixed"]
    return []


def _load_weather_field_values(cls: type[BaseModel]) -> list[Any]:
    """Return the values beyond ``FIELD_VALUES`` for the fields of a load or weather model."""
    if "import_file_path" in cls.model_fields:
        return ["/etc/passwd", "/nonexistent"]
    if "provider" in cls.model_fields:
        return ["LoadAkkudoktor", "WeatherImport", "BrightSky"]
    if "site_id" in cls.model_fields:
        return ["12", "1e3", 12.0, 10**20]
    if "loadakkudoktor_year_energy_kwh" in cls.model_fields:
        return ["1e3", "-inf", 10**400, "0x10"]
    return []


def _pv_field_values(cls: type[BaseModel]) -> list[Any]:
    """Return the values beyond ``FIELD_VALUES`` for the fields of a PV forecast model."""
    fields = cls.model_fields
    if "import_file_path" in fields:
        return ["/etc/passwd", "/nonexistent"]
    if "planes" in fields:
        return ["PVForecastAkkudoktor", _LEGACY, [{}], [{"trackingtype": 2}], {"backend": "local"}]
    if "transposition_model" in fields:
        return ["local", 15, 60, "60", "perez", "icon_d2", ["icon_d2"], 0.5, 90, "auto"]
    if "mountingplace" in fields:
        return ["free", "crystSi", 2, 90.0, [1, 2], "soc"]
    if "value_unit" in fields:
        return ["W", "kW"]
    return [7, "k"]


def _prediction_field_values(cls: type[BaseModel]) -> list[Any]:
    """Return the values beyond ``FIELD_VALUES`` for the general and presence settings."""
    if "zones" in cls.model_fields:
        return ["PresenceHistory", {"a": _ZONE}, [_ABSENCE], 56, 0.25, 3600]
    if "measurement_key" in cls.model_fields:
        return ["pir", [["01:00", "03:00"]]]
    if "start" in cls.model_fields:
        return [_ABSENCE["start"], ["a", "b"]]
    return [48, "48"]


def _measurement_field_values(cls: type[BaseModel]) -> list[Any]:
    """Return the values beyond ``FIELD_VALUES`` for the measurement settings."""
    fields = cls.model_fields
    if "channels" in fields:
        return [{"pv": _POWER}, {"": _METER}, {"config": _METER}, ["pv"], 86400, 604801]
    if "quantity" in fields:
        return ["power", "kWh", "hold", 60, "start"]
    if "inputs" in fields:
        return ["direct", [_SITE]]
    if "polarity" in fields:
        return ["site", "ev"]
    return ["charging", "battery_dc", 20, 744]


def _adapter_field_values(cls: type[BaseModel]) -> list[Any]:
    """Return the values beyond ``FIELD_VALUES`` for the adapter settings."""
    fields = cls.model_fields
    if "host" in fields:
        return ["127.0.0.1", "localhost", "::1", 1880, 49152, "a b"]
    if "provider" in fields:
        return [["HomeAssistant"], ["x"], {"port": 1024}]
    return [["sensor.eos_a"], ["b"], {"a": "sensor.b"}]


def _computed_case() -> Case:
    """``computed`` of every model with computed fields: the default and the dump data."""
    case = Case(
        "providersettings/computed",
        computed,
        "Each computed field of a validated instance on its own: the provider lists of the "
        "common settings, the plane lists, the measurement keys, the adapter entity ids.",
    )
    dump_data = (
        PRICE_DUMP_DATA
        + LOAD_WEATHER_DUMP_DATA
        + PV_DUMP_DATA
        + PREDICTION_DUMP_DATA
        + MEASUREMENT_DUMP_DATA
        + ADAPTER_DUMP_DATA
    )
    for name, cls in MODELS.items():
        if not cls.model_computed_fields:
            continue
        inputs: list[dict[str, Any]] = [{}]
        inputs += [data for other, data in dump_data if other is cls and data]
        for index, data in enumerate(inputs):
            case.call(f"{name} #{index}", name, encode(data))
    return case


_LEGACY = "PVForecastAkkudoktorLocal"

NORMALIZE_INPUTS: list[tuple[str, Any]] = [
    ("not a dict", "x"),
    ("none", None),
    ("empty", {}),
    ("current only", {"akkudoktor": {"backend": "local"}}),
    ("other provider settings", {"provider_settings": {"PVForecastVrm": {"x": 1}}}),
    ("legacy empty", {"provider_settings": {_LEGACY: {}}}),
    ("legacy none", {"provider_settings": {_LEGACY: None}}),
    ("legacy not a dict", {"provider_settings": {_LEGACY: 5}}),
    (
        "legacy and others",
        {"provider_settings": {"PVForecastVrm": {"x": 1}, _LEGACY: {"a": 1}, "y": None}},
    ),
    ("legacy selected", {"provider": _LEGACY}),
    ("legacy selected settings not a dict", {"provider": _LEGACY, "provider_settings": [1]}),
    ("current not a dict", {"provider": _LEGACY, "akkudoktor": 5}),
    ("current not a dict unselected", {"provider_settings": {_LEGACY: {}}, "akkudoktor": []}),
    (
        "current wins",
        {
            "akkudoktor": {"backend": "remote", "b": 2},
            "provider_settings": {_LEGACY: {"backend": "local", "a": 1, "b": 1}, "Other": 1},
            "provider": _LEGACY,
            "planes": [],
        },
    ),
    ("selected current backend", {"provider": _LEGACY, "akkudoktor": {"backend": "remote"}}),
    ("other provider", {"provider": "PVForecastAkkudoktor", "provider_settings": {_LEGACY: {}}}),
    ("non-str keys", {"provider_settings": {_LEGACY: {1: "a"}, 2: "b"}}),
]


def _normalize_case() -> Case:
    """``normalize_akkudoktor_settings`` called directly, legacy entries among others."""
    case = Case(
        "providersettings/pv/normalize",
        normalize,
        "normalize_akkudoktor_settings of legacy and current PV settings, with other "
        "provider entries next to the legacy one: the migrated dict or the ValueError.",
    )
    for label, data in NORMALIZE_INPUTS:
        case.call(label, encode(data))
    return case


def _unformatted_case() -> Case:
    """Return the case of household values that ``repr`` cannot write.

    ``10**4400``, the same in a one-tuple, and 1 in 10,000 one-tuples, as key, branch,
    role and topology.
    """
    case = Case(
        "providersettings/measurement/unformatted",
        unformatted,
        "Household fields set to values whose repr raises (past 4300 digits, nested past "
        "the recursion limit); the class of an exception without a str() is kept.",
    )
    for model in ("HouseholdSettings", "MeasurementCommonSettings"):
        for field in ("key", "branch", "role", "topology"):
            for exponent, tuples in ((4400, 0), (4400, 1), (0, 10_000)):
                label = f"{model} {field}=10**{exponent} in {tuples} tuples"
                case.call(label, model, field, exponent, tuples)
    return case


def _power_cases() -> list[Case]:
    """``resolution_minutes`` set to ints of more than 4300 digits, by their exponent.

    ``validate_resolution`` formats the value with ``str()``, which raises ``ValueError``
    past 4300 digits (the sign not counted): the message of that error is the message of
    the validation error. 10**4299 has 4300 digits and is formatted.
    """
    validate_case = Case(
        "providersettings/pv/validate_power",
        validate_power,
        "model_validate of {field: sign * 10**exponent}: ints at and past the 4300 digits "
        "str() formats.",
    )
    assign_case = Case(
        "providersettings/pv/assign_power",
        assign_power,
        "Assignment of sign * 10**exponent to a field of a default instance.",
    )
    for cls in (
        PVForecastAkkudoktorLocalCommonSettings,
        PVForecastAdaptiveAkkudoktorCommonSettings,
    ):
        for exponent in (4299, 4300, 4400):
            for sign in (1, -1):
                label = f"{cls.__name__} resolution_minutes={sign} * 10**{exponent}"
                arguments = (cls.__name__, "resolution_minutes", exponent, sign)
                validate_case.call(label, *arguments)
                assign_case.call(label, *arguments)
    return [validate_case, assign_case]


def _initialized_cases() -> list[Case]:
    """The outcomes with initialized singletons, each recorded in a child process."""
    attributes = Case(
        "providersettings/initialized_record_attributes",
        initialized,
        "record_attribute of keys whose answer depends on the singletons, and the "
        "validation of a channel of that key, once get_config and get_ems are initialized: "
        "config and ems are attributes then (a value_error), not a RuntimeError.",
    )
    attributes.call("record attributes", "record attributes")
    runtime = Case(
        "providersettings/initialized_homeassistant",
        initialized,
        "The computed fields of HomeAssistantAdapterCommonSettings against the real adapter, "
        "offline: no runtime state, stand-in entity states, solution columns and plan "
        "resources, and a provider HomeAssistant that is no HomeAssistantAdapter.",
    )
    for scenario in HOMEASSISTANT_SCENARIOS:
        runtime.call(scenario, scenario)
    return [attributes, runtime]


def _record_attribute_case() -> Case:
    """``record_attribute`` of every name ``hasattr`` can find on ``DataRecord``.

    The names of ``dir(DataRecord)`` and of its metaclass, the fields, and the channel
    keys of the cases: the Rust stand-in of the seam answers from these calls, ``False``
    for any other name (``hasattr`` of a pydantic model class finds no name outside
    ``dir`` but private attributes, which start with ``_``).
    """
    case = Case(
        "providersettings/record_attribute",
        record_attribute,
        "hasattr(DataRecord, key) or key in DataRecord.model_fields for every name of "
        "dir(DataRecord), of its metaclass and of its fields, and the channel keys of the "
        "cases: the answers of the Rust stand-in of that seam.",
    )
    extra = {"pv", "pv_power", "site", "x", "_a", "", "sample_quality", "ems_start_datetime"}
    names = set(dir(DataRecord)) | set(dir(type(DataRecord))) | set(DataRecord.model_fields)
    for key in sorted(names | extra):
        case.call(repr(key), key)
    return case


def _adapter_provider_ids_case() -> Case:
    case = Case(
        "providersettings/adapter_provider_ids",
        adapter_provider_ids,
        "The ids of adapter_providers(), which the Rust stand-in of that seam returns.",
    )
    case.call("ids")
    return case


def _provider_ids_case() -> Case:
    case = Case(
        "providersettings/provider_ids",
        provider_ids,
        "prediction_provider_ids of each provider base class: the provider ids the settings "
        "validate against, which the Rust stand-in of that seam returns.",
    )
    for kind in PROVIDER_KINDS:
        case.call(kind, kind)
    return case


def record() -> list[Case]:
    """Record the cases of the provider settings."""
    # Preserve the naive or offset-aware wall time in Python-mode dumps.
    register_ext(
        type(PresenceAbsence.model_validate({"start": "2026-01-01"}).start),
        "datetime",
        lambda value: [str(value)],
        lambda text: PresenceAbsence.model_validate({"start": text}).start,
    )
    with _offline():
        adapter_cases = _step_cases(
            "adapter",
            ADAPTER_MODELS,
            ADAPTER_INPUTS,
            ADAPTER_ASSIGNMENTS,
            ADAPTER_DUMP_DATA,
            _adapter_field_values,
        )
        computed_case = _computed_case()
    return [
        _provider_ids_case(),
        *_step_cases(
            "price",
            PRICE_MODELS,
            PRICE_INPUTS,
            PRICE_ASSIGNMENTS,
            PRICE_DUMP_DATA,
            _price_field_values,
        ),
        *_step_cases(
            "loadweather",
            LOAD_WEATHER_MODELS,
            LOAD_WEATHER_INPUTS,
            LOAD_WEATHER_ASSIGNMENTS,
            LOAD_WEATHER_DUMP_DATA,
            _load_weather_field_values,
        ),
        *_step_cases(
            "pv",
            PV_MODELS,
            PV_INPUTS,
            PV_ASSIGNMENTS,
            PV_DUMP_DATA,
            _pv_field_values,
        ),
        *_power_cases(),
        _unformatted_case(),
        _normalize_case(),
        *_step_cases(
            "prediction",
            PREDICTION_MODELS,
            PREDICTION_INPUTS,
            PREDICTION_ASSIGNMENTS,
            PREDICTION_DUMP_DATA,
            _prediction_field_values,
        ),
        *_step_cases(
            "measurement",
            MEASUREMENT_MODELS,
            MEASUREMENT_INPUTS,
            MEASUREMENT_ASSIGNMENTS,
            MEASUREMENT_DUMP_DATA,
            _measurement_field_values,
        ),
        _record_attribute_case(),
        *_initialized_cases(),
        _adapter_provider_ids_case(),
        *adapter_cases,
        _idna_case(),
        computed_case,
    ]


if __name__ == "__main__":
    print(json.dumps(_initialized_outcome(sys.argv[1])))  # noqa: T201 - read by the parent
