"""Golden cases of the home appliance settings.

The module is ``devices/settings/homeappliancesettings.py`` with the enums and the load
validator of ``devices/devicesabc.py`` it uses.
"""

import json
import math
from types import SimpleNamespace
from typing import Any, Optional

from akkudoktoreos.config.configabc import validating_with
from akkudoktoreos.devices.devicesabc import (
    ConsumerDeadlinePolicy,
    ConsumerScheduleMode,
)
from akkudoktoreos.devices.devicesabc import (
    validate_home_appliance_load_definition as load_definition,
)
from akkudoktoreos.devices.settings.homeappliancesettings import HomeApplianceCommonSettings
from parity import devsettingscodec as codec
from parity.case import Case
from parity.pydanticcodec import encode

REGISTRY = codec.Registry(
    [HomeApplianceCommonSettings],
    enums=[ConsumerScheduleMode, ConsumerDeadlinePolicy],
)
KINDS = ("python", "strict", "json", "json_strict")
MODEL = "HomeApplianceCommonSettings"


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


def to_site_datetime(document: dict[str, Any], timezone: Optional[str]) -> list[Any]:
    """``to_site_datetime`` in the validators of the bounds, with ``general.timezone``."""
    with validating_with(SimpleNamespace(timezone=timezone)):
        settings = HomeApplianceCommonSettings.model_validate(document)
    return [
        None if moment is None else [moment.isoformat(), moment.timezone_name]
        for moment in (settings.earliest_start_datetime, settings.deadline_datetime)
    ]


def validate_home_appliance_load_definition(
    load_profile_power_w: Any,
    load_profile_interval_seconds: Any,
    consumption_wh: Any,
    duration_h: Any,
) -> None:
    """``validate_home_appliance_load_definition`` of ``devices/devicesabc.py``.

    The arguments are in the tagged form of ``parity/pydanticcodec.py``, so that values of
    any type (big ints, tuples, bytes) reach the function as Python values.
    """
    load_definition(
        load_profile_power_w=REGISTRY.decode(load_profile_power_w),
        load_profile_interval_seconds=REGISTRY.decode(load_profile_interval_seconds),
        consumption_wh=REGISTRY.decode(consumption_wh),
        duration_h=REGISTRY.decode(duration_h),
    )


APPLIANCE: dict[str, Any] = {"device_id": "dishwasher"}
FULL: dict[str, Any] = {
    "device_id": "washing_machine",
    "consumption_wh": 2000,
    "duration_h": 2,
    "num_cycles": 2,
    "min_cycle_gap_h": 1,
    "cycles_completed_measurement_key": "washer.cycles",
    "run_started_measurement_key": "washer.started",
    "schedule_mode": "DAILY",
    "deadline_policy": "STRICT",
}
PROFILE: dict[str, Any] = {
    "device_id": "dryer",
    "load_profile_power_w": [200.0, 2000, 1800.5, 0.0],
    "load_profile_interval_seconds": 900,
}


def _calls(case: Case, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = KINDS) -> None:
    for label, value in inputs:
        if isinstance(value, dict):
            # The default factory of device_id draws a random id.
            value = {"device_id": "dishwasher", **value}
        for kind in kinds:
            data = json.dumps(value) if kind.startswith("json") else encode(value)
            case.call(f"{MODEL} {kind} {label}", MODEL, data, kind)


def _validate_case() -> Case:
    case = Case(
        "devsettings/homeappliance/validate",
        validate,
        "model_validate and model_validate_json of the home appliance settings: defaults, "
        "full documents, the explicit load profile, each constraint and every rule of the "
        "load definition broken once.",
    )
    _calls(
        case,
        [
            ("defaults", APPLIANCE),
            ("full", FULL),
            ("profile", PROFILE),
            ("profile with interval default", {"load_profile_power_w": [500.0]}),
            ("profile and consumption", {**PROFILE, "consumption_wh": 1000}),
            ("profile and duration", {**PROFILE, "duration_h": 1}),
            ("profile and none fallback", {**PROFILE, "consumption_wh": None, "duration_h": None}),
            ("profile none", {"load_profile_power_w": None}),
            ("consumption none", {"consumption_wh": None}),
            ("duration none", {"duration_h": None}),
            ("both none", {"consumption_wh": None, "duration_h": None}),
            ("profile empty", {"load_profile_power_w": []}),
            ("profile negative", {"load_profile_power_w": [100.0, -0.5]}),
            ("profile negative zero", {"load_profile_power_w": [-0.0]}),
            ("profile text", {"load_profile_power_w": ["100", "200.5"]}),
            ("profile scalar", {"load_profile_power_w": 100.0}),
            ("interval zero", {**PROFILE, "load_profile_interval_seconds": 0}),
            ("interval without profile", {"load_profile_interval_seconds": 60}),
            ("consumption zero", {"consumption_wh": 0}),
            ("consumption float", {"consumption_wh": 1500.0}),
            ("consumption fraction", {"consumption_wh": 1500.5}),
            ("consumption huge", {"consumption_wh": 10**30}),
            ("duration 24", {"duration_h": 24}),
            ("duration 25", {"duration_h": 25}),
            ("cycles zero", {"num_cycles": 0}),
            ("cycles none", {"num_cycles": None}),
            ("gap negative", {"min_cycle_gap_h": -1}),
            ("mode unknown", {"schedule_mode": "WEEKLY"}),
            ("mode lower", {"schedule_mode": "daily"}),
            ("policy unknown", {"deadline_policy": "LAX"}),
            ("key empty", {"cycles_completed_measurement_key": ""}),
            ("key int", {"run_started_measurement_key": 3}),
            ("device id int", {"device_id": 7}),
        ],
    )
    _calls(
        case,
        [
            ("profile nan", {"load_profile_power_w": [100.0, math.nan]}),
            ("profile inf", {"load_profile_power_w": [math.inf]}),
            ("mode member", {"schedule_mode": ConsumerScheduleMode.DAILY}),
            ("policy member", {"deadline_policy": ConsumerDeadlinePolicy.STRICT}),
        ],
        ("python", "strict"),
    )
    return case


def _assign_case() -> Case:
    case = Case(
        "devsettings/homeappliance/assign",
        assign,
        "Assignment to the home appliance settings (validate_assignment): the model "
        "validators run again.",
    )
    for data, field, value in (
        (APPLIANCE, "consumption_wh", 1200),
        (APPLIANCE, "consumption_wh", None),
        (APPLIANCE, "load_profile_power_w", [100.0]),
        (PROFILE, "load_profile_power_w", []),
        (PROFILE, "load_profile_power_w", None),
        (FULL, "schedule_mode", "ONCE"),
        (FULL, "deadline_policy", "SOMETIMES"),
        (FULL, "num_cycles", 3),
        (FULL, "duration_h", 0),
    ):
        case.call(
            f"{data['device_id']} {field}={value!r}", MODEL, encode(data), field, encode(value)
        )
    return case


def _dump_case() -> Case:
    case = Case(
        "devsettings/homeappliance/dump",
        dump,
        "model_dump and model_dump_json of the home appliance settings with the computed fields.",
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
        for label, document in (("defaults", APPLIANCE), ("full", FULL), ("profile", PROFILE)):
            case.call(f"{label} {option!r}", MODEL, encode(document), option)
    for label, document in (
        ("empty keys", {**APPLIANCE, "cycles_completed_measurement_key": ""}),
        ("member mode", {**APPLIANCE, "schedule_mode": ConsumerScheduleMode.DAILY}),
    ):
        case.call(label, MODEL, encode(document), {"mode": "json"})
    return case


def _to_site_datetime_case() -> Case:
    case = Case(
        "devsettings/homeappliance/to_site_datetime",
        to_site_datetime,
        "The bounds of a run without timezone, read in general.timezone (UTC for a location "
        "without one), and with an offset, which keeps its instant.",
    )
    for timezone in ("America/New_York", None):
        for label, start, deadline in (
            ("both", "2026-07-15T20:00:00", "2026-07-16 03:00"),
            ("start with offset", "2026-07-15T20:00:00+02:00", "2026-07-15T19:00:00"),
            ("no deadline", "2026-07-15T20:00:00Z", None),
        ):
            document = {
                **APPLIANCE,
                "earliest_start_datetime": start,
                "deadline_datetime": deadline,
            }
            case.call(f"{timezone} {label}", document, timezone)
    return case


def _describe_case() -> Case:
    case = Case(
        "devsettings/homeappliance/describe",
        describe,
        "model_fields and model_computed_fields of the home appliance settings.",
    )
    case.call(MODEL, MODEL)
    return case


def _load_definition_case() -> Case:
    case = Case(
        "devsettings/homeappliance/validate_home_appliance_load_definition",
        validate_home_appliance_load_definition,
        "validate_home_appliance_load_definition: conflicting, incomplete and invalid "
        "definitions, also with values the fields do not admit.",
    )
    for label, args in (
        ("fallback", (None, None, 3000, 3)),
        ("fallback floats", (None, None, 0.5, 0.25)),
        ("profile", ([100.0, 0.0], 900, None, None)),
        ("both", ([100.0], None, 3000, None)),
        ("incomplete", (None, None, None, 3)),
        ("nothing", (None, None, None, None)),
        ("interval zero", ([1.0], 0, None, None)),
        ("interval negative", ([1.0], -60, None, None)),
        ("interval zero and empty", ([], 0, None, None)),
        ("empty", ([], None, None, None)),
        ("none value", ([1.0, None], None, None, None)),
        ("nan before negative", ([-1.0, math.nan], None, None, None)),
        ("negative before nan", ([math.nan, -1.0], None, None, None)),
        ("negative infinity", ([-math.inf], None, None, None)),
        ("ints", ([1, 0, 2], 60, None, None)),
        ("interval false", ([1.2], False, None, None)),
        ("interval false and empty", ([], False, None, None)),
        ("interval true", ([1.2], True, None, None)),
        ("interval negative zero", ([1.2], -0.0, None, None)),
        ("interval negative float", ([1.2], -1.5, None, None)),
        ("interval float", ([1.2], 0.5, None, None)),
        ("interval nan", ([1.2], math.nan, None, None)),
        ("interval text", ([1], "1", None, None)),
        ("interval list", ([1], [1], None, None)),
        ("interval huge", ([1], 10**400, None, None)),
        ("interval huge negative", ([1], -(10**400), None, None)),
        ("text element", (["foo"], 1, None, None)),
        ("list element", ([[1]], 1, None, None)),
        ("bytes element", ([b"1"], None, None, None)),
        ("bool element", ([True, False], 1, None, None)),
        ("huge element", ([10**400], 1, None, None)),
        ("negative zero element", ([-0.0], None, None, None)),
        ("profile text", ("ab", 1, None, None)),
        ("profile empty text", ("", None, None, None)),
        ("profile int", (5, 1, None, None)),
        ("profile dict", ({"a": 1}, None, None, None)),
        ("profile tuple", ((1, 2.5), None, None, None)),
        ("profile bytes", (b"ab", None, None, None)),
        ("profile false", (False, None, None, None)),
        ("profile enum", (ConsumerScheduleMode.DAILY, 1, None, None)),
    ):
        case.call(label, *(encode(arg) for arg in args))
    return case


def record() -> list[Case]:
    """Return the golden cases of the home appliance settings."""
    return [
        _validate_case(),
        _assign_case(),
        _dump_case(),
        _to_site_datetime_case(),
        _describe_case(),
        _load_definition_case(),
    ]
