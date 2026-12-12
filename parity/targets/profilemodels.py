"""Golden cases of the pydantic models of the device profile documents.

``rust/crates/eos-profile`` declares the document models of
``akkudoktoreos.devices.profile`` on ``eos-pydantic`` and replays what pydantic does with
them: accepted documents, the errors of refused ones (every field validator and model
validator, constraints, extra keys, strict JSON), assignment and the dumps, and the field
descriptions of every class. Values are passed and returned in the tagged form of
``parity/pydanticcodec.py``; the calls use pydantic's own ``BaseModel.model_dump`` and
``model_dump_json`` (the overrides of ``core/pydantic.py`` are the case ``save`` of the
store target).
"""

import enum
import json
from typing import Any

from pydantic import BaseModel, ValidationError

from akkudoktoreos.devices.profile.batteryprofile import (
    Axes,
    BatteryProfileSettings,
    ChargeDischargeLimitMap,
    EfficiencyCurve,
    HardCutoffs,
    Units,
)
from akkudoktoreos.devices.profile.batteryprofileruntime import Interpolation
from akkudoktoreos.devices.profile.inverterprofile import (
    InverterEfficiencyCurve,
    InverterProfileSettings,
    PowerDeratingCurve,
)
from akkudoktoreos.devices.profile.profilecurve import CurveInterpolation, OutOfRangeBehavior
from akkudoktoreos.devices.profile.profilestore import ProfileEntry
from parity.case import Case
from parity.pydanticcodec import decode, encode, error_outcome, instance_outcome
from parity.targets.pydanticmodels import CONFIG_DEFAULTS, _computed_description, _field_description

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        Units,
        EfficiencyCurve,
        Axes,
        ChargeDischargeLimitMap,
        HardCutoffs,
        BatteryProfileSettings,
        InverterEfficiencyCurve,
        PowerDeratingCurve,
        InverterProfileSettings,
        ProfileEntry,
    )
}


class Level(enum.IntEnum):
    """An int enum, for keys and values of ``model_dump_json_text``."""

    X = 7


class Color(enum.Enum):
    """A plain enum, for keys and values of ``model_dump_json_text``."""

    RED = 1


ENUMS: dict[str, type[enum.Enum]] = {
    "CurveInterpolation": CurveInterpolation,
    "OutOfRangeBehavior": OutOfRangeBehavior,
    "Interpolation": Interpolation,
    "Level": Level,
    "Color": Color,
}


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate`` of the decoded value) or ``json``
    (``model_validate_json`` of the text ``data``).
    """
    cls = MODELS[model]
    try:
        if kind == "python":
            instance = cls.model_validate(decode(data, ENUMS, MODELS))
        else:
            instance = cls.model_validate_json(data)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance)}


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate the JSON text ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate_json(data)
    try:
        setattr(instance, field, decode(value, ENUMS, MODELS))
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance)}


def dump(model: str, data: str, indent: Any) -> dict[str, Any]:
    """Validate the JSON text ``data``, then return both dumps of pydantic."""
    instance = MODELS[model].model_validate_json(data)
    return {
        "python": encode(BaseModel.model_dump(instance)),
        "json_mode": encode(BaseModel.model_dump(instance, mode="json")),
        "json": BaseModel.model_dump_json(instance, indent=indent),
    }


def model_dump_json_text(value: Any, indent: Any) -> str:
    """Return ``json.dumps(value, indent=indent, default=str)``.

    This is the text that ``PydanticBaseModel.model_dump_json`` (``core/pydantic.py``)
    makes of ``model_dump()``. ``value`` and ``indent`` are in the tagged form, so that keys of any type and an
    indent beyond 64 bits with a sign can be passed.
    """
    return json.dumps(
        decode(value, ENUMS, MODELS), indent=decode(indent, ENUMS, MODELS), default=str
    )


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` and its configuration."""
    cls = MODELS[model]
    model_config: dict[str, Any] = dict(cls.model_config)
    config = {
        key: encode(model_config[key])
        for key, default in CONFIG_DEFAULTS.items()
        if model_config.get(key, default) != default
    }
    return {
        "fields": [_field_description(name, info) for name, info in cls.model_fields.items()],
        "computed": [
            _computed_description(name, info) for name, info in cls.model_computed_fields.items()
        ],
        "config": config,
    }


# ---------------------------------------------------------------------------------------
# Documents
# ---------------------------------------------------------------------------------------

CURVE = {"c_rate": [0.1, 0.5, 1.0], "efficiency": [0.9, 0.95, 0.92]}
AXES = {"temperature_degC": [0.0, 10.0, 25.0], "soc_percent": [0.0, 50.0, 100.0]}
GRID = {"values": [[0.1, 0.2, 0.3], [0.4, 0.5, 0.6], [0.7, 0.8, 0.9]]}
CUTOFFS = {
    "charge_allowed_below_degC": -2.0,
    "charge_allowed_above_degC": 27.5,
    "discharge_allowed_below_degC": -4.5,
    "discharge_allowed_above_degC": 30.0,
}
BATTERY: dict[str, Any] = {
    "battery_model": "small",
    "technical_min_soc_percent": 5.0,
    "technical_max_soc_percent": 95.0,
    "units": {"limit": "C-rate"},
    "axes": AXES,
    "charge_limit_crate": GRID,
    "discharge_limit_crate": GRID,
    "charge_efficiency": CURVE,
    "discharge_efficiency": CURVE,
    "hard_cutoffs": CUTOFFS,
}
FULL_BATTERY: dict[str, Any] = {
    **BATTERY,
    "schema_version": "1.0",
    "chemistry": "LFP",
    "nominal_voltage_v": 51.2,
    "nominal_capacity_wh": 10240.0,
    "max_charge_power_w": 5000,
    "max_discharge_power_w": 6000.5,
    "full_charge_interval_days": 21,
    "full_charge_detect_percentage": 98.0,
    "interpolation": "nearest",
    "out_of_range_behavior": "reject",
    "units": {"temperature": "degC", "soc": "percent", "limit": "A"},
}
INVERTER_CURVE = {"load_fraction": [0.05, 0.5, 1.0], "efficiency": [0.9, 0.97, 0.96]}
DERATING = {"temperature_degC": [45.0, 60.0], "power_fraction": [1.0, 0.5]}
INVERTER: dict[str, Any] = {
    "inverter_model": "inv",
    "dc_to_ac_efficiency": INVERTER_CURVE,
    "ac_to_dc_efficiency": INVERTER_CURVE,
}


def _with(base: dict[str, Any], **changes: Any) -> dict[str, Any]:
    return {**base, **changes}


def _validate_case() -> Case:
    """Return the case of ``validate``: valid and refused documents of every model."""
    case = Case(
        "profile/models/validate",
        validate,
        "model_validate and model_validate_json of the profile documents: defaults, every "
        "validator and constraint passing and failing, extra keys, wrong types, NaN and "
        "infinity in JSON, shapes of the limit maps that do not match the axes.",
    )
    inputs: list[tuple[str, str, Any]] = [
        ("Units", "defaults", {"limit": "W"}),
        ("Units", "all", {"temperature": "degC", "soc": "percent", "limit": "A"}),
        ("Units", "bad literal", {"temperature": "K", "limit": "kW"}),
        ("Units", "missing", {}),
        ("Units", "extra", {"limit": "W", "volts": 1}),
        ("EfficiencyCurve", "defaults", CURVE),
        (
            "EfficiencyCurve",
            "enums",
            _with(CURVE, interpolation="none", out_of_range_behavior="reject"),
        ),
        ("EfficiencyCurve", "negative", _with(CURVE, c_rate=[-0.1, 0.5, 1.0])),
        ("EfficiencyCurve", "equal", _with(CURVE, c_rate=[0.1, 0.1, 1.0])),
        ("EfficiencyCurve", "efficiency zero", _with(CURVE, efficiency=[0.0, 0.9, 1.0])),
        ("EfficiencyCurve", "efficiency above one", _with(CURVE, efficiency=[0.9, 1.1, 1.0])),
        ("EfficiencyCurve", "lengths", _with(CURVE, efficiency=[0.9, 0.95])),
        ("EfficiencyCurve", "one point", {"c_rate": [0.1], "efficiency": [0.9]}),
        ("EfficiencyCurve", "bad enum", _with(CURVE, interpolation="cubic")),
        ("EfficiencyCurve", "ints", {"c_rate": [0, 1], "efficiency": [1, 1]}),
        ("Axes", "valid", AXES),
        ("Axes", "falling temperatures", _with(AXES, temperature_degC=[10.0, 0.0])),
        ("Axes", "falling SOC", _with(AXES, soc_percent=[50.0, 10.0])),
        ("Axes", "SOC above 100", _with(AXES, soc_percent=[0.0, 100.5])),
        (
            "Axes",
            "SOC below 0 and falling temperatures",
            {"temperature_degC": [1.0, 1.0], "soc_percent": [-1.0, 5.0]},
        ),
        ("Axes", "short", {"temperature_degC": [1.0], "soc_percent": []}),
        ("ChargeDischargeLimitMap", "valid", GRID),
        ("ChargeDischargeLimitMap", "negative", {"values": [[0.0, 1.0], [0.5, -0.25]]}),
        ("ChargeDischargeLimitMap", "one row", {"values": [[0.0, 1.0]]}),
        ("ChargeDischargeLimitMap", "not a grid", {"values": [1.0, [2.0]]}),
        ("HardCutoffs", "valid", CUTOFFS),
        ("HardCutoffs", "charge equal", _with(CUTOFFS, charge_allowed_below_degC=27.5)),
        ("HardCutoffs", "discharge reversed", _with(CUTOFFS, discharge_allowed_below_degC=31.0)),
        ("HardCutoffs", "missing", {"description": "x"}),
        ("BatteryProfileSettings", "minimal", BATTERY),
        ("BatteryProfileSettings", "full", FULL_BATTERY),
        ("BatteryProfileSettings", "current without voltage", _with(BATTERY, units={"limit": "A"})),
        (
            "BatteryProfileSettings",
            "rows",
            _with(BATTERY, charge_limit_crate={"values": [[0.1, 0.2, 0.3], [0.4, 0.5, 0.6]]}),
        ),
        (
            "BatteryProfileSettings",
            "columns",
            _with(
                BATTERY,
                discharge_limit_crate={"values": [[0.1, 0.2, 0.3], [0.4, 0.5], [0.7, 0.8, 0.9]]},
            ),
        ),
        ("BatteryProfileSettings", "SOC bounds", _with(BATTERY, technical_min_soc_percent=95.0)),
        (
            "BatteryProfileSettings",
            "SOC bounds and rows",
            _with(
                BATTERY,
                technical_min_soc_percent=96.0,
                charge_limit_crate={"values": [[1.0, 1.0, 1.0]] * 4},
            ),
        ),
        (
            "BatteryProfileSettings",
            "constraints",
            _with(
                BATTERY,
                nominal_voltage_v=0,
                nominal_capacity_wh=-1.0,
                max_charge_power_w=0.0,
                technical_max_soc_percent=100.5,
                full_charge_detect_percentage=0,
                full_charge_interval_days=0,
            ),
        ),
        ("BatteryProfileSettings", "empty model", _with(BATTERY, battery_model="")),
        (
            "BatteryProfileSettings",
            "fractional percentage",
            _with(BATTERY, full_charge_detect_percentage=98.5),
        ),
        ("BatteryProfileSettings", "misspelled key", _with(BATTERY, nominal_capacity_kwh=10.0)),
        (
            "BatteryProfileSettings",
            "nested errors",
            _with(
                BATTERY,
                axes={"temperature_degC": [1.0, 0.0], "soc_percent": [0.0, 101.0]},
                hard_cutoffs={},
            ),
        ),
        (
            "BatteryProfileSettings",
            "enum members",
            _with(
                BATTERY,
                interpolation=Interpolation.NONE,
                out_of_range_behavior=OutOfRangeBehavior.REJECT,
            ),
        ),
        ("InverterEfficiencyCurve", "valid", INVERTER_CURVE),
        (
            "InverterEfficiencyCurve",
            "negative",
            _with(INVERTER_CURVE, load_fraction=[-0.1, 1.0, 2.0]),
        ),
        (
            "InverterEfficiencyCurve",
            "falling",
            _with(INVERTER_CURVE, load_fraction=[0.5, 0.1, 1.0]),
        ),
        ("InverterEfficiencyCurve", "lengths", _with(INVERTER_CURVE, efficiency=[0.9, 0.97])),
        (
            "InverterEfficiencyCurve",
            "efficiency zero",
            _with(INVERTER_CURVE, efficiency=[0.0, 0.97, 0.96]),
        ),
        ("PowerDeratingCurve", "valid", DERATING),
        ("PowerDeratingCurve", "fraction above one", _with(DERATING, power_fraction=[1.5, 0.5])),
        ("PowerDeratingCurve", "falling", _with(DERATING, temperature_degC=[60.0, 45.0])),
        ("PowerDeratingCurve", "lengths", _with(DERATING, power_fraction=[1.0, 0.5, 0.0])),
        ("InverterProfileSettings", "minimal", INVERTER),
        (
            "InverterProfileSettings",
            "full",
            _with(
                INVERTER,
                schema_version="2",
                nominal_power_w=10000,
                max_ac_charge_power_w=5000.5,
                ac_charge_limits_total_charge=True,
                power_derating=DERATING,
            ),
        ),
        (
            "InverterProfileSettings",
            "constraints",
            _with(INVERTER, nominal_power_w=0.0, max_ac_charge_power_w=-1),
        ),
        (
            "InverterProfileSettings",
            "nested",
            _with(
                INVERTER,
                dc_to_ac_efficiency={"load_fraction": [0.1]},
                power_derating={"temperature_degC": [1.0, 2.0], "power_fraction": [2.0, 0.0]},
            ),
        ),
        ("InverterProfileSettings", "extra", _with(INVERTER, nominal_power_kw=10)),
        ("ProfileEntry", "user", {"name": "generic-lfp", "source": "user", "packaged": True}),
        ("ProfileEntry", "bad source", {"name": 1, "source": "system", "packaged": "maybe"}),
    ]
    for model, label, data in inputs:
        case.call(f"{model} {label}", model, encode(data), "python")
    texts: list[tuple[str, str, str]] = [
        ("BatteryProfileSettings", "json minimal", json.dumps(BATTERY)),
        ("BatteryProfileSettings", "json full", json.dumps(FULL_BATTERY, indent=2)),
        (
            "BatteryProfileSettings",
            "json NaN axis",
            json.dumps(
                _with(
                    BATTERY,
                    axes={
                        "temperature_degC": [float("nan"), 1.0],
                        "soc_percent": [0.0, float("nan")],
                    },
                    charge_limit_crate={"values": [[1.0, 1.0], [1.0, 1.0]]},
                    discharge_limit_crate={"values": [[1.0, 1.0], [1.0, 1.0]]},
                )
            ),
        ),
        (
            "BatteryProfileSettings",
            "json infinite capacity",
            json.dumps(
                _with(
                    BATTERY,
                    nominal_capacity_wh=float("inf"),
                    nominal_voltage_v=float("inf"),
                    full_charge_interval_days=float("nan"),
                )
            ),
        ),
        (
            "BatteryProfileSettings",
            "json NaN cutoffs",
            json.dumps(
                _with(BATTERY, hard_cutoffs=_with(CUTOFFS, charge_allowed_below_degC=float("nan")))
            ),
        ),
        ("BatteryProfileSettings", "json null required", json.dumps(_with(BATTERY, units=None))),
        ("BatteryProfileSettings", "json syntax", '{"battery_model": "x",\n  "units": }'),
        ("BatteryProfileSettings", "json not an object", "[1, 2]"),
        ("BatteryProfileSettings", "json empty", ""),
        ("BatteryProfileSettings", "json byte order mark", "﻿" + json.dumps(BATTERY)),
        (
            "BatteryProfileSettings",
            "json strings for numbers",
            json.dumps(
                _with(BATTERY, technical_min_soc_percent="5", full_charge_detect_percentage="99")
            ),
        ),
        ("InverterProfileSettings", "json minimal", json.dumps(INVERTER)),
        (
            "InverterProfileSettings",
            "json duplicate key",
            '{"inverter_model": "a", "inverter_model": "", "dc_to_ac_efficiency": {"load_fraction": [0, 1], "efficiency": [1, 1]}, "ac_to_dc_efficiency": {"load_fraction": [0, 1], "efficiency": [1, 1]}}',
        ),
    ]
    for model, label, text in texts:
        case.call(f"{model} {label}", model, text, "json")
    return case


def _assign_case() -> Case:
    """Return the case of ``assign``: validated assignment of the documents."""
    case = Case(
        "profile/models/assign",
        assign,
        "Assignment to fields of validated documents (validate_assignment of the mixin): "
        "accepted values, enum values, refused ones, and model validators that run again.",
    )
    battery = json.dumps(BATTERY)
    for label, field, value in [
        ("model", "battery_model", "other"),
        ("empty model", "battery_model", ""),
        ("interpolation", "interpolation", "none"),
        ("interpolation member", "interpolation", ["enum", "Interpolation", "NEAREST"]),
        ("bad interpolation", "interpolation", "cubic"),
        ("SOC bound", "technical_min_soc_percent", 99.0),
        ("voltage", "nominal_voltage_v", 48),
        ("units A", "units", {"limit": "A"}),
        ("unknown", "nominal_capacity_kwh", 1.0),
    ]:
        case.call(
            f"BatteryProfileSettings {label}",
            "BatteryProfileSettings",
            battery,
            field,
            encode(value),
        )
    curve = json.dumps(CURVE)
    for label, field, value in [
        ("c_rate", "c_rate", ["list", 0.2, 0.4]),
        ("bad c_rate", "c_rate", ["list", 0.4, 0.2, 0.1]),
        ("efficiency", "efficiency", ["list", 1.0, 0.5, 0.25]),
    ]:
        case.call(f"EfficiencyCurve {label}", "EfficiencyCurve", curve, field, value)
    inverter = json.dumps(INVERTER)
    case.call(
        "InverterProfileSettings power",
        "InverterProfileSettings",
        inverter,
        "nominal_power_w",
        -5.0,
    )
    case.call(
        "InverterProfileSettings derating",
        "InverterProfileSettings",
        inverter,
        "power_derating",
        encode(DERATING),
    )
    return case


def _dump_case() -> Case:
    """Return the case of ``dump``: pydantic's dumps of validated documents."""
    case = Case(
        "profile/models/dump",
        dump,
        "BaseModel.model_dump (python and json mode) and model_dump_json with and without "
        "indent: enum defaults, ints in float fields, NaN and infinity.",
    )
    documents = [
        ("BatteryProfileSettings", "minimal", json.dumps(BATTERY)),
        ("BatteryProfileSettings", "full", json.dumps(FULL_BATTERY)),
        (
            "BatteryProfileSettings",
            "infinite",
            json.dumps(
                _with(
                    BATTERY,
                    nominal_voltage_v=float("inf"),
                    hard_cutoffs=_with(CUTOFFS, charge_allowed_below_degC=float("nan")),
                )
            ),
        ),
        ("InverterProfileSettings", "minimal", json.dumps(INVERTER)),
        (
            "InverterProfileSettings",
            "full",
            json.dumps(_with(INVERTER, nominal_power_w=10000, power_derating=DERATING)),
        ),
        ("EfficiencyCurve", "defaults", json.dumps(CURVE)),
        (
            "ProfileEntry",
            "entry",
            json.dumps({"name": "a", "source": "package", "packaged": False}),
        ),
    ]
    for model, label, text in documents:
        for indent in (None, 2):
            case.call(f"{model} {label} indent {indent}", model, text, indent)
    return case


def _text_case() -> Case:
    """Return the case of ``model_dump_json_text``: ``json.dumps`` as the mixin calls it."""
    case = Case(
        "profile/models/model_dump_json_text",
        model_dump_json_text,
        "json.dumps(..., default=str) of the values model_dump returns: keys of every type "
        "(an int enum by its int, a str enum by its value, a plain enum refused), values of a "
        "plain enum by str(), and indents of 0, 2 and beyond an index-sized int (computed "
        "before anything is encoded, so a scalar raises too).",
    )
    values = [
        ("int enum key", {Level.X: False}),
        ("nested", [Level.X, {"a": [1, 2.5, None, True], "b": {}}, []]),
        (
            "keys of every type",
            {
                CurveInterpolation.LINEAR: 1,
                2: "two",
                2**70: "big",
                2.5: "f",
                True: "t",
                None: "n",
                float("nan"): 0,
            },
        ),
        ("plain enum key", {Color.RED: 1}),
        ("plain enum value", [Color.RED]),
        ("tuple key", {(1, 2): 1}),
        ("scalar", 0),
    ]
    for label, value in values:
        for indent in (None, 0, 2, 2**63, 2**64 - 1):
            case.call(f"{label} indent {indent}", encode(value), encode(indent))
    return case


def dump_json_power_of_ten(exponent: int, negative: bool, as_key: bool, as_enum: bool) -> str:
    """``json.dumps(value, default=str)`` of ``±10**exponent``.

    The int is a list item or (``as_key``) the key of a dict, as it is or (``as_enum``) the
    member of an ``IntEnum``. The target makes the int: the codec writes ints by ``str()``,
    which refuses more than 4300 digits too.
    """
    number = -(10**exponent) if negative else 10**exponent
    # mypy takes a functional IntEnum for a class only under a variable of its name.
    Huge: Any = enum.IntEnum("Huge", {"X": number})
    item: Any = Huge.X if as_enum else number
    return json.dumps({item: 0} if as_key else [item], default=str)


def _digits_case() -> Case:
    """Return the case of ``dump_json_power_of_ten``: the digit limit of int.__repr__."""
    case = Case(
        "profile/models/dump_json_power_of_ten",
        dump_json_power_of_ten,
        "json.dumps of ints of 4300 digits and more as items and keys, plain and as members "
        "of an IntEnum: int.__repr__ refuses more than sys.get_int_max_str_digits() digits "
        "(4300), the sign not counted.",
    )
    for exponent in (4299, 4300, 5000):
        for negative in (False, True):
            for as_key in (False, True):
                for as_enum in (False, True):
                    case.call(
                        f"10**{exponent} negative {negative} key {as_key} enum {as_enum}",
                        exponent,
                        negative,
                        as_key,
                        as_enum,
                    )
    return case


def _describe_case() -> Case:
    """Return the case of ``describe``: the field descriptions of every model."""
    case = Case(
        "profile/models/describe",
        describe,
        "model_fields and model_computed_fields of the profile document models: defaults, "
        "descriptions, examples and json_schema_extra, which the Rust declarations state too.",
    )
    for model in MODELS:
        case.call(model, model)
    return case


def record() -> list[Case]:
    """Record the cases of the profile document models."""
    return [
        _validate_case(),
        _assign_case(),
        _dump_case(),
        _text_case(),
        _digits_case(),
        _describe_case(),
    ]
