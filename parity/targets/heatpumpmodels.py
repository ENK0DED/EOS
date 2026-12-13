"""Golden cases of the models of ``akkudoktoreos.devices.heatpump``.

``rust/crates/eos-heatpump`` declares the twelve concrete models of the module on
``eos-pydantic`` (``HeatPumpModel``, their base, only adds the configuration, which each of
the twelve declares) and replays what pydantic does with them: accepted inputs, the errors of refused ones
(strict and finite numbers, bounds, string constraints, literals, lengths, extra keys and
the model validators), assignment to frozen models, ``model_copy``, equality, the dumps,
``model_construct`` and the field descriptions (defaults, descriptions) the declarations
must state. Values are passed and returned in the tagged form of
``parity/pydanticcodec.py``.

Every NaN of an input is a float object of its own (``float("nan")`` per place): a tuple
or a dict key holding the same NaN object twice compares equal by identity in Python,
which the Rust values cannot express.
"""

import json
import typing
from typing import Any

import numpy as np

from pydantic import BaseModel, ValidationError

from akkudoktoreos.devices import heatpump as hp
from parity.case import Case
from parity.pydanticcodec import attempt, decode, encode, error_outcome, instance_outcome
from parity.targets.pydanticmodels import describe_class

MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        hp.HeatPumpCOPPoint,
        hp.HeatPumpCapacityPoint,
        hp.HeatPumpOperatingPoint,
        hp.HeatPumpProvenance,
        hp.HeatPumpProfile,
        hp.HeatPumpDefrostSettings,
        hp.HeatPumpPerformance,
        hp.HeatPumpElectricalSettings,
        hp.HeatPumpElectricalBreakdown,
        hp.HeatPumpThermalEstimate,
        hp.WaterHeatingCurve,
        hp.WaterHeatingCurveResult,
    )
}

SEED = 20261213

COP = {"outdoor_temperature_c": -7.0, "delivery_temperature_c": 35.0, "cop": 2.5}
CAPACITY = {"outdoor_temperature_c": -7.0, "delivery_temperature_c": 35.0, "thermal_power_w": 5e3}
OPERATING = {
    "outdoor_temperature_c": 7.0,
    "delivery_temperature_c": 35.0,
    "thermal_power_w": 3000.0,
    "electric_power_w": 700.0,
    "point_id": "a",
    "source": "datasheet",
}
PROVENANCE = {"source": "datasheet", "quality": "measured"}
PROFILE = {
    "profile_id": "p",
    "heat_pump_type": "air_to_water",
    "cop_points": [COP],
    "thermal_max_points": [CAPACITY],
    "provenance": PROVENANCE,
}
PERFORMANCE = {
    "cop": 3.0,
    "max_electric_power_w": 1000.0,
    "max_thermal_power_w": 3000.0,
    "supported": True,
    "quality_flags": ["a", "b"],
}
BREAKDOWN = {
    "base_energy_wh": 1.0,
    "standby_energy_wh": 0.0,
    "auxiliary_energy_wh": 0.0,
    "startup_energy_wh": 0.0,
    "total_energy_wh": 1.0,
    "mean_electric_power_w": 4.0,
    "started": False,
    "quality_flags": [],
}
CURVE = {
    "design_outdoor_temperature_c": -12.0,
    "heating_limit_outdoor_temperature_c": 16.0,
    "min_flow_temperature_c": 25.0,
    "max_flow_temperature_c": 45.0,
    "reference_room_temperature_c": 20.0,
    "room_target_correction_gain": 1.5,
}
CURVE_RESULT = {
    "flow_temperature_c": 30.0,
    "unbounded_flow_temperature_c": 31.0,
    "heating_requested": True,
    "quality_flags": ["x"],
}


def nan() -> float:
    """Return a NaN object of its own."""
    return float("nan")


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` and return the outcome.

    ``kind`` is ``python`` (``model_validate`` of the decoded value), ``lax``
    (``model_validate(strict=False)``), ``strict`` (``model_validate(strict=True)``) or
    ``json`` (``model_validate_json`` of the text ``data``).
    """
    cls = MODELS[model]
    try:
        if kind == "python":
            instance = cls.model_validate(decode(data, {}, MODELS))
        elif kind == "lax":
            instance = cls.model_validate(decode(data, {}, MODELS), strict=False)
        elif kind == "strict":
            instance = cls.model_validate(decode(data, {}, MODELS), strict=True)
        else:
            instance = cls.model_validate_json(data)
    except ValidationError as error:
        return {"error": error_outcome(error)}
    return {"ok": instance_outcome(instance, private=False)}


def validate_each(models: list[str], datas: list[Any]) -> list[str]:
    """Return ``"ok"`` or the text of the ``ValidationError`` of each validation."""
    outcomes: list[str] = []
    for model, data in zip(models, datas, strict=True):
        try:
            MODELS[model].model_validate(decode(data, {}, MODELS))
            outcomes.append("ok")
        except ValidationError as error:
            outcomes.append(str(error))
    return outcomes


def validate_repeated(model: str, data: Any, field: str, item: Any, count: int, kind: str) -> Any:
    """Validate ``data`` with ``count`` copies of ``item`` in the list ``field``.

    ``kind`` is ``default`` (``model_validate`` without ``strict``), ``lax``
    (``strict=False``), ``strict`` (``strict=True``, the copies in a tuple) or ``json``
    (``model_validate_json`` of ``json.dumps`` of the value). The outcome is ``"ok"`` or the
    error as ``str`` with the type and location of each line.
    """
    value = decode(data, {}, MODELS)
    items = [decode(item, {}, MODELS)] * count
    value[field] = tuple(items) if kind == "strict" else items
    cls = MODELS[model]
    try:
        if kind == "json":
            cls.model_validate_json(json.dumps(value))
        elif kind == "default":
            cls.model_validate(value)
        else:
            cls.model_validate(value, strict=kind == "strict")
    except ValidationError as error:
        return {
            "str": str(error),
            "lines": [[line["type"], encode(line["loc"])] for line in error.errors()],
        }
    return "ok"


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data``, then assign ``value`` to the attribute ``field``."""
    instance = MODELS[model].model_validate(decode(data, {}, MODELS))
    outcome: dict[str, Any] = {"ok": True}
    try:
        setattr(instance, field, decode(value, {}, MODELS))
    except ValidationError as error:
        outcome = {"error": error_outcome(error)}
    outcome["state"] = encode(instance)
    return outcome


def copy(model: str, data: Any, update: dict[str, Any]) -> dict[str, Any]:
    """Return ``model_copy(update=update)`` of a validated model and how it compares.

    ``twice``: two validations of the same data (each has its own private UUID); ``copy``:
    the copy with the original; ``state``: the copy, which ``model_copy`` does not validate.
    """
    cls = MODELS[model]
    first = cls.model_validate(decode(data, {}, MODELS))
    second = cls.model_validate(decode(data, {}, MODELS))
    copied = first.model_copy(update=decode(update, {}, MODELS))
    return {
        "twice": first == second,
        "copy": copied == first,
        "state": encode(copied),
        "uuid_kept": copied._uuid == first._uuid,  # type: ignore[attr-defined]
    }


def hashable(value: Any) -> Any:
    """Return how ``hash()`` of a model instance behaves.

    ``PydanticBaseModel.__hash__`` is ``hash(self._uuid)``: any instance is hashable (also
    with a list attribute), a copy keeps the hash, and a second instance of the same state
    has a hash of its own (a new random UUID), though the two may be equal. The hash value
    itself is random and not recorded.
    """
    first, second = decode(value, {}, MODELS), decode(value, {}, MODELS)
    return {
        "hash": type(hash(first)).__name__,
        "copy_same_hash": hash(first.model_copy()) == hash(first),
        "twin_same_hash": hash(second) == hash(first),
        "twin_equal": second == first,
    }


def construct(model: str, values: dict[str, Any]) -> dict[str, Any]:
    """Return the outcome of ``model_construct(**values)``, each observation on its own."""
    instance = MODELS[model].model_construct(**decode(values, {}, MODELS))
    return instance_outcome(instance, private=False)


def dump(model: str, data: Any) -> dict[str, Any]:
    """Return the dumps of ``PydanticBaseModel`` of a validated model.

    ``model_dump`` is the override that keeps computed fields, ``model_dump_json`` the
    override that writes ``json.dumps(model_dump(), default=str)``.
    """
    instance = MODELS[model].model_validate(decode(data, {}, MODELS))
    return {
        "python": attempt(lambda: encode(instance.model_dump())),
        "json_mode": attempt(lambda: encode(instance.model_dump(mode="json"))),
        "json": attempt(instance.model_dump_json),
        "repr": attempt(lambda: repr(instance)),
    }


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of the model named ``model`` and its configuration."""
    return describe_class(MODELS[model])


def preset_ids() -> list[str]:
    """Return the values of the ``HeatPumpPresetId`` literal, in their order."""
    return list(typing.get_args(hp.HeatPumpPresetId))


def startup_modelled(data: Any) -> bool:
    """Return ``HeatPumpElectricalSettings.startup_modelled`` of an instance (``data`` encoded)."""
    value = decode(data, {}, MODELS)
    if not isinstance(value, hp.HeatPumpElectricalSettings):
        value = hp.HeatPumpElectricalSettings.model_validate(value)
    return value.startup_modelled


def _calls(case: Case, model: str, inputs: list[tuple[str, Any]], strict: bool = True) -> None:
    """Record ``validate`` of ``model`` for each labelled input, lax and (optionally) strict."""
    for label, value in inputs:
        case.call(f"{model} python {label}", model, encode(value), "python")
        if strict:
            case.call(f"{model} strict {label}", model, encode(value), "strict")


def _json(case: Case, model: str, texts: list[str]) -> None:
    """Record ``validate`` of ``model`` for JSON texts."""
    for text in texts:
        case.call(f"{model} json {text}", model, text, "json")


def _point_inputs(value_field: str, bound: str) -> list[tuple[str, Any]]:
    """Inputs of the points: the numbers, the strict refusals and the bound of the value."""
    base = {"outdoor_temperature_c": 2.0, "delivery_temperature_c": 35.0, value_field: 3.0}
    inputs: list[tuple[str, Any]] = [
        ("full", base),
        ("ints", {**base, "outdoor_temperature_c": -7, value_field: 4}),
        ("bool", {**base, "outdoor_temperature_c": True}),
        ("string", {**base, "delivery_temperature_c": "35"}),
        ("nan", {**base, "outdoor_temperature_c": nan()}),
        ("inf", {**base, "delivery_temperature_c": float("inf")}),
        ("-inf value", {**base, value_field: float("-inf")}),
        ("zero value", {**base, value_field: 0.0}),
        ("negative zero value", {**base, value_field: -0.0}),
        ("negative value", {**base, value_field: -1e-300}),
        ("nan value", {**base, value_field: nan()}),
        ("big int", {**base, value_field: 2**70}),
        ("missing", {"outdoor_temperature_c": 1.0}),
        ("extra", {**base, "other": 1}),
        ("none", {**base, value_field: None}),
        ("not a dict", [1, 2, 3]),
    ]
    if bound == "ge":
        inputs.append(("tiny value", {**base, value_field: 5e-324}))
    return inputs


def _profile_inputs() -> list[tuple[str, Any]]:
    """Inputs of ``HeatPumpProfile``: every branch of ``validate_maps`` and the constraints."""
    cop2 = {**COP, "outdoor_temperature_c": 7.0, "cop": 4.0}
    cap2 = {**CAPACITY, "outdoor_temperature_c": 7.0, "thermal_power_w": 6000.0}
    low = {**CAPACITY, "thermal_power_w": 2000.0}
    op2 = {**OPERATING, "thermal_power_w": 6000.0, "electric_power_w": 1500.0, "point_id": "b"}
    op_other = {**OPERATING, "delivery_temperature_c": 45.0, "point_id": "c"}
    return [
        ("minimal", PROFILE),
        (
            "full",
            {
                **PROFILE,
                "cop_points": [COP, cop2],
                "thermal_max_points": [CAPACITY, cap2],
                "thermal_min_points": [low],
                "cop_includes_defrost": False,
                "provenance": {
                    **PROVENANCE,
                    "source_sha256": "a" * 64,
                    "electric_power_basis": "total_system",
                    "assumptions": ["x", "y"],
                },
                "operating_points": [OPERATING, op2, op_other],
                "operating_point_interpolation": "linear_common_heat",
                "minimum_operating_outdoor_temperature_c": -20,
                "maximum_operating_outdoor_temperature_c": 35.0,
            },
        ),
        ("operating points only", {**PROFILE, "cop_points": [], "operating_points": [OPERATING]}),
        ("no map", {**PROFILE, "cop_points": []}),
        ("blank id", {**PROFILE, "profile_id": " \t"}),
        ("empty id", {**PROFILE, "profile_id": ""}),
        ("blank source", {**PROFILE, "provenance": {**PROVENANCE, "source": " "}}),
        ("id with blanks", {**PROFILE, "profile_id": " p "}),
        ("id not a str", {**PROFILE, "profile_id": 5}),
        ("type unknown", {**PROFILE, "heat_pump_type": "air_to_fire"}),
        ("type brine", {**PROFILE, "heat_pump_type": "brine_to_water"}),
        ("no max points", {**PROFILE, "thermal_max_points": []}),
        ("duplicate cop", {**PROFILE, "cop_points": [COP, {**COP, "cop": 3.0}]}),
        (
            "duplicate cop zeros",
            {
                **PROFILE,
                "cop_points": [
                    {**COP, "outdoor_temperature_c": 0.0},
                    {**COP, "outdoor_temperature_c": -0.0},
                ],
            },
        ),
        ("duplicate max", {**PROFILE, "thermal_max_points": [CAPACITY, CAPACITY]}),
        ("duplicate min", {**PROFILE, "thermal_min_points": [low, low]}),
        (
            "min above max",
            {**PROFILE, "thermal_min_points": [{**CAPACITY, "thermal_power_w": 5001}]},
        ),
        ("min equal max", {**PROFILE, "thermal_min_points": [CAPACITY]}),
        ("min elsewhere", {**PROFILE, "thermal_min_points": [{**cap2, "thermal_power_w": 9e9}]}),
        (
            "duplicate operating",
            {**PROFILE, "operating_points": [OPERATING, {**OPERATING, "point_id": "z"}]},
        ),
        (
            "operating same heat other zero",
            {
                **PROFILE,
                "operating_points": [
                    {**OPERATING, "outdoor_temperature_c": 0.0},
                    {**OPERATING, "outdoor_temperature_c": -0.0, "point_id": "z"},
                ],
            },
        ),
        (
            "operating electric decreasing",
            {**PROFILE, "operating_points": [op2, {**OPERATING, "electric_power_w": 1600.0}]},
        ),
        (
            "operating electric equal",
            {**PROFILE, "operating_points": [op2, {**OPERATING, "electric_power_w": 1500.0}]},
        ),
        ("operating blank source", {**PROFILE, "operating_points": [{**OPERATING, "source": " "}]}),
        (
            "operating range inverted",
            {
                **PROFILE,
                "minimum_operating_outdoor_temperature_c": 5.0,
                "maximum_operating_outdoor_temperature_c": 4.0,
            },
        ),
        (
            "operating range equal",
            {
                **PROFILE,
                "minimum_operating_outdoor_temperature_c": 5.0,
                "maximum_operating_outdoor_temperature_c": 5.0,
            },
        ),
        ("operating range nan", {**PROFILE, "minimum_operating_outdoor_temperature_c": nan()}),
        ("operating range string", {**PROFILE, "maximum_operating_outdoor_temperature_c": "1"}),
        ("defrost basis int", {**PROFILE, "cop_includes_defrost": 1}),
        ("defrost basis string", {**PROFILE, "cop_includes_defrost": "true"}),
        ("defrost basis true", {**PROFILE, "cop_includes_defrost": True}),
        ("interpolation unknown", {**PROFILE, "operating_point_interpolation": "cubic"}),
        ("points not a list", {**PROFILE, "cop_points": COP}),
        ("point invalid", {**PROFILE, "cop_points": [{**COP, "cop": 0}]}),
        ("extra", {**PROFILE, "stages": 2}),
        ("several errors", {**PROFILE, "profile_id": "", "heat_pump_type": 1, "provenance": {}}),
    ]


def _constructed_profiles() -> list[tuple[str, Any]]:
    """Profiles whose points are instances built by ``model_construct``: the validator sees them.

    A nested instance is taken as it is (``revalidate_instances="never"``), so the model
    validator of the profile compares what the validators of the points would refuse.
    """

    def cop(outdoor: float, delivery: float, value: float) -> Any:
        return hp.HeatPumpCOPPoint.model_construct(
            outdoor_temperature_c=outdoor, delivery_temperature_c=delivery, cop=value
        )

    def capacity(outdoor: float, delivery: float, power: float) -> Any:
        return hp.HeatPumpCapacityPoint.model_construct(
            outdoor_temperature_c=outdoor, delivery_temperature_c=delivery, thermal_power_w=power
        )

    def operating(outdoor: float, delivery: float, heat: float, electric: float) -> Any:
        return hp.HeatPumpOperatingPoint.model_construct(
            outdoor_temperature_c=outdoor,
            delivery_temperature_c=delivery,
            thermal_power_w=heat,
            electric_power_w=electric,
            point_id="c",
            source="s",
            quality_flags=(),
        )

    return [
        (
            "nan cop coordinates",
            {**PROFILE, "cop_points": [cop(nan(), 35.0, 1.0), cop(nan(), 35.0, 2.0)]},
        ),
        (
            "nan max coordinates",
            {
                **PROFILE,
                "thermal_max_points": [capacity(1.0, nan(), 1.0), capacity(1.0, nan(), 2.0)],
            },
        ),
        (
            "nan max power",
            {
                **PROFILE,
                "thermal_max_points": [capacity(1.0, 2.0, nan())],
                "thermal_min_points": [capacity(1.0, 2.0, 5.0)],
            },
        ),
        (
            "nan min power",
            {
                **PROFILE,
                "thermal_max_points": [capacity(1.0, 2.0, 5.0)],
                "thermal_min_points": [capacity(1.0, 2.0, nan())],
            },
        ),
        (
            "negative min above max",
            {
                **PROFILE,
                "thermal_max_points": [capacity(1.0, 2.0, -5.0)],
                "thermal_min_points": [capacity(1.0, 2.0, -4.0)],
            },
        ),
        (
            "nan operating heats",
            {
                **PROFILE,
                "operating_points": [
                    operating(1.0, 2.0, nan(), 5.0),
                    operating(1.0, 2.0, nan(), 4.0),
                    operating(1.0, 2.0, 3.0, 9.0),
                ],
            },
        ),
        (
            "nan operating electric",
            {
                **PROFILE,
                "operating_points": [
                    operating(1.0, 2.0, 1.0, nan()),
                    operating(1.0, 2.0, 2.0, 1.0),
                ],
            },
        ),
        (
            "inf operating heats",
            {
                **PROFILE,
                "operating_points": [
                    operating(1.0, 2.0, float("inf"), 5.0),
                    operating(1.0, 2.0, 3.0, 9.0),
                ],
            },
        ),
        (
            "nan operating slices",
            {
                **PROFILE,
                "operating_points": [
                    operating(nan(), 2.0, 1.0, 5.0),
                    operating(nan(), 2.0, 2.0, 1.0),
                ],
            },
        ),
        (
            "operating heats unsorted",
            {
                **PROFILE,
                "operating_points": [
                    operating(1.0, 2.0, 5.0, 9.0),
                    operating(1.0, 2.0, 1.0, 1.0),
                    operating(1.0, 2.0, 3.0, 2.0),
                ],
            },
        ),
    ]


def _validate_case() -> Case:
    """Return the case of ``validate`` over every model."""
    case = Case(
        "heatpump/models/validate",
        validate,
        "model_validate, strict model_validate and model_validate_json of the heat-pump models: "
        "finite strict numbers, bounds, identifiers, literals, lengths, extra keys and the "
        "model validators with every branch.",
    )
    _calls(case, "HeatPumpCOPPoint", _point_inputs("cop", "gt"))
    _calls(case, "HeatPumpCapacityPoint", _point_inputs("thermal_power_w", "ge"))
    # strict=False overrides the strictness of FiniteNumber.
    ones = {"outdoor_temperature_c": 1, "delivery_temperature_c": 1, "cop": 1}
    for label, value in [("ints", ones), ("strings", {name: "1" for name in ones}), ("bools", {name: True for name in ones})]:  # fmt: skip
        for kind in ("python", "lax", "strict"):
            case.call(
                f"HeatPumpCOPPoint {kind} all {label}", "HeatPumpCOPPoint", encode(value), kind
            )
    _calls(
        case,
        "HeatPumpOperatingPoint",
        [
            ("full", {**OPERATING, "quality_flags": ["a", "b"]}),
            ("defaults", OPERATING),
            ("blank id", {**OPERATING, "point_id": " "}),
            ("blank source", {**OPERATING, "source": "\n\x1c"}),
            ("empty id", {**OPERATING, "point_id": ""}),
            ("id not a str", {**OPERATING, "point_id": 1}),
            ("zero heat", {**OPERATING, "thermal_power_w": 0.0}),
            ("negative electric", {**OPERATING, "electric_power_w": -1.0}),
            ("flags list of ints", {**OPERATING, "quality_flags": [1]}),
            ("flags a str", {**OPERATING, "quality_flags": "ab"}),
            ("flags tuple", {**OPERATING, "quality_flags": ("x",)}),
            ("extra", {**OPERATING, "unit": "W"}),
        ],
    )
    _calls(
        case,
        "HeatPumpProvenance",
        [
            ("minimal", PROVENANCE),
            (
                "full",
                {
                    **PROVENANCE,
                    "source_sha256": "0123456789abcdef" * 4,
                    "electric_power_basis": "compressor_only",
                    "assumptions": ["a"],
                },
            ),
            ("sha upper case", {**PROVENANCE, "source_sha256": "A" * 64}),
            ("sha short", {**PROVENANCE, "source_sha256": "a" * 63}),
            ("sha newline", {**PROVENANCE, "source_sha256": "a" * 64 + "\n"}),
            ("sha int", {**PROVENANCE, "source_sha256": 5}),
            ("quality unknown", {**PROVENANCE, "quality": "guessed"}),
            ("basis unknown", {**PROVENANCE, "electric_power_basis": "x"}),
            ("blank source", {**PROVENANCE, "source": "  "}),
            ("empty source", {**PROVENANCE, "source": ""}),
            ("missing", {}),
        ],
    )
    _calls(case, "HeatPumpProfile", _profile_inputs())
    _calls(case, "HeatPumpProfile", _constructed_profiles(), strict=False)
    _calls(
        case,
        "HeatPumpDefrostSettings",
        [
            ("defaults", {}),
            (
                "full",
                {
                    "mode": "frost_physics",
                    "allow_unknown_cop_basis": True,
                    "frost_rate_per_run_hour": 0.3,
                    "frost_zone_full_below_c": -2,
                    "frost_zone_end_c": 6.5,
                    "frost_humidity_gate_start_percent": 70,
                    "frost_humidity_gate_full_percent": 95.5,
                    "frost_energy_per_defrost_kwh": 0.29,
                },
            ),
            ("mode unknown", {"mode": "on"}),
            ("consent int", {"allow_unknown_cop_basis": 1}),
            ("rate negative", {"frost_rate_per_run_hour": -0.1}),
            ("rate zero", {"frost_rate_per_run_hour": 0.0}),
            ("zone equal", {"frost_zone_full_below_c": 5.0}),
            ("zone inverted", {"frost_zone_end_c": 0.5}),
            ("gate equal", {"frost_humidity_gate_start_percent": 100}),
            ("gate inverted", {"frost_humidity_gate_full_percent": 50}),
            ("gate above 100", {"frost_humidity_gate_full_percent": 100.5}),
            ("gate below 0", {"frost_humidity_gate_start_percent": -1}),
            ("energy zero", {"frost_energy_per_defrost_kwh": 0}),
            ("energy nan", {"frost_energy_per_defrost_kwh": nan()}),
            (
                "both ramps wrong",
                {"frost_zone_end_c": 0.0, "frost_humidity_gate_full_percent": 0.0},
            ),
        ],
    )
    _calls(
        case,
        "HeatPumpPerformance",
        [
            ("minimal", PERFORMANCE),
            (
                "full",
                {
                    **PERFORMANCE,
                    "min_electric_power_w": 100.0,
                    "min_thermal_power_w": 300.0,
                    "dew_point_c": -3.5,
                    "estimated_evaporator_temperature_c": -10.0,
                    "defrost_multiplier": 0.85,
                    "defrost_rate_per_hour": 0.0,
                },
            ),
            ("cop zero", {**PERFORMANCE, "cop": 0.0}),
            ("cop nan", {**PERFORMANCE, "cop": nan()}),
            ("multiplier above 1", {**PERFORMANCE, "defrost_multiplier": 1.0000000000000002}),
            ("multiplier zero", {**PERFORMANCE, "defrost_multiplier": 0.0}),
            ("negative minimum", {**PERFORMANCE, "min_thermal_power_w": -1.0}),
            ("inf maximum", {**PERFORMANCE, "max_thermal_power_w": float("inf")}),
            ("dew point inf", {**PERFORMANCE, "dew_point_c": float("-inf")}),
            ("flags missing", {k: v for k, v in PERFORMANCE.items() if k != "quality_flags"}),
            ("supported int", {**PERFORMANCE, "supported": 1}),
            ("supported string", {**PERFORMANCE, "supported": "yes"}),
        ],
    )
    _calls(
        case,
        "HeatPumpElectricalSettings",
        [
            ("defaults", {}),
            (
                "zeros",
                {"standby_power_w": 0, "running_auxiliary_power_w": 0.0, "startup_energy_wh": 0},
            ),
            ("standby without boundary", {"standby_power_w": 5.0}),
            ("auxiliary without boundary", {"running_auxiliary_power_w": 1e-300}),
            ("startup without boundary", {"startup_energy_wh": 2.0}),
            ("warm-up without boundary", {"startup_warmup_seconds": 60.0}),
            (
                "outside",
                {
                    "standby_power_w": 5.0,
                    "running_auxiliary_power_w": 30.0,
                    "startup_energy_wh": 2.0,
                    "startup_warmup_seconds": 900,
                    "extras_are_outside_cop": True,
                },
            ),
            (
                "warm-up above 900",
                {"startup_warmup_seconds": 900.5, "extras_are_outside_cop": True},
            ),
            ("negative standby", {"standby_power_w": -1.0}),
            ("boundary int", {"extras_are_outside_cop": 1}),
        ],
    )
    _calls(
        case,
        "HeatPumpElectricalBreakdown",
        [
            ("full", BREAKDOWN),
            ("negative total", {**BREAKDOWN, "total_energy_wh": -1.0}),
            ("started missing", {k: v for k, v in BREAKDOWN.items() if k != "started"}),
        ],
    )
    _calls(
        case,
        "HeatPumpThermalEstimate",
        [
            ("defaults", {"thermal_power_w": 1.0, "quality_flags": []}),
            ("estimated true", {"thermal_power_w": 1.0, "estimated": True, "quality_flags": ["a"]}),
            ("estimated false", {"thermal_power_w": 1.0, "estimated": False, "quality_flags": []}),
            ("estimated 1", {"thermal_power_w": 1.0, "estimated": 1, "quality_flags": []}),
            ("negative heat", {"thermal_power_w": -0.5, "quality_flags": []}),
        ],
    )
    _calls(
        case,
        "WaterHeatingCurve",
        [
            ("full", CURVE),
            ("design at limit", {**CURVE, "design_outdoor_temperature_c": 16.0}),
            ("design above limit", {**CURVE, "design_outdoor_temperature_c": 17}),
            ("flow equal", {**CURVE, "min_flow_temperature_c": 45.0}),
            ("flow inverted", {**CURVE, "min_flow_temperature_c": 46.0}),
            ("negative gain", {**CURVE, "room_target_correction_gain": -0.1}),
            (
                "both wrong",
                {**CURVE, "design_outdoor_temperature_c": 20.0, "min_flow_temperature_c": 50.0},
            ),
        ],
    )
    _calls(
        case,
        "WaterHeatingCurveResult",
        [
            ("full", CURVE_RESULT),
            ("flow nan", {**CURVE_RESULT, "flow_temperature_c": nan()}),
            ("requested none", {**CURVE_RESULT, "heating_requested": None}),
        ],
    )
    _json(
        case,
        "HeatPumpCOPPoint",
        [
            '{"outdoor_temperature_c": 1, "delivery_temperature_c": 2.5, "cop": 3}',
            '{"outdoor_temperature_c": NaN, "delivery_temperature_c": 2.5, "cop": 3}',
            '{"outdoor_temperature_c": "1", "delivery_temperature_c": 2.5, "cop": 3}',
            '{"outdoor_temperature_c": 1, "delivery_temperature_c": 2.5, "cop": Infinity}',
        ],
    )
    _json(case, "HeatPumpProfile", [json.dumps(PROFILE), json.dumps({**PROFILE, "cop_points": []})])
    _json(
        case,
        "HeatPumpOperatingPoint",
        [
            json.dumps({**OPERATING, "quality_flags": ["q"]}),
            json.dumps({**OPERATING, "point_id": 3}),
        ],
    )
    _json(
        case, "HeatPumpElectricalSettings", ['{"standby_power_w": 1, "extras_are_outside_cop": 1}']
    )
    return case


def _random_profiles(count: int) -> tuple[list[str], list[Any]]:
    """Return ``count`` random profiles that reach every check of ``validate_maps``.

    Coordinates come from a few levels, so duplicates and shared slices occur; heats and
    electric powers have full mantissas.
    """
    rng = np.random.default_rng(SEED)
    levels = [-15.0, -7.0, 2.0, 7.0, 0.0, -0.0]
    deliveries = [35.0, 45.0, 55.0]
    datas: list[Any] = []

    def coordinate() -> tuple[float, float]:
        return (
            levels[int(rng.integers(len(levels)))],
            deliveries[int(rng.integers(len(deliveries)))],
        )

    for index in range(count):
        cop_points = []
        for _ in range(int(rng.integers(0, 4))):
            outdoor, delivery = coordinate()
            cop_points.append(
                {
                    "outdoor_temperature_c": outdoor,
                    "delivery_temperature_c": delivery,
                    "cop": float(rng.uniform(1.0, 6.0)),
                }
            )
        maxima = []
        for _ in range(int(rng.integers(1, 4))):
            outdoor, delivery = coordinate()
            maxima.append(
                {
                    "outdoor_temperature_c": outdoor,
                    "delivery_temperature_c": delivery,
                    "thermal_power_w": float(rng.uniform(1000.0, 9000.0)),
                }
            )
        minima = []
        for _ in range(int(rng.integers(0, 3))):
            outdoor, delivery = coordinate()
            minima.append(
                {
                    "outdoor_temperature_c": outdoor,
                    "delivery_temperature_c": delivery,
                    "thermal_power_w": float(rng.uniform(500.0, 6000.0)),
                }
            )
        operating = []
        for number in range(int(rng.integers(0, 5))):
            outdoor, delivery = coordinate()
            operating.append(
                {
                    "outdoor_temperature_c": outdoor,
                    "delivery_temperature_c": delivery,
                    "thermal_power_w": float(rng.choice([1000.0, 2000.0, rng.uniform(1.0, 5e3)])),
                    "electric_power_w": float(rng.uniform(100.0, 1500.0)),
                    "point_id": f"p{number}",
                    "source": "s",
                }
            )
        data: dict[str, Any] = {
            "profile_id": f"random-{index}",
            "heat_pump_type": "air_to_water",
            "cop_points": cop_points,
            "thermal_max_points": maxima,
            "thermal_min_points": minima,
            "provenance": PROVENANCE,
            "operating_points": operating,
        }
        if rng.uniform() < 0.3:
            data["minimum_operating_outdoor_temperature_c"] = float(rng.uniform(-20.0, 5.0))
            data["maximum_operating_outdoor_temperature_c"] = float(rng.uniform(-5.0, 30.0))
        datas.append(encode(data))
    return ["HeatPumpProfile"] * count, datas


def _repeated_case() -> Case:
    """Return the case of ``validate_repeated``: the lengths of the point lists."""
    case = Case(
        "heatpump/models/validate_repeated",
        validate_repeated,
        "HeatPumpProfile with 0, 1, 2048 and 2049 points in each list, without strict, lax, "
        "strict (tuples) and from JSON: min_length and max_length before the model "
        "validator, and the duplicate check of 2048 equal points.",
    )
    low = {**CAPACITY, "thermal_power_w": 2000.0}

    def tuples(value: Any) -> Any:
        """Return ``value`` with every list a tuple, for strict mode."""
        if isinstance(value, dict):
            return {name: tuples(item) for name, item in value.items()}
        if isinstance(value, list):
            return tuple(tuples(item) for item in value)
        return value

    for field, item in [
        ("cop_points", COP),
        ("thermal_max_points", CAPACITY),
        ("thermal_min_points", low),
        ("operating_points", OPERATING),
    ]:
        for count in (0, 1, 2048, 2049):
            for kind in ("default", "lax", "strict", "json"):
                case.call(
                    f"{field} {count} {kind}",
                    "HeatPumpProfile",
                    encode(tuples(PROFILE) if kind == "strict" else PROFILE),
                    field,
                    encode(tuples(item) if kind == "strict" else item),
                    count,
                    kind,
                )
    # The modes differ: a numeric str passes only lax, a tuple is a tuple in Python and a
    # list in JSON (input_type of float_type).
    for label, cop_value in [("cop '2.0'", "2.0"), ("cop (2.0,)", (2.0,))]:
        for kind in ("default", "lax", "strict", "json"):
            item = {**COP, "cop": cop_value}
            case.call(
                f"cop_points 1 {kind} {label}",
                "HeatPumpProfile",
                encode(tuples(PROFILE) if kind == "strict" else PROFILE),
                "cop_points",
                encode(item),
                1,
                kind,
            )
    return case


def _validate_each_case() -> Case:
    """Return the case of ``validate_each``: random profiles."""
    case = Case(
        "heatpump/models/validate_each",
        validate_each,
        "model_validate of 300 random heat-pump profiles drawn from a few coordinates, so that "
        "duplicates, shared operating slices, minima above maxima and inverted ranges occur.",
    )
    models, datas = _random_profiles(300)
    case.sweep("random profiles", ("models", "datas"), models, datas)
    return case


def _assign_case() -> Case:
    """Return the case of ``assign``: every model is frozen."""
    case = Case(
        "heatpump/models/assign",
        assign,
        "Assignment to the frozen heat-pump models: a field and an unknown attribute.",
    )
    samples = [
        ("HeatPumpCOPPoint", COP, "cop", 3.0),
        ("HeatPumpProfile", PROFILE, "profile_id", "q"),
        ("HeatPumpProfile", PROFILE, "unknown", 1),
        ("HeatPumpDefrostSettings", {}, "mode", "off"),
        ("HeatPumpElectricalSettings", {}, "standby_power_w", -1.0),
        ("WaterHeatingCurve", CURVE, "room_target_correction_gain", "x"),
    ]
    for model, data, field, value in samples:
        case.call(f"{model} {field}={value!r}", model, encode(data), field, encode(value))
    return case


def _copy_case() -> Case:
    """Return the case of ``copy``."""
    case = Case(
        "heatpump/models/copy",
        copy,
        "Equality of two validations (own private UUIDs), model_copy with updates that are "
        "not validated (a refused value, a key that is not a field) and how the copy compares.",
    )
    samples: list[tuple[str, Any, dict[str, Any]]] = [
        ("HeatPumpCOPPoint", COP, {}),
        ("HeatPumpCOPPoint", COP, {"cop": -1.0}),
        ("HeatPumpCOPPoint", COP, {"cache": 2}),
        ("HeatPumpProfile", PROFILE, {"cop_points": ()}),
        ("HeatPumpDefrostSettings", {}, {"mode": "frost_physics"}),
        ("HeatPumpElectricalSettings", {}, {"standby_power_w": 5.0}),
    ]
    for model, data, update in samples:
        case.call(f"{model} {update!r}", model, encode(data), encode(update))
    return case


def _construct_case() -> Case:
    """Return the case of ``construct``: ``model_construct()`` without and with values."""
    case = Case(
        "heatpump/models/construct",
        construct,
        "model_construct() of every heat-pump model: required fields left out, defaults set, "
        "values kept unvalidated.",
    )
    for model in MODELS:
        case.call(model, model, {})
    case.call(
        "HeatPumpCOPPoint with values",
        "HeatPumpCOPPoint",
        encode({"outdoor_temperature_c": 1, "delivery_temperature_c": nan(), "cop": -2.0}),
    )
    case.call(
        "HeatPumpThermalEstimate with values",
        "HeatPumpThermalEstimate",
        encode({"thermal_power_w": 1.0, "quality_flags": ("a",)}),
    )
    return case


def _hash_case() -> Case:
    """Return the case of ``hashable``: frozen models, and constructed ones with a list."""
    case = Case(
        "heatpump/models/hashable",
        hashable,
        "hash() of heat-pump models (PydanticBaseModel hashes the private UUID): validated "
        "frozen models, and constructed ones whose attribute is a list or a dict.",
    )
    flags: dict[str, Any] = {**OPERATING, "quality_flags": ["a"]}
    mapping: dict[str, Any] = {**COP, "cop": {"a": 1}}
    listed: dict[str, Any] = {**COP, "cop": [1]}
    samples: list[tuple[str, Any]] = [
        ("cop point", hp.HeatPumpCOPPoint.model_validate(COP)),
        ("profile", hp.HeatPumpProfile.model_validate(PROFILE)),
        ("performance", hp.HeatPumpPerformance.model_validate(PERFORMANCE)),
        ("curve", hp.WaterHeatingCurve.model_validate(CURVE)),
        ("defrost", hp.HeatPumpDefrostSettings()),
        (
            "constructed list flags",
            hp.HeatPumpOperatingPoint.model_construct(**flags),
        ),
        ("constructed dict cop", hp.HeatPumpCOPPoint.model_construct(**mapping)),
        (
            "constructed list in a nested point",
            hp.HeatPumpProfile.model_validate(PROFILE).model_copy(
                update={"cop_points": (hp.HeatPumpCOPPoint.model_construct(**listed),)}
            ),
        ),
    ]
    for label, instance in samples:
        case.call(label, encode(instance))
    return case


def _dump_case() -> Case:
    """Return the case of ``dump``."""
    case = Case(
        "heatpump/models/dump",
        dump,
        "The dumps of PydanticBaseModel (python, json mode, json.dumps) and repr of "
        "validated heat-pump models.",
    )
    samples: list[tuple[str, Any]] = [
        ("HeatPumpCOPPoint", COP),
        ("HeatPumpOperatingPoint", {**OPERATING, "quality_flags": ["a"]}),
        ("HeatPumpProfile", PROFILE),
        ("HeatPumpDefrostSettings", {}),
        ("HeatPumpPerformance", PERFORMANCE),
        ("HeatPumpElectricalSettings", {"standby_power_w": 1.5, "extras_are_outside_cop": True}),
        ("HeatPumpThermalEstimate", {"thermal_power_w": 1e300, "quality_flags": ["x"]}),
        ("WaterHeatingCurve", CURVE),
    ]
    for model, data in samples:
        case.call(model, model, encode(data))
    return case


def _describe_case() -> Case:
    """Return the case of ``describe``: the field descriptions of every model."""
    case = Case(
        "heatpump/models/describe",
        describe,
        "model_fields of the heat-pump models: defaults, descriptions, metadata, the config "
        "and the validators, which the Rust declarations state too.",
    )
    for model in MODELS:
        case.call(model, model)
    return case


def _preset_ids_case() -> Case:
    """Return the case of ``preset_ids``: the ordered values of ``HeatPumpPresetId``."""
    case = Case(
        "heatpump/models/preset_ids",
        preset_ids,
        "typing.get_args(HeatPumpPresetId) in order, which the Rust Literal declares.",
    )
    case.call("HeatPumpPresetId")
    return case


def _startup_case() -> Case:
    """Return the case of ``startup_modelled``."""
    case = Case(
        "heatpump/models/startup_modelled",
        startup_modelled,
        "HeatPumpElectricalSettings.startup_modelled: fixed energy, warm-up time, zeros, None, "
        "and constructed instances with negative and NaN values.",
    )
    values: list[tuple[str, Any]] = [
        ("defaults", {}),
        ("zeros", {"startup_energy_wh": 0.0, "startup_warmup_seconds": 0.0}),
        ("energy", {"startup_energy_wh": 1e-300, "extras_are_outside_cop": True}),
        ("warm-up", {"startup_warmup_seconds": 1.0, "extras_are_outside_cop": True}),
    ]
    for label, data in values:
        case.call(label, encode(data))
    for label, energy, warmup in [
        ("constructed negative energy", -1.0, None),
        ("constructed nan energy", nan(), None),
        ("constructed nan warm-up", None, nan()),
        ("constructed -0.0", -0.0, -0.0),
    ]:
        instance = hp.HeatPumpElectricalSettings.model_construct(
            startup_energy_wh=energy, startup_warmup_seconds=warmup
        )
        case.call(label, encode(instance))
    return case


def record() -> list[Case]:
    """Record the cases of the heat-pump models."""
    return [
        _validate_case(),
        _repeated_case(),
        _validate_each_case(),
        _assign_case(),
        _copy_case(),
        _construct_case(),
        _hash_case(),
        _dump_case(),
        _describe_case(),
        _preset_ids_case(),
        _startup_case(),
    ]
