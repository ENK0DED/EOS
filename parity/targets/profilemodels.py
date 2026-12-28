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
from typing import Any, Optional

from pydantic import BaseModel, ValidationError

from akkudoktoreos.devices.profile.batteryprofile import (
    Axes,
    BatteryProfileSettings,
    ChargeDischargeLimitMap,
    EfficiencyCurve,
    HardCutoffs,
    Units,
)
from akkudoktoreos.devices.profile.batteryprofileruntime import BatteryProfile, Interpolation
from akkudoktoreos.devices.profile.inverterprofile import (
    InverterEfficiencyCurve,
    InverterProfile,
    InverterProfileSettings,
    PowerDeratingCurve,
)
from akkudoktoreos.devices.profile.profilecurve import CurveInterpolation, OutOfRangeBehavior
from akkudoktoreos.devices.profile.profilestore import ProfileDocument, ProfileEntry
from parity.case import Case
from parity.pydanticcodec import decode, encode, error_outcome, instance_outcome
from parity.targets.pydanticmodels import describe_class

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
    return {"ok": instance_outcome(instance, private=False)}


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate the JSON text ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate_json(data)
    try:
        setattr(instance, field, decode(value, ENUMS, MODELS))
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, private=False)}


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
    return describe_class(MODELS[model])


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
    "scale_efficiency_curves": True,
    "efficiency_reference_capacity_wh": 50000.0,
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
        *(
            (
                "BatteryProfileSettings",
                f"efficiency reference capacity {capacity!r}",
                _with(BATTERY, efficiency_reference_capacity_wh=capacity),
            )
            for capacity in (0, 0.5, 2**64)
        ),
        (
            "BatteryProfileSettings",
            "scaling as text",
            _with(BATTERY, scale_efficiency_curves="maybe"),
        ),
        *(
            (
                "InverterProfileSettings",
                f"standby {power!r}",
                _with(INVERTER, standby_power_w=power, scale_efficiency_curves=True),
            )
            for power in (0, 13.5, -0.5, float("inf"), float("nan"), None)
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
            json.dumps(
                _with(
                    INVERTER,
                    nominal_power_w=10000,
                    power_derating=DERATING,
                    standby_power_w=13,
                    scale_efficiency_curves=True,
                )
            ),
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


class OwnDocument(ProfileDocument[BatteryProfile]):
    """A subclass of a parametrized ``ProfileDocument``: a class of its own, no generic."""


# ``ProfileDocument`` (``Generic[CompiledT]``), the parametrized classes that exist once the
# package is imported (``ProfileDocument[Any]`` by the bound of ``DocumentT``), and a subclass
# of one of them.
GENERIC_CLASSES: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        ProfileDocument,
        ProfileDocument[BatteryProfile],
        ProfileDocument[InverterProfile],
        ProfileDocument[Any],
        OwnDocument,
    )
}


def generic_class(name: str) -> dict[str, Any]:
    """Return what a caller sees of the class ``name`` of the generic profile documents.

    Its names, module and ``repr``, the class it parametrizes, ``issubclass`` of every
    class of ``GENERIC_CLASSES`` and ``MODELS`` (in that order), and ``describe_class``.
    """
    cls = {**GENERIC_CLASSES, **MODELS}[name]
    origin = cls.__pydantic_generic_metadata__["origin"]
    return {
        "name": cls.__name__,
        "qualname": cls.__qualname__,
        "module": cls.__module__,
        "repr": repr(cls),
        "origin": None if origin is None else origin.__name__,
        "subclass_of": [
            other for other, base in {**GENERIC_CLASSES, **MODELS}.items() if issubclass(cls, base)
        ],
        "describe": describe_class(cls),
    }


def _generic_input(given: str, document: Optional[str]) -> Any:
    """Return the input named ``given``: an instance of a generic class, a document or a value.

    ``battery`` and ``inverter`` validate the JSON text ``document`` with the settings
    model of that kind, ``empty dict``, ``dict with a key`` and ``None`` are values.
    """
    if given in GENERIC_CLASSES:
        return GENERIC_CLASSES[given]()
    if given == "battery":
        return BatteryProfileSettings.model_validate_json(document or "")
    if given == "inverter":
        return InverterProfileSettings.model_validate_json(document or "")
    return {"empty dict": {}, "dict with a key": {"a": 1}, "None": None}[given]


def generic_validate(model: str, given: str, document: Optional[str]) -> dict[str, Any]:
    """Return ``model_validate`` of the input ``given`` by the generic class ``model``.

    ``type`` is the class of the result and ``same`` whether it is the input itself; an
    instance of a subclass is kept, one of the generic origin is validated again.
    """
    value = _generic_input(given, document)
    try:
        instance = GENERIC_CLASSES[model].model_validate(value)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {
        "type": type(instance).__name__,
        "same": instance is value,
        "ok": instance_outcome(instance, private=False),
    }


def generic_equal(left: str, right: str, document: Optional[str]) -> bool:
    """Return ``==`` of the inputs ``left`` and ``right`` (see ``_generic_input``)."""
    if left in ("battery", "inverter") and right in ("battery", "inverter"):
        raise ValueError("one document per call")
    return bool(_generic_input(left, document) == _generic_input(right, document))


def _generic_cases() -> list[Case]:
    """Return the cases of the generic ``ProfileDocument`` and its parametrized classes."""
    classes = Case(
        "profile/models/generic_class",
        generic_class,
        "ProfileDocument(BaseModel, Generic[CompiledT]) and its parametrized classes "
        "ProfileDocument[BatteryProfile], [InverterProfile] and [Any]: names, the module "
        "where each was parametrized, repr, origin, issubclass and their declaration; a "
        "subclass of ProfileDocument[BatteryProfile] and the ten models of the package.",
    )
    for name in [*GENERIC_CLASSES, *MODELS]:
        classes.call(name, name)
    documents = {"battery": json.dumps(BATTERY), "inverter": json.dumps(INVERTER)}
    inputs = [*GENERIC_CLASSES, "battery", "inverter", "empty dict", "dict with a key", "None"]
    validate = Case(
        "profile/models/generic_validate",
        generic_validate,
        "model_validate of instances of the generic classes and of the two settings models, "
        "of dicts and None, by each generic class: a subclass instance is kept, an instance "
        "of the generic origin (another parametrization too) is validated again and keeps "
        "its fields set.",
    )
    for model in GENERIC_CLASSES:
        for given in inputs:
            validate.call(f"{model} of {given}", model, given, documents.get(given))
    equal = Case(
        "profile/models/generic_equal",
        generic_equal,
        "== of instances of the generic classes: BaseModel.__eq__ compares the generic "
        "origin, so parametrizations of one class are equal; a subclass is not.",
    )
    pairs = [(left, right) for left in GENERIC_CLASSES for right in GENERIC_CLASSES]
    pairs += [
        ("battery", "ProfileDocument[BatteryProfile]"),
        ("ProfileDocument[BatteryProfile]", "battery"),
        ("battery", "ProfileDocument"),
        ("inverter", "ProfileDocument[InverterProfile]"),
    ]
    for left, right in pairs:
        kind = next((given for given in (left, right) if given in documents), "")
        equal.call(f"{left} == {right}", left, right, documents.get(kind))
    return [classes, validate, equal]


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
        *_generic_cases(),
    ]
