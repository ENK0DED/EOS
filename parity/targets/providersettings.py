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

import copy
import enum
import inspect
import json
import math
from collections.abc import Callable
from pathlib import Path
from typing import Any

from pydantic import BaseModel, ValidationError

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
from akkudoktoreos.prediction.prediction import prediction_provider_ids
from akkudoktoreos.prediction.weather import WeatherCommonSettings
from akkudoktoreos.prediction.weatherabc import WeatherProvider
from akkudoktoreos.prediction.weatherimport import WeatherImportCommonSettings
from parity.case import Case
from parity.pydanticcodec import attempt, decode, encode, error_outcome, instance_outcome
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

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls for cls in PRICE_MODELS + LOAD_WEATHER_MODELS
}
ENUMS: dict[str, type[enum.Enum]] = {
    "EnergyChartsBiddingZones": EnergyChartsBiddingZones,
}

# The provider base classes of ``prediction_provider_ids``.
PROVIDER_KINDS: dict[str, type] = {
    "ElecPriceProvider": ElecPriceProvider,
    "ElecFeeProvider": ElecFeeProvider,
    "FeedInTariffProvider": FeedInTariffProvider,
    "LoadProvider": LoadProvider,
    "WeatherProvider": WeatherProvider,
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
    Schema), and the fields again without the values of their factories.
    """
    cls = MODELS[model]
    description = describe_class(cls)
    # The fields without the values their factories build: a nested model that holds a
    # time window sequence differs in Rust until the date fields are ported, its
    # declaration does not.
    without = [{**copy.deepcopy(field), "factory": None} for field in description["fields"]]
    return {
        **description,
        "fields_without_factory_values": without,
        "doc": inspect.cleandoc(cls.__doc__ or ""),
    }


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
    """Record ``validate_field`` of every field of ``cls`` with each value, both kinds."""
    for field in cls.model_fields:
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
    for cls, data, field, value in assignments:
        assign_case.call(
            f"{cls.__name__} {field}={value!r}", cls.__name__, encode(data), field, encode(value)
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
    ]
