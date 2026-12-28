"""Golden cases of the heat source settings.

The module is ``devices/settings/heatsourcesettings.py`` with the configuration models of
``devices/heatpump.py`` that it nests (``HeatPumpProfile`` and its points, the defrost and
electrical settings, the heating curve).

``rust/crates/eos-devsettings`` declares these models on ``eos-pydantic`` and ports
``HeatPumpConfiguration.resolve_profile`` and ``HeatPumpElectricalSettings.startup_modelled``.

The preset catalog of ``devices/heatpump.py`` is not ported. The case ``catalog`` records
its entries as the packaged JSON files hold them; the Rust tests validate them with
``HeatPumpProfile`` as ``_read_catalog`` does, and the case ``validate`` validates each
entry once.

``HeatSourceSettings.drop_retired_fields`` logs a warning while it validates; the case
``drop_retired_fields`` records the outcome with the logged warnings.
"""

import contextlib
import json
from importlib.resources import files
from typing import Any, Iterator

from loguru import logger

from akkudoktoreos.devices.heatpump import (
    HeatPumpCapacityPoint,
    HeatPumpCOPPoint,
    HeatPumpDefrostSettings,
    HeatPumpElectricalSettings,
    HeatPumpOperatingPoint,
    HeatPumpProfile,
    HeatPumpProvenance,
    WaterHeatingCurve,
)
from akkudoktoreos.devices.settings.heatsourcesettings import (
    HeatPumpConfiguration,
    HeatSourceSettings,
)
from parity import devsettingscodec as codec
from parity.case import Case
from parity.pydanticcodec import encode

REGISTRY = codec.Registry(
    [
        HeatPumpCOPPoint,
        HeatPumpCapacityPoint,
        HeatPumpOperatingPoint,
        HeatPumpProvenance,
        HeatPumpProfile,
        HeatPumpDefrostSettings,
        HeatPumpElectricalSettings,
        WaterHeatingCurve,
        HeatPumpConfiguration,
        HeatSourceSettings,
    ]
)
KINDS = ("python", "strict", "json", "json_strict")
CATALOG_FILES = (
    "heatpumppresets.json",
    "heatpumpmanufacturerpresets.json",
    "heatpumpmeasuredpresets.json",
)


def catalog() -> dict[str, Any]:
    """Return the entries of the preset catalog as the packaged JSON files hold them."""
    entries: dict[str, Any] = {}
    for filename in CATALOG_FILES:
        data = json.loads(files("akkudoktoreos").joinpath(filename).read_text("utf-8"))
        entries.update(data["profiles"])
    return entries


CATALOG = catalog()


@contextlib.contextmanager
def _logs() -> Iterator[list[list[str]]]:
    """Collect ``[level, message]`` of the warnings and errors logged while the block runs."""
    records: list[list[str]] = []
    handler = logger.add(
        lambda message: records.append([message.record["level"].name, message.record["message"]]),
        level="WARNING",
        format="{message}",
    )
    try:
        yield records
    finally:
        logger.remove(handler)


# --------------------------------------------------------------------------------------
# Model cases
# --------------------------------------------------------------------------------------


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model``, see ``devsettingscodec.validate``."""
    return codec.validate(REGISTRY, model, data, kind)


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data`` and assign ``value`` to ``field``, see ``devsettingscodec.assign``."""
    return codec.assign(REGISTRY, model, data, field, value)


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Return the dumps of a validated model, see ``devsettingscodec.dump``."""
    return codec.dump(REGISTRY, model, data, options)


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of a model, see ``devsettingscodec.describe``."""
    return codec.describe(REGISTRY, model)


def drop_retired_fields(data: Any) -> dict[str, Any]:
    """Validate ``data`` with ``HeatSourceSettings``: the outcome and the logged warnings."""
    with _logs() as logs:
        outcome = codec.validate(REGISTRY, "HeatSourceSettings", data, "python")
    return {"outcome": outcome, "logs": logs}


# --------------------------------------------------------------------------------------
# Methods
# --------------------------------------------------------------------------------------


def resolve_profile(document: Any, construct: bool) -> Any:
    """``HeatPumpConfiguration.resolve_profile`` of a validated or constructed document.

    The document is in the tagged form of ``parity/pydanticcodec.py``, so that a
    constructed configuration can hold values of any type.
    """
    values = REGISTRY.decode(document)
    if construct:
        configuration = HeatPumpConfiguration.model_construct(**values)
    else:
        configuration = HeatPumpConfiguration.model_validate(values)
    return encode(configuration.resolve_profile())


def startup_modelled(document: dict[str, Any]) -> bool:
    """``HeatPumpElectricalSettings.startup_modelled`` of a validated document."""
    return HeatPumpElectricalSettings.model_validate(document).startup_modelled


def measurement_quantities(document: dict[str, Any]) -> dict[str, Any]:
    """``HeatSourceSettings.measurement_quantities`` in its order, and ``measurement_keys``."""
    source = HeatSourceSettings.model_validate(document)
    return {
        "quantities": [list(pair) for pair in source.measurement_quantities.items()],
        "keys": source.measurement_keys,
    }


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------


def _cop(outdoor: float, delivery: float, cop: Any) -> dict[str, Any]:
    return {"outdoor_temperature_c": outdoor, "delivery_temperature_c": delivery, "cop": cop}


def _capacity(outdoor: float, delivery: float, power: Any) -> dict[str, Any]:
    return {
        "outdoor_temperature_c": outdoor,
        "delivery_temperature_c": delivery,
        "thermal_power_w": power,
    }


def _operating(outdoor: float, heat: float, electric: float, point_id: str) -> dict[str, Any]:
    return {
        "outdoor_temperature_c": outdoor,
        "delivery_temperature_c": 35.0,
        "thermal_power_w": heat,
        "electric_power_w": electric,
        "point_id": point_id,
        "source": "datasheet",
    }


PROVENANCE: dict[str, Any] = {"source": "datasheet", "quality": "user_supplied"}
PROFILE: dict[str, Any] = {
    "profile_id": "custom",
    "heat_pump_type": "air_to_water",
    "cop_points": [_cop(-7.0, 35.0, 2.8), _cop(7.0, 35.0, 4.6), _cop(7.0, 55.0, 3.1)],
    "thermal_max_points": [_capacity(-7.0, 35.0, 6000.0), _capacity(7.0, 35.0, 8000.0)],
    "thermal_min_points": [_capacity(7.0, 35.0, 2500.0)],
    "provenance": PROVENANCE,
}
OPERATING_PROFILE: dict[str, Any] = {
    "profile_id": "paired",
    "heat_pump_type": "air_to_air",
    "thermal_max_points": [_capacity(2.0, 35.0, 5000.0)],
    "operating_points": [
        _operating(2.0, 4000.0, 1100.0, "A2W35"),
        _operating(2.0, 2000.0, 600.0, "A2W35-part"),
        _operating(7.0, 4000.0, 900.0, "A7W35"),
    ],
    "operating_point_interpolation": "linear_common_heat",
    "minimum_operating_outdoor_temperature_c": -20.0,
    "maximum_operating_outdoor_temperature_c": 35.0,
    "provenance": {
        "source": "lab",
        "quality": "measured",
        "source_sha256": "a" * 64,
        "electric_power_basis": "total_system",
        "assumptions": ["indoor 20 C"],
    },
    "cop_includes_defrost": True,
}
CURVE: dict[str, Any] = {
    "design_outdoor_temperature_c": -12.0,
    "heating_limit_outdoor_temperature_c": 15.0,
    "min_flow_temperature_c": 25.0,
    "max_flow_temperature_c": 45.0,
    "reference_room_temperature_c": 20.0,
    "room_target_correction_gain": 1.5,
}
ELECTRICAL: dict[str, Any] = {
    "standby_power_w": 12.0,
    "running_auxiliary_power_w": 40.0,
    "startup_energy_wh": 15.0,
    "startup_warmup_seconds": 120.0,
    "extras_are_outside_cop": True,
}
DEFROST: dict[str, Any] = {
    "mode": "frost_physics",
    "allow_unknown_cop_basis": True,
    "frost_rate_per_run_hour": 0.4,
    "frost_zone_full_below_c": -2.0,
    "frost_zone_end_c": 6.0,
    "frost_humidity_gate_start_percent": 70.0,
    "frost_humidity_gate_full_percent": 95.0,
    "frost_energy_per_defrost_kwh": 0.29,
}
CUSTOM_CONFIGURATION: dict[str, Any] = {
    "custom_profile": PROFILE,
    "delivery_temperature_c": 35.0,
    "delivery_temperature_measurement_key": "hp1-flow-temperature-degc",
    "source_temperature_c": 4.5,
    "source_temperature_measurement_key": "outdoor-temperature",
    "defrost": DEFROST,
    "electrical": ELECTRICAL,
    "heating_curve": CURVE,
}
HEATER: dict[str, Any] = {
    "device_id": "heater1",
    "max_electric_power_w": 2000.0,
    "zone_ids": ["living"],
    "enabled": True,
}
HEAT_PUMP: dict[str, Any] = {
    "device_id": "hp1",
    "kind": "heat_pump",
    "heat_pump": {"preset": "aira_8"},
    "enabled": True,
    "max_electric_power_w": 3000,
    "min_electric_power_w": 400,
    "electric_power_measurement_key": "hp1-power-w",
    "thermal_power_measurement_key": "hp1-heat-w",
    "thermal_power_is_estimated": True,
    "thermal_power_idle_electric_threshold_w": 30.0,
    "idle_power_tolerance_w": 5.0,
    "zone_ids": ["living", "bath"],
    "comfort_penalty_eur_per_kh": 80.0,
    "shortfall_price_first_eur_per_kh": 0.25,
    "shortfall_price_second_eur_per_kh": 1.5,
    "protection_penalty_eur_per_kh": 500.0,
}
CUSTOM_HEAT_PUMP: dict[str, Any] = {**HEAT_PUMP, "heat_pump": CUSTOM_CONFIGURATION}


def _calls(
    case: Case, model: str, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = KINDS
) -> None:
    for label, value in inputs:
        for kind in kinds:
            data = json.dumps(value) if kind.startswith("json") else encode(value)
            case.call(f"{model} {kind} {label}", model, data, kind)


def _broken(document: dict[str, Any], **changes: Any) -> dict[str, Any]:
    return {**document, **changes}


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _validate_case() -> Case:
    case = Case(
        "devsettings/heatsource/validate",
        validate,
        "model_validate and model_validate_json of the heat source settings and the heat "
        "pump models they nest: required fields, full documents, each constraint and "
        "validator broken once, and every entry of the preset catalog.",
    )
    point = _cop(-7.0, 35.0, 2.8)
    _calls(
        case,
        "HeatPumpCOPPoint",
        [
            ("full", point),
            ("ints", _cop(-7, 35, 3)),
            ("required", {}),
            ("cop zero", _broken(point, cop=0.0)),
            ("text", _broken(point, cop="2.8")),
            ("bool", _broken(point, cop=True)),
            ("extra", _broken(point, note="x")),
        ],
    )
    _calls(
        case,
        "HeatPumpCOPPoint",
        [("nan", _broken(point, cop=float("nan"))), ("inf", _broken(point, cop=float("inf")))],
        ("python", "strict"),
    )
    capacity = _capacity(-7.0, 35.0, 6000.0)
    _calls(
        case,
        "HeatPumpCapacityPoint",
        [
            ("full", capacity),
            ("zero", _broken(capacity, thermal_power_w=0)),
            ("negative", _broken(capacity, thermal_power_w=-1.0)),
        ],
    )
    operating = _operating(2.0, 4000.0, 1100.0, "A2W35")
    _calls(
        case,
        "HeatPumpOperatingPoint",
        [
            ("full", {**operating, "quality_flags": ["nominal", "part_load"]}),
            ("defaults", operating),
            ("blank id", _broken(operating, point_id=" ")),
            ("blank source", _broken(operating, source="\t")),
            ("blank id U+001C", _broken(operating, point_id="\x1c")),
            ("id U+200B", _broken(operating, point_id="\u200b")),
            ("empty id", _broken(operating, point_id="")),
            ("id int", _broken(operating, point_id=5)),
            ("electric zero", _broken(operating, electric_power_w=0.0)),
            ("flags text", _broken(operating, quality_flags="nominal")),
        ],
    )
    # Capacity points built as instances before the profile: they validate as its fields.
    instances = [HeatPumpCapacityPoint(**point) for point in PROFILE["thermal_max_points"]]
    _calls(
        case,
        "HeatPumpProfile",
        [("capacity point instances", {**PROFILE, "thermal_max_points": instances})],
        ("python",),
    )
    _calls(
        case,
        "HeatPumpProvenance",
        [
            ("required", PROVENANCE),
            ("full", OPERATING_PROFILE["provenance"]),
            ("quality unknown", _broken(PROVENANCE, quality="guess")),
            ("sha short", _broken(PROVENANCE, source_sha256="abc")),
            ("sha upper", _broken(PROVENANCE, source_sha256="A" * 64)),
            ("basis unknown", _broken(PROVENANCE, electric_power_basis="pump")),
            ("blank source", _broken(PROVENANCE, source="  ")),
        ],
    )
    _calls(
        case,
        "HeatPumpProfile",
        [
            ("cop map", PROFILE),
            ("operating map", OPERATING_PROFILE),
            ("no map", _broken(PROFILE, cop_points=[])),
            ("no max points", _broken(PROFILE, thermal_max_points=[])),
            ("blank id", _broken(PROFILE, profile_id=" ")),
            ("blank id U+001F", _broken(PROFILE, profile_id="\x1c\x1f")),
            ("blank provenance", _broken(PROFILE, provenance={**PROVENANCE, "source": " "})),
            (
                "duplicate cop",
                _broken(PROFILE, cop_points=[_cop(7.0, 35.0, 4.6), _cop(7.0, 35.0, 4.0)]),
            ),
            (
                "duplicate signed zero",
                _broken(PROFILE, cop_points=[_cop(0.0, 35.0, 4.6), _cop(-0.0, 35.0, 4.0)]),
            ),
            (
                "duplicate max",
                _broken(
                    PROFILE,
                    thermal_max_points=[_capacity(7.0, 35.0, 1.0), _capacity(7.0, 35.0, 2.0)],
                ),
            ),
            (
                "duplicate min",
                _broken(
                    PROFILE,
                    thermal_min_points=[_capacity(7.0, 35.0, 1.0), _capacity(7.0, 35.0, 2.0)],
                ),
            ),
            (
                "min above max",
                _broken(PROFILE, thermal_min_points=[_capacity(7.0, 35.0, 8000.5)]),
            ),
            ("min at max", _broken(PROFILE, thermal_min_points=[_capacity(7.0, 35.0, 8000.0)])),
            (
                "min elsewhere",
                _broken(PROFILE, thermal_min_points=[_capacity(12.0, 35.0, 9000.0)]),
            ),
            (
                "duplicate operating",
                _broken(
                    OPERATING_PROFILE,
                    operating_points=[
                        _operating(2.0, 4000.0, 1100.0, "a"),
                        _operating(2.0, 4000.0, 1200.0, "b"),
                    ],
                ),
            ),
            (
                "decreasing electric",
                _broken(
                    OPERATING_PROFILE,
                    operating_points=[
                        _operating(2.0, 4000.0, 1100.0, "a"),
                        _operating(2.0, 5000.0, 1000.0, "b"),
                    ],
                ),
            ),
            (
                "equal electric",
                _broken(
                    OPERATING_PROFILE,
                    operating_points=[
                        _operating(2.0, 5000.0, 1100.0, "a"),
                        _operating(2.0, 4000.0, 1100.0, "b"),
                    ],
                ),
            ),
            (
                "operating range inverted",
                _broken(
                    OPERATING_PROFILE,
                    minimum_operating_outdoor_temperature_c=10.0,
                    maximum_operating_outdoor_temperature_c=-10.0,
                ),
            ),
            ("type unknown", _broken(PROFILE, heat_pump_type="geothermal")),
            ("interpolation unknown", _broken(PROFILE, operating_point_interpolation="cubic")),
            ("defrost text", _broken(PROFILE, cop_includes_defrost="yes")),
            ("extra", _broken(PROFILE, comment="x")),
        ],
    )
    _calls(
        case,
        "HeatPumpProfile",
        [
            (
                "too many",
                _broken(PROFILE, cop_points=[_cop(float(i), 35.0, 3.0) for i in range(2049)]),
            ),
        ],
        ("json",),
    )
    _calls(
        case,
        "HeatPumpProfile",
        [(f"catalog {name}", entry) for name, entry in CATALOG.items()],
        ("python", "json"),
    )
    _calls(
        case,
        "HeatPumpDefrostSettings",
        [
            ("defaults", {}),
            ("full", DEFROST),
            ("mode unknown", {"mode": "on"}),
            ("rate negative", {"frost_rate_per_run_hour": -0.1}),
            ("zone equal", {"frost_zone_full_below_c": 5.0}),
            ("zone inverted", {"frost_zone_full_below_c": 6.0, "frost_zone_end_c": 2.0}),
            ("gate equal", {"frost_humidity_gate_start_percent": 100.0}),
            ("gate above", {"frost_humidity_gate_full_percent": 101.0}),
            ("energy zero", {"frost_energy_per_defrost_kwh": 0}),
            ("consent int", {"allow_unknown_cop_basis": 1}),
        ],
    )
    _calls(
        case,
        "HeatPumpElectricalSettings",
        [
            ("defaults", {}),
            ("full", ELECTRICAL),
            ("zeros inside", {"standby_power_w": 0.0, "startup_energy_wh": 0}),
            ("standby inside", {"standby_power_w": 5.0}),
            ("warmup inside", {"startup_warmup_seconds": 30.0}),
            ("warmup above", {"startup_warmup_seconds": 901.0, "extras_are_outside_cop": True}),
            ("negative", {"running_auxiliary_power_w": -1.0}),
        ],
    )
    _calls(
        case,
        "WaterHeatingCurve",
        [
            ("full", CURVE),
            ("required", {}),
            ("design at limit", _broken(CURVE, design_outdoor_temperature_c=15.0)),
            ("flow inverted", _broken(CURVE, min_flow_temperature_c=50.0)),
            ("flow equal", _broken(CURVE, min_flow_temperature_c=45.0)),
            ("gain negative", _broken(CURVE, room_target_correction_gain=-0.5)),
        ],
    )
    _calls(
        case,
        "HeatPumpConfiguration",
        [
            ("preset", {"preset": "aira_8"}),
            ("custom", CUSTOM_CONFIGURATION),
            ("neither", {}),
            ("both", {"preset": "lg_12", "custom_profile": PROFILE}),
            ("preset unknown", {"preset": "aira_9"}),
            ("blank key", {"preset": "lg_12", "delivery_temperature_measurement_key": " "}),
            ("empty key", {"preset": "lg_12", "delivery_temperature_measurement_key": ""}),
            ("blank source key", {"preset": "lg_12", "source_temperature_measurement_key": " "}),
            ("broken profile", {"custom_profile": _broken(PROFILE, cop_points=[])}),
            (
                "broken curve",
                {"preset": "lg_12", "heating_curve": {**CURVE, "max_flow_temperature_c": 0.0}},
            ),
            ("extra", {"preset": "lg_12", "flow": 35}),
        ],
    )
    _calls(
        case,
        "HeatPumpConfiguration",
        [("delivery inf", {"preset": "lg_12", "delivery_temperature_c": float("inf")})],
        ("python", "strict"),
    )
    # Instances of the nested models, as an in-process caller builds them.
    _calls(
        case,
        "HeatPumpConfiguration",
        [
            (
                "instances",
                {
                    "preset": "aira_8",
                    "electrical": HeatPumpElectricalSettings(),
                    "defrost": HeatPumpDefrostSettings(),
                    "heating_curve": WaterHeatingCurve(**CURVE),
                },
            ),
            ("custom instance", {"custom_profile": HeatPumpProfile(**PROFILE)}),
        ],
        ("python", "strict"),
    )
    _calls(
        case,
        "HeatPumpProfile",
        [
            (
                "point instances",
                {
                    **PROFILE,
                    "cop_points": [HeatPumpCOPPoint(**point) for point in PROFILE["cop_points"]],
                    "provenance": HeatPumpProvenance(**PROFILE["provenance"]),
                },
            )
        ],
        ("python", "strict"),
    )
    _calls(
        case,
        "HeatSourceSettings",
        [
            (
                "configuration instance",
                {**HEAT_PUMP, "heat_pump": HeatPumpConfiguration(preset="lg_12")},
            )
        ],
        ("python", "strict"),
    )
    _calls(
        case,
        "HeatSourceSettings",
        [
            ("required", {"device_id": "heater1", "max_electric_power_w": 1500}),
            ("heater", HEATER),
            ("heat pump", HEAT_PUMP),
            ("custom heat pump", CUSTOM_HEAT_PUMP),
            ("max missing", {"device_id": "heater1"}),
            ("max zero", _broken(HEATER, max_electric_power_w=0)),
            ("max bool", _broken(HEATER, max_electric_power_w=True)),
            ("min bool", _broken(HEATER, min_electric_power_w=False)),
            ("max text", _broken(HEATER, max_electric_power_w="2000")),
            ("min above max", _broken(HEATER, min_electric_power_w=2500.0)),
            ("min at max", _broken(HEATER, min_electric_power_w=2000)),
            ("blank device", _broken(HEATER, device_id=" ")),
            ("blank device U+001D", _broken(HEATER, device_id="\x1d")),
            ("blank zone U+001E", _broken(HEATER, zone_ids=["living", "\x1e"])),
            ("empty device", _broken(HEATER, device_id="")),
            ("blank power key", _broken(HEATER, electric_power_measurement_key=" ")),
            ("blank thermal key", _broken(HEATER, thermal_power_measurement_key="")),
            ("blank zone", _broken(HEATER, zone_ids=["living", " "])),
            ("duplicate zone", _broken(HEATER, zone_ids=["living", "living"])),
            ("enabled without zone", _broken(HEATER, zone_ids=[])),
            ("disabled without zone", _broken(HEATER, zone_ids=[], enabled=False)),
            (
                "gating without channel",
                _broken(HEATER, thermal_power_idle_electric_threshold_w=10.0),
            ),
            (
                "gating not estimated",
                _broken(
                    HEATER,
                    thermal_power_idle_electric_threshold_w=10.0,
                    thermal_power_measurement_key="heat",
                ),
            ),
            ("estimated int", _broken(HEATER, thermal_power_is_estimated=1)),
            ("heat pump without map", _broken(HEATER, kind="heat_pump")),
            ("map without heat pump", _broken(HEATER, heat_pump={"preset": "lg_12"})),
            ("kind unknown", _broken(HEATER, kind="gas")),
            ("penalty negative", _broken(HEATER, comfort_penalty_eur_per_kh=-1.0)),
            ("tolerance negative", _broken(HEATER, idle_power_tolerance_w=-0.5)),
            ("extra", _broken(HEATER, zones=["living"])),
            ("zone int", _broken(HEATER, zone_ids=[1])),
        ],
    )
    _calls(
        case,
        "HeatSourceSettings",
        [
            ("max nan", _broken(HEATER, max_electric_power_w=float("nan"))),
            ("price inf", _broken(HEATER, protection_penalty_eur_per_kh=float("inf"))),
        ],
        ("python", "strict"),
    )
    return case


def _drop_retired_fields_case() -> Case:
    case = Case(
        "devsettings/heatsource/drop_retired_fields",
        drop_retired_fields,
        "drop_retired_fields: the retired fields are dropped with a warning naming the device "
        "and the fields; other input passes unchanged.",
    )
    for label, data in (
        ("none", HEATER),
        ("all", {**HEATER, "stages": [1000, 2000], "min_run_seconds": 60, "min_pause_seconds": 30}),
        ("one", {**HEATER, "min_pause_seconds": 30}),
        ("device id none", {"device_id": None, "max_electric_power_w": 1000.0, "stages": 2}),
        ("device id int", {"device_id": 7, "max_electric_power_w": 1000.0, "stages": 2}),
        (
            "order",
            {"min_pause_seconds": 1, "device_id": "h", "stages": 1, "max_electric_power_w": 9},
        ),
        ("retired and broken", {"device_id": "h", "stages": 1}),
        ("not a dict", ["device_id", "h"]),
    ):
        case.call(label, encode(data))
    return case


def _assign_case() -> Case:
    case = Case(
        "devsettings/heatsource/assign",
        assign,
        "Assignment: the frozen heat pump models refuse it; the heat source settings run "
        "their validators again.",
    )
    for model, data, field, value in (
        ("HeatPumpCOPPoint", _cop(1.0, 35.0, 3.0), "cop", 4.0),
        ("WaterHeatingCurve", CURVE, "room_target_correction_gain", 0.0),
        ("HeatPumpConfiguration", {"preset": "lg_12"}, "preset", "aira_6"),
        ("HeatPumpConfiguration", {"preset": "lg_12"}, "preset", None),
        ("HeatPumpConfiguration", {"preset": "lg_12"}, "delivery_temperature_c", 40),
        ("HeatSourceSettings", HEATER, "max_electric_power_w", 1500),
        ("HeatSourceSettings", HEATER, "max_electric_power_w", True),
        ("HeatSourceSettings", HEATER, "min_electric_power_w", 5000.0),
        ("HeatSourceSettings", HEATER, "zone_ids", ["a", "a"]),
        ("HeatSourceSettings", HEATER, "zone_ids", []),
        ("HeatSourceSettings", HEATER, "device_id", "  "),
        ("HeatSourceSettings", HEATER, "kind", "heat_pump"),
        ("HeatSourceSettings", HEATER, "stages", 2),
    ):
        case.call(f"{model} {field}={value!r}", model, encode(data), field, encode(value))
    return case


def _dump_case() -> Case:
    case = Case(
        "devsettings/heatsource/dump",
        dump,
        "model_dump and model_dump_json of the heat source settings and the heat pump models.",
    )
    options: list[dict[str, Any]] = [
        {},
        {"mode": "json"},
        {"exclude_unset": True},
        {"exclude_defaults": True},
        {"exclude_none": True},
        {"indent": 2},
    ]
    for option in options:
        for model, label, document in (
            ("HeatPumpProfile", "operating", OPERATING_PROFILE),
            ("HeatPumpConfiguration", "custom", CUSTOM_CONFIGURATION),
            ("HeatSourceSettings", "heater", HEATER),
            ("HeatSourceSettings", "preset", HEAT_PUMP),
            ("HeatSourceSettings", "custom", CUSTOM_HEAT_PUMP),
        ):
            case.call(f"{model} {label} {option!r}", model, encode(document), option)
    return case


def _describe_case() -> Case:
    case = Case(
        "devsettings/heatsource/describe",
        describe,
        "model_fields and model_computed_fields of the heat source settings and the heat pump "
        "models.",
    )
    for model in REGISTRY.models:
        case.call(model, model)
    return case


def _catalog_case() -> Case:
    case = Case(
        "devsettings/heatsource/catalog",
        catalog,
        "The entries of the preset catalog the case resolve_profile reads, as data.",
    )
    case.call("entries")
    return case


def _method_cases() -> list[Case]:
    resolve = Case(
        "devsettings/heatsource/resolve_profile",
        resolve_profile,
        "resolve_profile: a copy of the custom profile, a preset of the catalog, the error "
        "without a map source.",
    )
    for label, document, construct in (
        ("custom", CUSTOM_CONFIGURATION, False),
        ("custom operating", {"custom_profile": OPERATING_PROFILE}, False),
        ("preset aira_8", {"preset": "aira_8"}, False),
        ("preset weishaupt_11", {"preset": "weishaupt_11"}, False),
        ("constructed without map", {}, True),
        ("constructed unknown preset", {"preset": "aira_9"}, True),
        ("constructed custom dict and preset", {"custom_profile": {}, "preset": "aira_8"}, True),
        ("constructed custom dict", {"custom_profile": {"profile_id": "x"}}, True),
        ("constructed custom list", {"custom_profile": [1]}, True),
        ("constructed custom zero", {"custom_profile": 0}, True),
        (
            "constructed custom of another model",
            {"custom_profile": HeatPumpCOPPoint(**_cop(-7.0, 35.0, 2.8))},
            True,
        ),
        ("constructed custom none", {"custom_profile": None, "preset": "aira_8"}, True),
        ("constructed preset int", {"preset": 3}, True),
        ("constructed preset float", {"preset": 3.5}, True),
        ("constructed preset bool", {"preset": True}, True),
        ("constructed preset empty", {"preset": ""}, True),
        ("constructed preset list", {"preset": []}, True),
        ("constructed preset dict", {"preset": {"a": 1}}, True),
        ("constructed preset tuple", {"preset": ("aira_8",)}, True),
        ("constructed preset tuple of a list", {"preset": ("aira_8", [])}, True),
    ):
        resolve.call(label, encode(document), construct)
    startup = Case(
        "devsettings/heatsource/startup_modelled",
        startup_modelled,
        "startup_modelled: a startup energy or warm-up time above zero.",
    )
    for label, document in (
        ("defaults", {}),
        ("energy", {"startup_energy_wh": 5.0, "extras_are_outside_cop": True}),
        ("warmup", {"startup_warmup_seconds": 10.0, "extras_are_outside_cop": True}),
        ("zeros", {"startup_energy_wh": 0.0, "startup_warmup_seconds": 0.0}),
        ("standby only", {"standby_power_w": 3.0, "extras_are_outside_cop": True}),
    ):
        startup.call(label, document)
    quantities = Case(
        "devsettings/heatsource/measurement_quantities",
        measurement_quantities,
        "measurement_quantities and measurement_keys: the powers, then the temperatures of the "
        "heat pump; an unset key does not count, a key bound twice keeps its first quantity.",
    )
    temperatures = {
        "delivery_temperature_measurement_key": "hp1-flow-c",
        "source_temperature_measurement_key": "hp1-source-c",
    }
    for label, document in (
        ("heater", HEATER),
        ("heater power", {**HEATER, "electric_power_measurement_key": "heater1-w"}),
        ("heat pump", HEAT_PUMP),
        ("all", {**HEAT_PUMP, "heat_pump": {"preset": "aira_8", **temperatures}}),
        (
            "unset",
            {
                **HEAT_PUMP,
                "thermal_power_measurement_key": None,
                "thermal_power_is_estimated": False,
                "thermal_power_idle_electric_threshold_w": None,
                "heat_pump": {
                    "preset": "aira_8",
                    "source_temperature_measurement_key": "hp1-source-c",
                },
            },
        ),
        (
            "twice",
            {
                **HEAT_PUMP,
                "heat_pump": {
                    "preset": "aira_8",
                    "delivery_temperature_measurement_key": "hp1-heat-w",
                    "source_temperature_measurement_key": "outdoor",
                },
            },
        ),
    ):
        quantities.call(label, document)
    return [resolve, startup, quantities]


def record() -> list[Case]:
    """Return the golden cases of the heat source settings."""
    return [
        _validate_case(),
        _drop_retired_fields_case(),
        _assign_case(),
        _dump_case(),
        _describe_case(),
        _catalog_case(),
        *_method_cases(),
    ]
