"""Golden cases of pydantic 2.14.4 / pydantic-core 2.50.5 with date-free models of EOS.

``rust/crates/eos-pydantic`` declares these models of ``akkudoktoreos`` in Rust and replays
what pydantic does with them: accepted inputs, the errors of refused ones (constraints,
validators, strict fields, extra keys, frozen models), assignment and the dumps. A further
case records the field descriptions (defaults, aliases, descriptions, examples,
``json_schema_extra``) that the Rust declarations must state as well.

The calls use pydantic's own ``BaseModel.model_dump`` and ``BaseModel.model_dump_json``: the
overrides of ``akkudoktoreos.core.pydantic.PydanticBaseModel`` are not part of this port.
Values are passed and returned in the tagged form of ``parity/pydanticcodec.py``.
"""

import enum
import json
import math
import types
import typing
from typing import Any

import annotated_types

import numpy as np

from pydantic import (
    AfterValidator,
    AliasPath,
    BaseModel,
    BeforeValidator,
    PlainValidator,
    ValidationError,
    WrapValidator,
)
from pydantic.fields import ComputedFieldInfo, FieldInfo
from pydantic_core import PydanticUndefined

from akkudoktoreos.devices.heatpump import (
    HeatPumpCOPPoint,
    HeatPumpOperatingPoint,
    HeatPumpProvenance,
)
from akkudoktoreos.devices.profile.batteryprofile import EfficiencyCurve
from akkudoktoreos.devices.profile.profilecurve import CurveInterpolation, OutOfRangeBehavior
from akkudoktoreos.server.dash.dashsettings import EOSdashPlanSettings
from akkudoktoreos.server.rest.optimizecompatmodels import HourlyForecast
from akkudoktoreos.thermal.thermaldistribution import (
    AirDistributionSettings,
    AirFanLevel,
    DistributionTemperatureBounds,
)
from akkudoktoreos.thermal.thermalsettings import (
    ThermalDistributionMeasurementBindings,
    ThermalDistributionObserverSettings,
)
from akkudoktoreos.thermal.thermaltracking import ThermalTrackingSettings
from parity.case import Case
from parity.pydanticcodec import attempt, decode, encode, error_outcome, instance_outcome

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        EOSdashPlanSettings,
        HourlyForecast,
        EfficiencyCurve,
        HeatPumpCOPPoint,
        HeatPumpOperatingPoint,
        HeatPumpProvenance,
        DistributionTemperatureBounds,
        AirFanLevel,
        AirDistributionSettings,
        ThermalTrackingSettings,
        ThermalDistributionMeasurementBindings,
        ThermalDistributionObserverSettings,
    )
}
ENUMS: dict[str, type[enum.Enum]] = {
    "CurveInterpolation": CurveInterpolation,
    "OutOfRangeBehavior": OutOfRangeBehavior,
}


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate``), ``strict`` (``model_validate(strict=True)``),
    ``json`` (``model_validate_json`` of the text ``data``) or ``json_strict``.
    """
    cls = MODELS[model]
    try:
        if kind == "python":
            instance = cls.model_validate(decode(data, ENUMS, MODELS))
        elif kind == "strict":
            instance = cls.model_validate(decode(data, ENUMS, MODELS), strict=True)
        elif kind == "json":
            instance = cls.model_validate_json(data)
        else:
            instance = cls.model_validate_json(data, strict=True)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, private=False)}


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    outcome: dict[str, Any] = {"ok": True}
    try:
        setattr(instance, field, decode(value, ENUMS, MODELS))
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    # The state after the assignment, also after a failed one.
    outcome["state"] = instance_outcome(instance, private=False)
    return outcome


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Validate ``data``, then return ``model_dump`` and ``model_dump_json`` with ``options``.

    ``options`` holds the keywords of both (``include`` and ``exclude`` encoded), with
    ``mode`` only for ``model_dump`` and ``indent`` only for ``model_dump_json``.
    """
    instance = MODELS[model].model_validate(decode(data, ENUMS, MODELS))
    keywords = {key: decode(value, ENUMS, MODELS) for key, value in options.items()}
    indent = keywords.pop("indent", None)
    python = attempt(lambda: encode(BaseModel.model_dump(instance, **keywords)))
    keywords.pop("mode", None)
    return {
        "python": python,
        "json": attempt(lambda: BaseModel.model_dump_json(instance, indent=indent, **keywords)),
    }


def _meta_texts(meta: Any) -> list[str]:
    """Return the metadata ``meta`` of an ``Annotated`` as the Rust declarations write it.

    A validator is named by its function (its repr holds an address); a ``FieldInfo`` and
    grouped metadata (``StringConstraints``) stand for the metadata they hold, a
    ``FieldInfo`` also for its ``discriminator``.
    """
    if isinstance(meta, FieldInfo):
        texts = [text for item in meta.metadata for text in _meta_texts(item)]
        if meta.discriminator is not None:
            texts.append(f"discriminator={meta.discriminator!r}")
        return texts
    if isinstance(meta, (BeforeValidator, AfterValidator, WrapValidator, PlainValidator)):
        return [f"{type(meta).__name__}({meta.func.__name__})"]
    if isinstance(meta, annotated_types.GroupedMetadata) and not isinstance(
        meta, annotated_types.BaseMetadata
    ):
        return [text for item in meta for text in _meta_texts(item)]
    return [repr(meta)]


def _type_text(annotation: Any) -> str:
    """Return an annotation as ``Type::text`` of the Rust declarations writes it.

    ``Optional[X]`` for a union of one type and ``None``, ``Union[...]`` for any other
    union, builtin generics in lower case, classes by name, ``Annotated`` with the texts of
    its metadata.
    """
    if annotation is None or annotation is type(None):
        return "None"
    if annotation is Any:
        return "Any"
    origin = typing.get_origin(annotation)
    args = typing.get_args(annotation)
    if origin is typing.Annotated:
        texts = [text for meta in annotation.__metadata__ for text in _meta_texts(meta)]
        return f"Annotated[{_type_text(args[0])}, {', '.join(texts)}]"
    if origin in (typing.Union, types.UnionType):
        members = [member for member in args if member is not type(None)]
        if len(members) == 1 and len(args) == 2:
            return f"Optional[{_type_text(members[0])}]"
        return f"Union[{', '.join(_type_text(member) for member in args)}]"
    if origin is typing.Literal:
        return f"Literal[{', '.join(repr(value) for value in args)}]"
    if origin is tuple and len(args) == 2 and args[1] is Ellipsis:
        return f"tuple[{_type_text(args[0])}, ...]"
    if origin in (list, set, frozenset, tuple, dict):
        return f"{origin.__name__}[{', '.join(_type_text(arg) for arg in args)}]"
    return getattr(annotation, "__name__", repr(annotation))


def _field_description(name: str, info: FieldInfo) -> dict[str, Any]:
    """Return what ``model_fields`` states of one field, the default factory called and named."""
    # The first key of each path of the validation alias.
    validation_alias = info.validation_alias
    if validation_alias is None:
        aliases: list[str] = []
    elif isinstance(validation_alias, str):
        aliases = [validation_alias]
    elif isinstance(validation_alias, AliasPath):
        aliases = [str(validation_alias.path[0])]
    else:
        aliases = [
            choice if isinstance(choice, str) else str(choice.path[0])
            for choice in validation_alias.choices
        ]
    factory = info.default_factory
    return {
        "name": name,
        "required": info.is_required(),
        "default": None if info.default is PydanticUndefined else encode(info.default),
        "factory": None if factory is None else encode(factory()),  # type: ignore[call-arg]
        "factory_name": None if factory is None else factory.__qualname__,
        "alias": info.alias,
        "validation_alias": aliases,
        "validation_alias_repr": repr(validation_alias),
        "serialization_alias": info.serialization_alias,
        "title": info.title,
        "description": info.description,
        "examples": None if info.examples is None else encode(info.examples),
        "deprecated": None if info.deprecated is None else str(info.deprecated),
        "json_schema_extra": None
        if info.json_schema_extra is None
        else encode(info.json_schema_extra),
        "exclude": bool(info.exclude),
        "frozen": bool(info.frozen),
        "repr": info.repr,
        "annotation": _type_text(info.annotation),
        "metadata": [text for meta in info.metadata for text in _meta_texts(meta)],
        "discriminator": info.discriminator
        if info.discriminator is None or isinstance(info.discriminator, str)
        else repr(info.discriminator),
        "validate_default": info.validate_default,
    }


def _computed_description(name: str, info: ComputedFieldInfo) -> dict[str, Any]:
    """Return what ``model_computed_fields`` states of one computed field."""
    return {
        "name": name,
        "return_type": _type_text(info.return_type),
        "alias": info.alias,
        "alias_priority": info.alias_priority,
        "title": info.title,
        "description": info.description,
        "examples": None if info.examples is None else encode(info.examples),
        "deprecated": None if info.deprecated is None else str(info.deprecated),
        "json_schema_extra": None
        if info.json_schema_extra is None
        else encode(info.json_schema_extra),
        "repr": info.repr,
    }


# The configuration keys the models of EOS set, with pydantic's defaults.
CONFIG_DEFAULTS: dict[str, Any] = {
    "extra": "ignore",
    "frozen": False,
    "validate_assignment": False,
    "populate_by_name": False,
    "validate_by_alias": True,
    "validate_by_name": False,
    "use_enum_values": False,
    "arbitrary_types_allowed": False,
    "allow_inf_nan": True,
    "strict": False,
    "validate_default": False,
}


def _serializer_return_type(func: Any) -> str | None:
    """Return the return annotation of a field serializer as text, ``None`` without one."""
    hints = typing.get_type_hints(func)
    return _type_text(hints["return"]) if "return" in hints else None


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` and its configuration."""
    return describe_class(MODELS[model])


def describe_class(cls: type[BaseModel]) -> dict[str, Any]:
    """Return the field descriptions of the model class ``cls`` and its configuration.

    The configuration holds the keys of ``CONFIG_DEFAULTS`` whose value differs from the
    default, in the order of ``CONFIG_DEFAULTS``.
    """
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
        "field_validators": [
            {"name": key, "fields": list(item.info.fields), "mode": item.info.mode}
            for key, item in cls.__pydantic_decorators__.field_validators.items()
        ],
        "model_validators": [
            {"name": key, "mode": item.info.mode}
            for key, item in cls.__pydantic_decorators__.model_validators.items()
        ],
        "field_serializers": [
            {
                "name": key,
                "fields": list(item.info.fields),
                "mode": item.info.mode,
                "return_type": _serializer_return_type(item.func),
            }
            for key, item in cls.__pydantic_decorators__.field_serializers.items()
        ],
    }


def _calls(
    case: Case, model: str, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = ("python",)
) -> None:
    """Record ``validate`` of ``model`` for each labelled input, Python values encoded."""
    for label, value in inputs:
        for kind in kinds:
            data = json.dumps(value) if kind.startswith("json") else encode(value)
            case.call(f"{model} {kind} {label}", model, data, kind)


def _json_calls(case: Case, model: str, texts: list[str]) -> None:
    """Record ``validate`` of ``model`` for JSON texts, lax and strict."""
    for text in texts:
        for kind in ("json", "json_strict"):
            case.call(f"{model} {kind} {text:.70}", model, text, kind)


PYTHON_AND_STRICT = ("python", "strict")
ALL_KINDS = ("python", "strict", "json", "json_strict")

FAN = {"level_id": "low", "conductance_w_per_k": 120.5, "electric_power_w": 15.0}
BOUNDS = {"min_temperature_c": 10.0, "max_temperature_c": 40.0}
AIR = {
    "air_capacity_j_per_k": 50000.0,
    "air_temperature_bounds": BOUNDS,
    "fan_levels": [FAN, {"level_id": "high", "conductance_w_per_k": 300.0}],
    "default_fan_level_id": "low",
}
FORECAST = {
    "pv_forecast_wh": [0.0, 120.5, 300.25],
    "electricity_price_per_wh": [0.0003, 0.00031, 0.00029],
    "feed_in_tariff_per_wh": 0.00008,
    "price_per_wh_battery": 0.0001,
    "total_load": [400.0, 380.5, 500.0],
}
GERMAN_FORECAST = {
    "pv_prognose_wh": [1.0, 2.0],
    "strompreis_euro_pro_wh": [0.3, 0.31],
    "einspeiseverguetung_euro_pro_wh": [0.08, 0.07],
    "preis_euro_pro_wh_akku": 0.1,
    "gesamtlast": [5.0, 6.0],
}
CURVE = {"c_rate": [0.05, 0.1, 0.5, 1.0], "efficiency": [0.9, 0.95, 0.96, 0.92]}
OPERATING_POINT = {
    "outdoor_temperature_c": -7.0,
    "delivery_temperature_c": 35.0,
    "thermal_power_w": 6000.0,
    "electric_power_w": 2000.0,
    "point_id": "A-7W35",
    "source": "datasheet",
}
DASH = {
    "visible": {"battery1_soc_factor": True, "grid_feedin_energy_wh": "no"},
    "alias": {"mode_SELF_CONSUMPTION": "  Self consumption  "},
    "color": {"battery1_soc_factor": "#DAA520"},
    "style": {"pvforecast_ac_energy_wh": "bar"},
    "width": {"loadforecast_energy_wh": 3},
    "line_dash": {"elec_price_amt_kwh": "dotted"},
    "device_alias": {"battery1": "House battery"},
    "plan_table_open": True,
}


def _random_floats(seed: int, count: int, low: float, high: float) -> list[float]:
    """Return ``count`` floats with full mantissas in ``[low, high)``, from a pinned seed."""
    rng = np.random.default_rng(seed)
    return [float(value) for value in rng.uniform(low, high, count)]


def _validate_case() -> Case:
    """Return the case of ``validate`` over every model."""
    case = Case(
        "pydantic/models/validate",
        validate,
        "model_validate and model_validate_json of date-free models of EOS: accepted inputs, "
        "constraint, validator, strict, literal, enum, extra and length errors.",
    )
    long_alias = "x" * 33
    _calls(
        case,
        "EOSdashPlanSettings",
        [
            ("empty", {}),
            ("full", DASH),
            ("extra key", {"unknown": 1}),
            ("alias blank", {"alias": {"a": "   "}}),
            ("alias too long", {"alias": {"a": long_alias}}),
            ("alias of 32", {"device_alias": {"a": long_alias[:32]}}),
            ("alias int", {"alias": {"a": 5}}),
            ("color lower", {"color": {"c": "#daa520"}}),
            ("color short", {"color": {"c": "#DAA52"}}),
            ("color no hash", {"color": {"c": "DAA520"}}),
            ("style pie", {"style": {"s": "pie"}}),
            ("width bounds", {"width": {"a": 0, "b": 6, "c": 5, "d": 1}}),
            ("width lax", {"width": {"a": "3", "b": 2.0, "c": 2.5, "d": True}}),
            ("line dash", {"line_dash": {"a": "dash", "b": "solid"}}),
            ("visible words", {"visible": {"a": "yes", "b": "off", "c": "maybe", "d": 2}}),
            ("int key", {"visible": {1: True}}),
            ("not a dict", {"visible": [("a", True)]}),
            ("bools", {"energy_kwh": "false", "factor_percent": 0, "price_minor_unit": None}),
        ],
        PYTHON_AND_STRICT,
    )
    _json_calls(
        case,
        "EOSdashPlanSettings",
        [
            '{"visible": {"a": true, "b": "true"}, "width": {"w": 5}}',
            '{"width": {"w": 5.0, "v": 6}}',
            '{"alias": {"x": 1}, "color": {"y": "#000000"}}',
            '{"style": {"a": "line", "a": "bar"}}',
            '{"plan_table_open": "on"}',
        ],
    )
    _calls(
        case,
        "HourlyForecast",
        [
            ("english", FORECAST),
            ("german", GERMAN_FORECAST),
            ("both names", {**FORECAST, "pv_prognose_wh": [9.0, 9.0, 9.0]}),
            ("tariff list", {**FORECAST, "feed_in_tariff_per_wh": [0.1, 0.2, 0.3]}),
            ("tariff list too short", {**FORECAST, "feed_in_tariff_per_wh": [0.1]}),
            ("lengths differ", {**FORECAST, "total_load": [1.0]}),
            ("strings", {**FORECAST, "total_load": ["1.5", "2", "3e2"]}),
            ("tariff string", {**FORECAST, "feed_in_tariff_per_wh": "0.5"}),
            ("tariff int", {**FORECAST, "feed_in_tariff_per_wh": 1}),
            ("tariff none", {**FORECAST, "feed_in_tariff_per_wh": None}),
            ("missing", {"pv_forecast_wh": [1.0]}),
            ("extra ignored", {**FORECAST, "unknown": "x"}),
            ("nan", {**FORECAST, "price_per_wh_battery": math.nan}),
        ],
        ALL_KINDS[:2],
    )
    _json_calls(
        case,
        "HourlyForecast",
        [
            json.dumps(FORECAST),
            json.dumps(GERMAN_FORECAST),
            '{"pv_forecast_wh": [1], "electricity_price_per_wh": [2], '
            '"feed_in_tariff_per_wh": "3", "price_per_wh_battery": NaN, "total_load": [4]}',
        ],
    )
    _calls(
        case,
        "EfficiencyCurve",
        [
            ("valid", CURVE),
            ("enums", {**CURVE, "interpolation": "nearest", "out_of_range_behavior": "reject"}),
            ("enum members", {**CURVE, "interpolation": CurveInterpolation.NONE}),
            ("enum unknown", {**CURVE, "interpolation": "cubic"}),
            ("description", {**CURVE, "description": "LFP"}),
            ("not increasing", {**CURVE, "c_rate": [0.1, 0.1, 0.5, 1.0]}),
            ("negative", {**CURVE, "c_rate": [-0.1, 0.1, 0.5, 1.0]}),
            ("efficiency zero", {**CURVE, "efficiency": [0.0, 0.5, 1.0, 1.0]}),
            ("efficiency above one", {**CURVE, "efficiency": [0.5, 0.5, 1.0, 1.01]}),
            ("lengths differ", {**CURVE, "efficiency": [0.5, 0.6]}),
            ("one point", {"c_rate": [0.5], "efficiency": [0.9]}),
            ("extra forbidden", {**CURVE, "kind": "charge"}),
            ("tuples", {"c_rate": (0.1, 1), "efficiency": (0.5, True)}),
        ],
        PYTHON_AND_STRICT,
    )
    point_inputs: list[tuple[str, Any]] = [
        ("valid", OPERATING_POINT),
        ("ints", {**OPERATING_POINT, "thermal_power_w": 6000, "electric_power_w": 2000}),
        ("strings", {**OPERATING_POINT, "thermal_power_w": "6000"}),
        ("bool", {**OPERATING_POINT, "electric_power_w": True}),
        ("inf", {**OPERATING_POINT, "outdoor_temperature_c": math.inf}),
        ("nan", {**OPERATING_POINT, "delivery_temperature_c": math.nan}),
        ("zero power", {**OPERATING_POINT, "thermal_power_w": 0.0, "electric_power_w": -1.0}),
        ("blank id", {**OPERATING_POINT, "point_id": "  "}),
        ("empty source", {**OPERATING_POINT, "source": ""}),
        ("int id", {**OPERATING_POINT, "point_id": 7}),
        ("flags", {**OPERATING_POINT, "quality_flags": ["estimated", "nominal"]}),
        ("flags tuple", {**OPERATING_POINT, "quality_flags": ("a",)}),
        ("flags str", {**OPERATING_POINT, "quality_flags": "ab"}),
        ("extra forbidden", {**OPERATING_POINT, "cop": 3.0}),
        ("missing", {"point_id": "x"}),
    ]
    _calls(case, "HeatPumpOperatingPoint", point_inputs, PYTHON_AND_STRICT)
    _calls(case, "HeatPumpOperatingPoint", point_inputs[:2] + point_inputs[10:12], ("json",))
    _json_calls(
        case,
        "HeatPumpOperatingPoint",
        [
            '{"outdoor_temperature_c": Infinity, "delivery_temperature_c": 1e400, '
            '"thermal_power_w": 1, "electric_power_w": 2, "point_id": "a", "source": "b"}',
        ],
    )
    temperatures = _random_floats(5, 12, -60.0, 60.0)
    cops = _random_floats(6, 12, -2.0, 8.0)
    _calls(
        case,
        "HeatPumpCOPPoint",
        [
            (
                f"random #{index}",
                {"outdoor_temperature_c": t, "delivery_temperature_c": 35, "cop": c},
            )
            for index, (t, c) in enumerate(zip(temperatures, cops))
        ],
        ALL_KINDS[:2],
    )
    _calls(
        case,
        "HeatPumpProvenance",
        [
            ("minimal", {"source": "html", "quality": "measured"}),
            (
                "full",
                {
                    "source": "datasheet",
                    "quality": "manufacturer_documented",
                    "source_sha256": "ab" * 32,
                    "electric_power_basis": "total_system",
                    "assumptions": ["A7/W35"],
                },
            ),
            ("sha upper", {"source": "s", "quality": "measured", "source_sha256": "AB" * 32}),
            ("sha short", {"source": "s", "quality": "measured", "source_sha256": "ab"}),
            ("quality unknown", {"source": "s", "quality": "guessed"}),
            ("basis unknown", {"source": "s", "quality": "measured", "electric_power_basis": 1}),
        ],
        PYTHON_AND_STRICT,
    )
    _calls(
        case,
        "DistributionTemperatureBounds",
        [
            ("ordered", BOUNDS),
            ("equal", {"min_temperature_c": 20.0, "max_temperature_c": 20.0}),
            ("reversed", {"min_temperature_c": 41.0, "max_temperature_c": 40.0}),
            ("ints", {"min_temperature_c": 1, "max_temperature_c": 2}),
        ],
        ALL_KINDS[:2],
    )
    _calls(
        case,
        "AirFanLevel",
        [
            ("valid", FAN),
            ("blank id", {**FAN, "level_id": " \t"}),
            ("negative power", {**FAN, "electric_power_w": -0.5}),
            ("zero conductance", {**FAN, "conductance_w_per_k": 0}),
            ("cop flag", {**FAN, "electricity_included_in_cop": "true"}),
            ("cop flag bool", {**FAN, "electricity_included_in_cop": False}),
        ],
        PYTHON_AND_STRICT,
    )
    many_fans = [{"level_id": f"l{index}", "conductance_w_per_k": 1.0} for index in range(34)]
    _calls(
        case,
        "AirDistributionSettings",
        [
            ("valid", AIR),
            ("water kind", {**AIR, "kind": "water"}),
            ("no fans", {**AIR, "fan_levels": []}),
            ("too many fans", {**AIR, "fan_levels": many_fans}),
            ("too many broken fans", {**AIR, "fan_levels": [{"level_id": ""}] * 33}),
            ("unknown default", {**AIR, "default_fan_level_id": "turbo"}),
            ("duplicate fans", {**AIR, "fan_levels": [FAN, FAN]}),
            ("nested errors", {**AIR, "fan_levels": [{**FAN, "level_id": ""}, {"x": 1}]}),
            (
                "bounds reversed",
                {
                    **AIR,
                    "air_temperature_bounds": {"min_temperature_c": 5.0, "max_temperature_c": 1.0},
                },
            ),
            ("circulation", {**AIR, "circulation_operation": "fixed_entire_horizon"}),
            ("circulation unknown", {**AIR, "circulation_operation": "auto"}),
            ("fan instance", {**AIR, "fan_levels": [AirFanLevel.model_validate(FAN)]}),
        ],
        PYTHON_AND_STRICT,
    )
    _json_calls(case, "AirDistributionSettings", [json.dumps(AIR)])
    _calls(
        case,
        "ThermalTrackingSettings",
        [
            ("defaults", {}),
            ("enabled without zone", {"enabled": True}),
            ("enabled", {"enabled": True, "zone_id": "living"}),
            ("enabled string", {"enabled": "true"}),
            ("blank zone", {"zone_id": " "}),
            ("operation", {"operation": "continuous"}),
            ("operation unknown", {"operation": "always"}),
            ("lease bounds", {"lease_seconds": 301}),
            ("lease zero", {"lease_seconds": 0}),
            ("lease float", {"lease_seconds": 150.0}),
            ("lease bool", {"lease_seconds": True}),
            ("temperatures", {"minimum_temperature_c": 4.9, "max_decrease_c": 0.51}),
            ("temperature int", {"minimum_temperature_c": 20}),
            ("ceiling zero", {"measured_room_ceiling_above_manual_c": 0.0}),
        ],
        PYTHON_AND_STRICT,
    )
    _json_calls(
        case,
        "ThermalTrackingSettings",
        ['{"enabled": true, "zone_id": "z", "lease_seconds": 300}', '{"lease_seconds": 1.0}'],
    )
    _calls(
        case,
        "ThermalDistributionMeasurementBindings",
        [
            ("empty", {}),
            ("keys", {"air_temperature_measurement_key": "sensor.air"}),
            (
                "blank keys",
                {"air_temperature_measurement_key": " ", "buffer_temperature_measurement_key": ""},
            ),
            ("extra", {"room_temperature_measurement_key": "x"}),
        ],
        PYTHON_AND_STRICT,
    )
    _calls(
        case,
        "ThermalDistributionObserverSettings",
        [
            ("valid", {"maximum_emitter_uncertainty_c": 2.5}),
            ("missing", {}),
            ("steps", {"maximum_emitter_uncertainty_c": 1.0, "maximum_steps": 200001}),
            ("steps float", {"maximum_emitter_uncertainty_c": 1.0, "maximum_steps": 10.0}),
            ("uncertainty zero", {"maximum_emitter_uncertainty_c": 0}),
        ],
        PYTHON_AND_STRICT,
    )
    return case


def _assign_case() -> Case:
    """Return the case of ``assign``: validated assignment and frozen models."""
    case = Case(
        "pydantic/models/assign",
        assign,
        "Assignment to models of EOS: validate_assignment of settings, frozen thermal and "
        "heat-pump models.",
    )
    assignments: list[tuple[str, Any]] = [
        ("alias", {"x": " y "}),
        ("width", {"w": 9}),
        ("energy_kwh", "off"),
        ("energy_kwh", "unknown"),
        ("unknown", 1),
    ]
    for field, value in assignments:
        case.call(
            f"EOSdashPlanSettings {field}={value!r}",
            "EOSdashPlanSettings",
            encode({}),
            field,
            encode(value),
        )
    assignments = [
        ("interpolation", "none"),
        ("interpolation", "cubic"),
        ("c_rate", [1.0, 0.5, 2.0, 3.0]),
        ("efficiency", [0.5]),
    ]
    for field, value in assignments:
        case.call(
            f"EfficiencyCurve {field}={value!r}",
            "EfficiencyCurve",
            encode(CURVE),
            field,
            encode(value),
        )
    assignments = [("pv_forecast_wh", [1.0]), ("total_load", [1.0, 2.0, "3"])]
    for field, value in assignments:
        case.call(
            f"HourlyForecast {field}={value!r}",
            "HourlyForecast",
            encode(FORECAST),
            field,
            encode(value),
        )
    case.call(
        "HeatPumpOperatingPoint source='x'",
        "HeatPumpOperatingPoint",
        encode(OPERATING_POINT),
        "source",
        "x",
    )
    case.call("AirFanLevel level_id='x'", "AirFanLevel", encode(FAN), "level_id", "x")
    case.call(
        "ThermalTrackingSettings enabled=True",
        "ThermalTrackingSettings",
        encode({}),
        "enabled",
        True,
    )
    case.call(
        "ThermalDistributionMeasurementBindings air=' '",
        "ThermalDistributionMeasurementBindings",
        encode({}),
        "air_temperature_measurement_key",
        " ",
    )
    return case


def _dump_case() -> Case:
    """Return the case of ``dump``: the dumps of validated models with their options."""
    case = Case(
        "pydantic/models/dump",
        dump,
        "model_dump and model_dump_json of models of EOS: defaults, enum defaults, computed "
        "fields, aliases, exclude options, round trip and indent.",
    )
    options: list[dict[str, Any]] = [
        {},
        {"mode": "json"},
        {"by_alias": True},
        {"exclude_unset": True},
        {"exclude_defaults": True},
        {"exclude_none": True},
        {"round_trip": True},
        {"indent": 2},
    ]
    samples: list[tuple[str, Any]] = [
        ("EOSdashPlanSettings", DASH),
        ("EOSdashPlanSettings", {}),
        ("HourlyForecast", GERMAN_FORECAST),
        ("EfficiencyCurve", CURVE),
        ("EfficiencyCurve", {**CURVE, "interpolation": "nearest"}),
        ("HeatPumpOperatingPoint", {**OPERATING_POINT, "quality_flags": ["x"]}),
        ("HeatPumpProvenance", {"source": "s", "quality": "measured"}),
        ("AirDistributionSettings", AIR),
        ("ThermalTrackingSettings", {}),
        ("ThermalTrackingSettings", {"minimum_temperature_c": 20.5, "zone_id": "z"}),
        ("ThermalDistributionObserverSettings", {"maximum_emitter_uncertainty_c": 1}),
    ]
    for index, (model, data) in enumerate(samples):
        for option in options:
            case.call(f"{model} #{index} {option!r}", model, encode(data), option)
    case.call(
        "AirDistributionSettings include",
        "AirDistributionSettings",
        encode(AIR),
        {"include": encode({"fan_levels": {0: {"level_id"}}, "kind": True})},
    )
    case.call(
        "HourlyForecast exclude",
        "HourlyForecast",
        encode(FORECAST),
        {"exclude": _names("total_load", "gesamtlast")},
    )
    return case


def construct(model: str, values: dict[str, Any]) -> dict[str, Any]:
    """Return the outcome of ``model_construct(**values)``, each observation on its own."""
    instance = MODELS[model].model_construct(**decode(values, ENUMS, MODELS))
    return instance_outcome(instance, private=False)


def _construct_case() -> Case:
    """Return the case of ``construct``: ``model_construct()`` of every model."""
    case = Case(
        "pydantic/models/construct",
        construct,
        "model_construct() of the models of EOS without values: required fields left out, "
        "computed fields that read them raise in repr and the dumps.",
    )
    for model in MODELS:
        case.call(model, model, {})
    return case


def equal(model: str, data: Any, update: dict[str, Any]) -> dict[str, bool]:
    """Compare a model validated from ``data`` with a second validation and with a copy.

    The copy is ``model_copy(update=update)``; a key that is not a field goes into
    ``__dict__``, which ``__eq__`` leaves out after its fast path.
    """
    cls = MODELS[model]
    first = cls.model_validate(decode(data, ENUMS, MODELS))
    second = cls.model_validate(decode(data, ENUMS, MODELS))
    copied = first.model_copy(update=decode(update, ENUMS, MODELS))
    return {"twice": first == second, "copy": copied == first}


def _equal_case() -> Case:
    """Return the case of ``equal``: private UUIDs and copies with keys that are not fields."""
    case = Case(
        "pydantic/models/equal",
        equal,
        "Equality of models of EOS: two validations of the same data (fresh private UUIDs "
        "where the model has them) and copies updated with a key that is not a field.",
    )
    point = {"outdoor_temperature_c": 2, "delivery_temperature_c": 5, "cop": 1.5}
    samples: list[tuple[str, Any]] = [
        ("HeatPumpCOPPoint", point),
        ("EOSdashPlanSettings", DASH),
        ("HourlyForecast", GERMAN_FORECAST),
        ("EfficiencyCurve", CURVE),
        ("HeatPumpOperatingPoint", OPERATING_POINT),
        ("AirDistributionSettings", AIR),
        ("ThermalTrackingSettings", {}),
    ]
    for model, data in samples:
        for update in ({}, {"cache": 2}):
            case.call(f"{model} {update!r}", model, encode(data), encode(update))
    return case


def _describe_case() -> Case:
    """Return the case of ``describe``: the field descriptions of every model."""
    case = Case(
        "pydantic/models/describe",
        describe,
        "model_fields and model_computed_fields of the models of EOS: defaults, aliases, "
        "descriptions, examples and json_schema_extra, which the Rust declarations state too.",
    )
    for model in MODELS:
        case.call(model, model)
    return case


def _names(*names: str) -> list[str]:
    """Return the encoded set of ``names`` in the given order.

    A set literal of strings compiles to a ``frozenset`` constant whose order follows the
    hash seed of the process that wrote the bytecode, not the pinned one.
    """
    return ["set", *names]


def record() -> list[Case]:
    """Record the cases of the models of EOS."""
    return [
        _validate_case(),
        _assign_case(),
        _dump_case(),
        _construct_case(),
        _equal_case(),
        _describe_case(),
    ]
