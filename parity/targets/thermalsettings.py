"""Golden cases of ``thermal/thermalsettings.py``.

The validation and description of the four settings models are in ``thermalmodels``.
``assign`` builds an instance (validated, or by ``model_construct`` if ``construct``) and
assigns one field (``validate_assignment`` of ``PydanticBaseModel``), recording the encoded
instance after it or the exception. ``measurement_quantities`` reads the property of a
validated instance. ``require_thermal_control_disabled`` takes an encoded
instance.
"""

from typing import Any

from akkudoktoreos.thermal import thermaldistribution as td
from akkudoktoreos.thermal import thermalsettings as ts
from akkudoktoreos.thermal.thermalmodels import ThermalRC2Parameters
from parity.case import Case
from parity.pydantictimecodec import decode, encode
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.thermalmodels import MODELS, _air, _instances, _water


def _value(data: Any) -> Any:
    return decode(_instances(data), MODELS)


def _construct(model: Any, **fields: Any) -> Any:
    """``model.model_construct(**fields)``, for fields that validation refuses."""
    return model.model_construct(**fields)


def _error(exc: BaseException) -> list[str]:
    return [type(exc).__name__, str(exc)]


def require_thermal_control_disabled(settings: Any) -> Any:
    """``require_thermal_control_disabled`` of the decoded settings (``None`` or the error)."""
    try:
        ts.require_thermal_control_disabled(_value(settings))
    except Exception as exc:
        return {"error": _error(exc)}
    return {"value": None}


def assign(model: str, fields: Any, construct: bool, name: str, value: Any) -> Any:
    """``setattr(instance, name, value)`` on a new instance of ``model``."""
    cls = MODELS[model]
    data = _value(fields)
    instance = cls.model_construct(**data) if construct else cls.model_validate(data)
    try:
        setattr(instance, name, _value(value))
    except Exception as exc:
        return {"error": _error(exc)}
    return {"value": encode(instance)}


def measurement_quantities(model: str, fields: Any) -> list[list[str]]:
    """Return the items of ``measurement_quantities`` of a validated instance of ``model``."""
    instance = MODELS[model].model_validate(_value(fields))
    quantities = instance.measurement_quantities
    if instance.measurement_keys != list(quantities):
        raise AssertionError("measurement_keys are the keys of measurement_quantities")
    return [[key, quantity] for key, quantity in quantities.items()]


def _quantities_case() -> Case:
    case = Case(
        "thermalsettings/measurement_quantities",
        measurement_quantities,
        "What the measurement keys of a zone and of all zones measure: every key, none, empty "
        "texts, and keys bound twice (the first wins, in a zone and across zones).",
    )
    zone = {
        "zone_id": "living",
        "room_temperature_measurement_key": "room",
        "presence_measurement_key": "presence",
        "outdoor_temperature_measurement_key": "outdoor",
        "target_measurement_key": "target",
    }
    water = {
        **zone,
        "distribution": _water(),
        "distribution_measurements": {
            "water_temperature_measurement_key": "water",
            "emitter_temperature_measurement_key": "emitter",
        },
    }
    air = {
        "zone_id": "attic",
        "presence_measurement_key": "room",
        "target_measurement_key": "presence",
        "distribution": _air(),
        "distribution_measurements": {"air_temperature_measurement_key": "air"},
    }
    twice = {
        **zone,
        "zone_id": "hall",
        "presence_measurement_key": "room",
        "target_measurement_key": "",
    }
    for label, fields in (
        ("water", water), ("air", air), ("keys bound twice", twice), ("none", {"zone_id": "z"}),
    ):  # fmt: skip
        case.call(f"zone: {label}", "ThermalZoneSettings", encode(fields))
    for label, zones in (
        ("none", []), ("water, then air", [water, air]), ("air, then water", [air, water]),
    ):  # fmt: skip
        fields = {"zones": {item["zone_id"]: item for item in zones}}
        case.call(f"common: {label}", "ThermalCommonSettings", encode(fields))
    return case


def _control_case() -> Case:
    case = Case(
        "thermalsettings/require_thermal_control_disabled",
        require_thermal_control_disabled,
        "require_thermal_control_disabled of validated and constructed settings.",
    )
    common = ts.ThermalCommonSettings
    for label, settings in (
        ("off", common()),
        ("shadow", common(mode="shadow")),
        ("control", common(mode="control")),
        ("constructed Control", _construct(common, mode="Control")),
        ("constructed int mode", _construct(common, mode=1)),
        ("a zone, no mode", ts.ThermalZoneSettings(zone_id="living")),
    ):
        case.call(label, encode(settings))
    return case


def _assign_case() -> Case:
    case = Case(
        "thermalsettings/assign",
        assign,
        "Assignments to the settings models, validated as PydanticBaseModel validates them: "
        "field and model validators, and constructed instances.",
    )
    band = {"min_temperature_c": 20.0, "target_temperature_c": 21.0, "max_temperature_c": 22.0}
    zone = {"zone_id": "living"}
    water = _water()
    for label, model, fields, construct, name, value in (
        ("zone enabled without inputs", "ThermalZoneSettings", zone, False, "enabled", True),
        ("zone enabled with inputs", "ThermalZoneSettings",
         {**zone, "room_temperature_measurement_key": "t", "comfort": band,
          "model_reference": "m"}, False, "enabled", True),
        ("zone blank key", "ThermalZoneSettings", zone, False, "presence_area_id", " \t"),
        ("zone id empty", "ThermalZoneSettings", zone, False, "zone_id", ""),
        ("zone unknown field", "ThermalZoneSettings", zone, False, "note", 1),
        ("zone window with water", "ThermalZoneSettings", {**zone, "distribution": water},
         False, "state_room_observation_window_seconds", 600),
        ("zone window with air", "ThermalZoneSettings", {**zone, "distribution": _air()},
         False, "state_room_observation_window_seconds", 600),
        ("zone blank outdoor key", "ThermalZoneSettings", zone, False,
         "outdoor_temperature_measurement_key", "\u2003"),
        ("zone observer without water", "ThermalZoneSettings", zone, False,
         "distribution_observer", {"maximum_emitter_uncertainty_c": 1.0}),
        ("zone constructed, enabled", "ThermalZoneSettings", zone, True, "enabled", True),
        ("bindings blank", "ThermalDistributionMeasurementBindings", {}, False,
         "air_temperature_measurement_key", ""),
        ("bindings text", "ThermalDistributionMeasurementBindings", {}, False,
         "air_temperature_measurement_key", "air"),
        ("observer steps 200001", "ThermalDistributionObserverSettings",
         {"maximum_emitter_uncertainty_c": 1.0}, False, "maximum_steps", 200001),
        ("common bool duration", "ThermalCommonSettings", {}, False, "plan_ttl_seconds", True),
        ("common zones", "ThermalCommonSettings", {}, False, "zones", {"living": {}}),
        ("common zones mismatch", "ThermalCommonSettings", {}, False, "zones",
         {"living": {"zone_id": "kitchen"}}),
        ("common mode control", "ThermalCommonSettings", {}, False, "mode", "control"),
        ("common block 1000", "ThermalCommonSettings", {}, False,
         "electric_power_block_seconds", 1000),
        ("common block None", "ThermalCommonSettings", {}, False,
         "electric_power_block_seconds", None),
        ("common zone instance", "ThermalCommonSettings", {}, False, "zones",
         {"living": ts.ThermalZoneSettings(zone_id="living")}),
        ("common zone instance mismatch", "ThermalCommonSettings", {}, False, "zones",
         {"living": ts.ThermalZoneSettings(zone_id="kitchen")}),
        ("common constructed zone instance, int id", "ThermalCommonSettings", {}, False,
         "zones", {"living": _construct(ts.ThermalZoneSettings, zone_id=1)}),
        ("common zone int id", "ThermalCommonSettings", {}, False, "zones",
         {"living": {"zone_id": 1}}),
        ("common zone id True for key 1", "ThermalCommonSettings", {}, False, "zones",
         {"1": {"zone_id": True}}),
        *_constructed_zones(zone, band),
    ):  # fmt: skip
        case.call(label, model, encode(fields), construct, name, encode(value))
    return case


def _constructed_zones(zone: dict[str, Any], band: dict[str, Any]) -> list[tuple[Any, ...]]:
    """Constructed zones whose model validator reads attributes the validation never sets.

    Each assigns ``presence_area_id``, which runs ``require_enabled_zone_inputs`` on the
    constructed fields.
    """
    direct, air = td.DirectDistributionSettings, td.AirDistributionSettings
    observer = ts.ThermalDistributionObserverSettings
    bindings = ts.ThermalDistributionMeasurementBindings
    rc2 = _construct(ThermalRC2Parameters)
    rows: list[tuple[str, dict[str, Any]]] = [
        ("enabled 1", {"enabled": 1}),
        ("enabled empty text", {"enabled": ""}),
        ("enabled 1 with inputs", {"enabled": 1, "room_temperature_measurement_key": "t",
                                   "comfort": band, "model_reference": "m"}),
        ("kind steam", {"distribution": _construct(direct, kind="steam")}),
        ("kind list", {"distribution": _construct(direct, kind=["air"])}),
        ("kind 1 with a window", {"distribution": _construct(direct, kind=1),
                                  "state_room_observation_window_seconds": 600}),
        ("kind 1 without a window", {"distribution": _construct(direct, kind=1)}),
        ("distribution dict", {"distribution": {"kind": "air"}}),
        ("bindings dict", {"distribution_measurements": {}}),
        ("bindings of another model", {"distribution_measurements": _construct(observer)}),
        ("air with an air binding", {"distribution": air.model_validate(_air()),
                                     "distribution_measurements": bindings(
                                         air_temperature_measurement_key="a")}),
        ("water kind without buffer attribute", {
            "distribution": _construct(air, kind="water"),
            "distribution_measurements": bindings(buffer_temperature_measurement_key="b")}),
        ("water kind, emitter binding", {
            "distribution": _construct(air, kind="water"),
            "distribution_measurements": bindings(emitter_temperature_measurement_key="e")}),
        ("air with RC2 parameters", {"distribution": air.model_validate(_air()),
                                     "model_parameters": rc2}),
        ("kind direct with RC2 parameters", {"model_parameters": rc2}),
    ]  # fmt: skip
    return [
        (f"zone constructed, {label}", "ThermalZoneSettings", {**zone, **fields}, True,
         "presence_area_id", "p")
        for label, fields in rows
    ]  # fmt: skip


def record() -> list[Case]:
    """Record the cases of the thermal settings."""
    with _bundled_zone_data(), _frozen_clock():
        return [_control_case(), _assign_case(), _quantities_case()]
