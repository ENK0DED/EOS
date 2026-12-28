"""Golden cases of ``BaseInstruction`` and the five control types of ``core/emplan.py``.

The classes of Power Envelope Based Control (PEBC), Power Profile Based Control (PPBC),
Operation Mode Based Control (OMBC), Fill Rate Based Control (FRBC) and Demand Driven Based
Control (DDBC), each instruction class with the fields, the ``accept_resource_id`` validator
and the computed ``resource_id`` of ``BaseInstruction``. For each model ``validate``
(``parity/emplanmodels.py``) records the minimal and the full input in every kind, each field
replaced by valid and invalid values, and inputs of its own; ``dump`` the dumps with their
options (of the full inputs); ``describe`` the class as pydantic holds it. ``instruction/...`` holds the abstract
``BaseInstruction``, the ids ``accept_resource_id`` makes, ``duration()`` and the dict of the
caller that the validator changes.
"""

import copy
import datetime
import enum
import random
import re
import uuid
from typing import Any

import pendulum
from pydantic import ValidationError

from akkudoktoreos.core import emplan
from parity.case import Case
from parity.emplanmodels import (
    construct,
    MODELS,
    _call,
    _decode,
    _instance,
    counted_uuids,
    describe_case,
    dump_case,
    encode,
    error_outcome,
    outcome,
    validate,
    proven_declarations,
    validate_case,
    validate_input_after,
)
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.emplanleaf import INPUTS as LEAF
from parity.targets.pydantictime import BERLIN_CTX, UTC_CTX

FOLDER = "emplan/control"

L1 = "ELECTRIC.POWER.L1"
T0 = "2024-10-27T00:00:00+02:00"  # the night of the change to winter time in Berlin
T1 = "2024-10-27T03:00:00+01:00"

NUMBER_RANGE = LEAF["NumberRange"][1]
POWER_RANGE = LEAF["PowerRange"][1]
TRANSITION = LEAF["Transition"][1]
TIMER = LEAF["Timer"][1]
ENERGY = LEAF["EnergyMeasurement"][1]
FORECAST_VALUE = LEAF["PowerForecastValue"][1]

# The items of the recorded sets, as lists: a set display of constants is a constant of
# the module, and CPython builds it again when it loads the module from its cache file,
# which can order colliding items (100 and 36, 16 and 8) differently from the first run.
# A set built from a list at run time iterates the same way in every run.
_SET_NUMBERS = [5, 1, 2, -10, 100, 36]
_FROZENSET_NUMBERS = [16, 8, 2, 0, -1, 2**61]


def _range(start: float, end: float) -> dict[str, Any]:
    return {"start_of_range": start, "end_of_range": end}


def _forecast(prefix: str, expected: float, duration: str) -> dict[str, Any]:
    return {
        "duration": duration,
        f"{prefix}_upper_limit": expected * 1.5,
        f"{prefix}_upper_95PPR": expected * 1.25,
        f"{prefix}_upper_68PPR": expected * 1.1,
        f"{prefix}_expected": expected,
        f"{prefix}_lower_68PPR": expected * 0.9,
        f"{prefix}_lower_95PPR": expected * 0.75,
        f"{prefix}_lower_limit": 0.0,
    }


def _actuator_status(mode: str) -> dict[str, Any]:
    return {
        "active_operation_mode_id": mode,
        "operation_mode_factor": 0.75,
        "previous_operation_mode_id": "idle",
        "transition_timestamp": "2024-10-27T02:30:00+01:00",
    }


# PEBC
LIMIT_RANGE = {
    "commodity_quantity": L1,
    "limit_type": "UPPER_LIMIT",
    "range_boundary": _range(0.0, 11000.0),
    "abnormal_condition_only": True,
}
ENVELOPE_ELEMENT = {"duration": "PT15M", "upper_limit": 4200.0, "lower_limit": -4200.0}
ENVELOPE = {
    "id": "env-l1",
    "commodity_quantity": L1,
    "power_envelope_elements": [
        ENVELOPE_ELEMENT,
        {"duration": "PT45M", "upper_limit": 3000.5, "lower_limit": 0.0},
    ],
}
ENVELOPE_LONG = {
    "id": "env-l2",
    "commodity_quantity": "ELECTRIC.POWER.L2",
    "power_envelope_elements": [{"duration": "P1D", "upper_limit": 1.0, "lower_limit": 0.0}],
}
PEBC_INSTRUCTION = {
    "id": "battery1@00000000-0000-4000-8000-0000000000aa",
    "execution_time": T0,
    "abnormal_condition": True,
    "type": "PEBCInstruction",
    "power_constraints_id": "pc-1",
    "power_envelopes": [ENVELOPE, ENVELOPE_LONG],
}

# PPBC
SEQUENCE_ELEMENT = {"duration": "PT30M", "power_values": [FORECAST_VALUE]}
SEQUENCE = {
    "id": "seq-eco",
    "elements": [SEQUENCE_ELEMENT, {"duration": "PT1H", "power_values": [FORECAST_VALUE]}],
    "is_interruptible": True,
    "max_pause_before": "PT2H",
    "abnormal_condition_only": False,
}
CONTAINER = {"id": "wash", "power_sequences": [SEQUENCE]}
CONTAINER_STATUS = {
    "power_profile_id": "dishwasher",
    "sequence_container_id": "wash",
    "selected_sequence_id": "seq-eco",
    "progress": "PT12M30S",
    "status": "EXECUTING",
}
PPBC_IDS = {
    "power_profile_id": "dishwasher",
    "sequence_container_id": "wash",
    "power_sequence_id": "seq-eco",
}

# OMBC
OMBC_MODE = {
    "id": "heat",
    "diagnostic_label": "Heizen",
    "power_ranges": [POWER_RANGE],
    "running_costs": NUMBER_RANGE,
    "abnormal_condition_only": False,
}
OMBC_STATUS = {"type": "OMBCStatus", **_actuator_status("heat")}
OMBC_DEFINITION = {
    "valid_from": T0,
    "operation_modes": [OMBC_MODE, {**OMBC_MODE, "id": "idle", "running_costs": None}],
    "transitions": [TRANSITION],
    "timers": [TIMER],
}

# FRBC
FRBC_MODE_ELEMENT = {
    "fill_level_range": _range(0.0, 0.5),
    "fill_rate": _range(0.0, 0.0003),
    "power_ranges": [POWER_RANGE],
    "running_costs": NUMBER_RANGE,
}
FRBC_MODE = {
    "id": "charge",
    "diagnostic_label": "Laden",
    "elements": [FRBC_MODE_ELEMENT, {**FRBC_MODE_ELEMENT, "fill_level_range": _range(0.5, 1.0)}],
    "abnormal_condition_only": False,
}
FRBC_ACTUATOR_STATUS = {"type": "FRBCActuatorStatus", **_actuator_status("charge")}
FRBC_ACTUATOR_DEFINITION = {
    "id": "inverter",
    "diagnostic_label": "Wechselrichter",
    "supported_commodities": ["ELECTRICITY"],
    "operation_modes": [FRBC_MODE],
    "transitions": [TRANSITION],
    "timers": [TIMER],
}
FRBC_ACTUATOR = {**FRBC_ACTUATOR_DEFINITION, "status": FRBC_ACTUATOR_STATUS}
LEAKAGE_ELEMENT = {"fill_level_range": _range(0.0, 1.0), "leakage_rate": 1.5e-6}
LEAKAGE = {"valid_from": T0, "elements": [LEAKAGE_ELEMENT]}
STORAGE_DEFINITION = {
    "diagnostic_label": "Akku",
    "fill_level_label": "SoC",
    "fill_level_range": _range(0.05, 0.95),
    "leakage_behaviour": LEAKAGE,
}
STORAGE_STATUS = {"type": "FRBCStorageStatus", "present_fill_level": 0.4321}
STORAGE = {
    **STORAGE_DEFINITION,
    "status": STORAGE_STATUS,
    "provides_leakage_behaviour": True,
    "provides_fill_level_target_profile": False,
    "provides_usage_forecast": True,
}
FRBC_INSTRUCTION = {
    "id": "battery1@00000000-0000-4000-8000-0000000000bb",
    "execution_time": T1,
    "abnormal_condition": False,
    "type": "FRBCInstruction",
    "actuator_id": "inverter",
    "operation_mode_id": "charge",
    "operation_mode_factor": 0.5,
    "peak_shaving_threshold_w": 8000,
}

# DDBC
DDBC_MODE = {
    "id": "boost",
    "diagnostic_label": "Boost",
    "power_ranges": [POWER_RANGE],
    "supply_range": _range(0.0, 12.5),
    "running_costs": NUMBER_RANGE,
    "abnormal_condition_only": True,
}
DDBC_ACTUATOR_STATUS = {"type": "DDBCActuatorStatus", **_actuator_status("boost")}
DDBC_ACTUATOR_DEFINITION = {
    "id": "heatpump",
    "diagnostic_label": "Wärmepumpe",
    "supported_commodities": ["ELECTRICITY", "HEAT"],
    "operation_modes": [DDBC_MODE],
    "transitions": [TRANSITION],
    "timers": [TIMER],
}
DDBC_ACTUATOR = {**DDBC_ACTUATOR_DEFINITION, "status": DDBC_ACTUATOR_STATUS}
DDBC_INSTRUCTION = {
    "id": "heatpump@00000000-0000-4000-8000-0000000000cc",
    "execution_time": T0,
    "abnormal_condition": False,
    "type": "DDBCInstruction",
    "actuator_id": "heatpump",
    "operation_mode_id": "boost",
    "operation_mode_factor": 1,
}


def _resource_inputs(minimal: dict[str, Any]) -> list[tuple[str, Any]]:
    """Inputs of ``accept_resource_id`` on an instruction class."""
    bare = {k: v for k, v in minimal.items() if k != "id"}
    return [
        ("resource_id", {**bare, "resource_id": "battery1"}),
        ("resource_id with at", {**bare, "resource_id": "site@battery1"}),
        ("resource_id and id", {**bare, "resource_id": "battery1", "id": "given"}),
        ("resource_id and empty id", {**bare, "resource_id": "battery1", "id": ""}),
        ("resource_id and None id", {**bare, "resource_id": "battery1", "id": None}),
        ("resource_id and int id", {**bare, "resource_id": "battery1", "id": 5}),
        ("empty resource_id", {**bare, "resource_id": ""}),
        ("None resource_id", {**bare, "resource_id": None}),
        ("zero resource_id", {**bare, "resource_id": 0}),
        ("int resource_id", {**bare, "resource_id": 42}),
        ("float resource_id", {**bare, "resource_id": 1.5}),
        ("bool resource_id", {**bare, "resource_id": True}),
        ("list resource_id", {**bare, "resource_id": ["a", 1]}),
        ("enum resource_id", {**bare, "resource_id": emplan.ControlType.FILL_RATE_BASED_CONTROL}),
        ("id without at", {**bare, "id": "plain"}),
        ("id with two at", {**bare, "id": "a@b@c"}),
        ("id at end", {**bare, "id": "battery1@"}),
        ("empty id", {**bare, "id": ""}),
        ("tuple", tuple(minimal.items())),
        ("set", {"a"}),
        ("frozenset", frozenset({"a"})),
        ("bytes", b"{}"),
        ("float", 1.5),
        (
            "other model",
            emplan.PowerValue(
                commodity_quantity=emplan.CommodityQuantity.ELECTRIC_POWER_L1, value=1.0
            ),
        ),
    ]


def _instruction(minimal: dict[str, Any], full: dict[str, Any], more: list[tuple[str, Any]]) -> Any:
    return (minimal, full, _resource_inputs(minimal) + more)


# (minimal, full, more labelled inputs) of each model.
INPUTS: dict[str, tuple[dict[str, Any], dict[str, Any], list[tuple[str, Any]]]] = {
    # PEBC
    "PEBCAllowedLimitRange": (
        {k: v for k, v in LIMIT_RANGE.items() if k != "abnormal_condition_only"},
        LIMIT_RANGE,
        [("lower limit", {**LIMIT_RANGE, "limit_type": "LOWER_LIMIT"})],
    ),
    "PEBCPowerConstraints": (
        {"id": "pc-1", "valid_from": T0, "consequence_type": "VANISH",
         "allowed_limit_ranges": [LIMIT_RANGE]},
        {"id": "pc-1", "valid_from": T0, "valid_until": T1, "consequence_type": "DEFER",
         "allowed_limit_ranges": [LIMIT_RANGE, {**LIMIT_RANGE, "limit_type": "LOWER_LIMIT"}]},
        [("no ranges", {"id": "pc-1", "valid_from": T0, "consequence_type": "VANISH",
                        "allowed_limit_ranges": []})],
    ),
    "PEBCEnergyConstraints": (
        {"id": "ec-1", "valid_from": T0, "valid_until": T1, "upper_average_power": 5000.0,
         "lower_average_power": -5000.0, "commodity_quantity": L1},
        {"id": "ec-1", "valid_from": "2024-03-31T01:00:00Z", "valid_until": "2024-03-31T03:00:00+02:00",
         "upper_average_power": 1e-3, "lower_average_power": -0.0, "commodity_quantity": "HEAT.THERMAL_POWER"},
        [],
    ),
    "PEBCPowerEnvelopeElement": (
        ENVELOPE_ELEMENT,
        {"duration": "P1DT2H3M4.5S", "upper_limit": 1e6, "lower_limit": -1e6},
        [("negative duration", {**ENVELOPE_ELEMENT, "duration": "-PT1H"})],
    ),
    "PEBCPowerEnvelope": (
        {**ENVELOPE, "power_envelope_elements": [ENVELOPE_ELEMENT]},
        ENVELOPE,
        [],
    ),
    "PEBCInstruction": _instruction(
        {"execution_time": T0, "power_constraints_id": "pc-1", "power_envelopes": [ENVELOPE]},
        PEBC_INSTRUCTION,
        [("no envelopes", {**PEBC_INSTRUCTION, "power_envelopes": []})],
    ),
    # PPBC
    "PPBCPowerSequenceElement": (
        {"duration": "PT30M", "power_values": []},
        SEQUENCE_ELEMENT,
        [],
    ),
    "PPBCPowerSequence": (
        {k: v for k, v in SEQUENCE.items() if k != "max_pause_before"},
        SEQUENCE,
        [],
    ),
    "PPBCPowerSequenceContainer": ({"id": "wash", "power_sequences": []}, CONTAINER, []),
    "PPBCPowerProfileDefinition": (
        {"id": "dishwasher", "start_time": T0, "end_time": T1, "power_sequences_containers": []},
        {"id": "dishwasher", "start_time": T0, "end_time": T1,
         "power_sequences_containers": [CONTAINER, {"id": "dry", "power_sequences": []}]},
        [],
    ),
    "PPBCPowerSequenceContainerStatus": (
        {"power_profile_id": "dishwasher", "sequence_container_id": "wash", "status": "NOT_SCHEDULED"},
        CONTAINER_STATUS,
        [],
    ),
    "PPBCPowerProfileStatus": (
        {"sequence_container_status": []},
        {"type": "PPBCPowerProfileStatus", "sequence_container_status": [CONTAINER_STATUS]},
        [],
    ),
    "PPBCScheduleInstruction": _instruction(
        {"execution_time": T0, **PPBC_IDS},
        {"id": "dishwasher@x", "execution_time": T1, "abnormal_condition": False,
         "type": "PPBCScheduleInstruction", **PPBC_IDS},
        [],
    ),
    "PPBCStartInterruptionInstruction": _instruction(
        {"execution_time": T0, **PPBC_IDS},
        {"id": "dishwasher@y", "execution_time": T1, "abnormal_condition": True,
         "type": "PPBCStartInterruptionInstruction", **PPBC_IDS},
        [],
    ),
    "PPBCEndInterruptionInstruction": _instruction(
        {"execution_time": T0, **PPBC_IDS},
        {"id": "dishwasher@z", "execution_time": T1, "abnormal_condition": False,
         "type": "PPBCEndInterruptionInstruction", **PPBC_IDS},
        [],
    ),
    # OMBC
    "OMBCOperationMode": (
        {"id": "heat", "power_ranges": [], "abnormal_condition_only": False},
        OMBC_MODE,
        [],
    ),
    "OMBCStatus": (
        {"active_operation_mode_id": "heat", "operation_mode_factor": 1},
        OMBC_STATUS,
        [("factor above one", {**OMBC_STATUS, "operation_mode_factor": 1.0000001})],
    ),
    "OMBCTimerStatus": (
        {"timer_id": "min_on", "finished_at": T1},
        {"type": "OMBCTimerStatus", "timer_id": "min_on", "finished_at": "2024-10-27T02:30:00+01:00"},
        [],
    ),
    "OMBCSystemDefinition": (
        {**OMBC_DEFINITION, "operation_modes": [], "transitions": [], "timers": []},
        OMBC_DEFINITION,
        [("description instance", emplan.OMBCSystemDescription.model_validate(
            {**OMBC_DEFINITION, "status": OMBC_STATUS}))],
    ),
    "OMBCSystemDescription": (
        {**OMBC_DEFINITION, "operation_modes": [], "transitions": [], "timers": [],
         "status": OMBC_STATUS},
        {**OMBC_DEFINITION, "status": OMBC_STATUS},
        [],
    ),
    "OMBCInstruction": _instruction(
        {"execution_time": T0, "operation_mode_id": "heat", "operation_mode_factor": 0.0},
        {"id": "heatpump@1", "execution_time": T1, "abnormal_condition": False,
         "type": "OMBCInstruction", "operation_mode_id": "heat", "operation_mode_factor": 0.25},
        [("factor below zero", {"execution_time": T0, "operation_mode_id": "heat",
                                "operation_mode_factor": -1e-9})],
    ),
    # FRBC
    "FRBCOperationModeElement": (
        {k: v for k, v in FRBC_MODE_ELEMENT.items() if k != "running_costs"},
        FRBC_MODE_ELEMENT,
        [],
    ),
    "FRBCOperationMode": (
        {"id": "charge", "elements": [], "abnormal_condition_only": False},
        FRBC_MODE,
        [],
    ),
    "FRBCActuatorStatus": (
        {"active_operation_mode_id": "charge", "operation_mode_factor": 0},
        FRBC_ACTUATOR_STATUS,
        [],
    ),
    "FRBCActuatorDefinition": (
        {**FRBC_ACTUATOR_DEFINITION, "operation_modes": [], "transitions": [], "timers": []},
        FRBC_ACTUATOR_DEFINITION,
        [("description instance", emplan.FRBCActuatorDescription.model_validate(FRBC_ACTUATOR))],
    ),
    "FRBCActuatorDescription": (
        {**FRBC_ACTUATOR, "operation_modes": [], "transitions": [], "timers": []},
        FRBC_ACTUATOR,
        [],
    ),
    "FRBCEnergyStatus": ({}, {"type": "FRBCEnergyStatus", "import_total": ENERGY,
                              "export_total": ENERGY}, []),
    "FRBCStorageStatus": ({"present_fill_level": 0.0}, STORAGE_STATUS, []),
    "FRBCTimerStatus": (
        {"actuator_id": "inverter", "timer_id": "min_on", "finished_at": T1},
        {"type": "FRBCTimerStatus", "actuator_id": "inverter", "timer_id": "min_on",
         "finished_at": "2024-10-27T02:30:00+02:00"},
        [],
    ),
    "FRBCLeakageBehaviourElement": (LEAKAGE_ELEMENT, {**LEAKAGE_ELEMENT, "leakage_rate": -0.0}, []),
    "FRBCLeakageBehaviour": ({"valid_from": T0, "elements": []}, LEAKAGE, []),
    "FRBCUsageForecastElement": (
        {"duration": "PT1H", "usage_rate_expected": 0.001},
        _forecast("usage_rate", 0.001, "PT1H"),
        [],
    ),
    "FRBCUsageForecast": (
        {"start_time": T0, "elements": []},
        {"start_time": T0, "elements": [_forecast("usage_rate", 0.001, "PT1H"),
                                        _forecast("usage_rate", 2.5, "PT2H")]},
        [],
    ),
    "FRBCFillLevelTargetProfileElement": (
        {"duration": "PT4H", "fill_level_range": _range(0.8, 1.0)},
        {"duration": "P1DT6H", "fill_level_range": _range(0.2, 0.2)},
        [],
    ),
    "FRBCFillLevelTargetProfile": (
        {"start_time": T0, "elements": []},
        {"start_time": T0, "elements": [{"duration": "PT4H", "fill_level_range": _range(0.8, 1.0)}]},
        [],
    ),
    "FRBCStorageDefinition": (
        {"fill_level_range": _range(0.0, 1.0)},
        STORAGE_DEFINITION,
        [("description instance", emplan.FRBCStorageDescription.model_validate(STORAGE))],
    ),
    "FRBCStorageDescription": (
        {"fill_level_range": _range(0.0, 1.0), "status": STORAGE_STATUS,
         "provides_leakage_behaviour": False, "provides_fill_level_target_profile": False,
         "provides_usage_forecast": False},
        STORAGE,
        [],
    ),
    "FRBCInstruction": _instruction(
        {"execution_time": T1, "actuator_id": "inverter", "operation_mode_id": "charge",
         "operation_mode_factor": 1.0},
        FRBC_INSTRUCTION,
        [
            ("threshold true", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": True}),
            ("threshold false", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": False}),
            ("threshold zero", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": 0}),
            ("threshold negative", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": -0.5}),
            ("threshold negative zero", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": -0.0}),
            ("threshold text", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": "8000.5"}),
            ("threshold nan text", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": "nan"}),
            ("threshold huge", {**FRBC_INSTRUCTION, "peak_shaving_threshold_w": 1e308}),
            ("PV charge limit", {**FRBC_INSTRUCTION, "pv_charge_limit_w": 2500}),
            ("PV charge limit true", {**FRBC_INSTRUCTION, "pv_charge_limit_w": True}),
            ("PV charge limit false", {**FRBC_INSTRUCTION, "pv_charge_limit_w": False}),
            ("PV charge limit zero", {**FRBC_INSTRUCTION, "pv_charge_limit_w": 0}),
            ("PV charge limit none", {**FRBC_INSTRUCTION, "pv_charge_limit_w": None}),
            ("PV charge limit negative", {**FRBC_INSTRUCTION, "pv_charge_limit_w": -0.5}),
            ("PV charge limit negative zero", {**FRBC_INSTRUCTION, "pv_charge_limit_w": -0.0}),
            ("PV charge limit text", {**FRBC_INSTRUCTION, "pv_charge_limit_w": "2500.5"}),
            ("PV charge limit inf text", {**FRBC_INSTRUCTION, "pv_charge_limit_w": "inf"}),
            ("PV charge limit nan", {**FRBC_INSTRUCTION, "pv_charge_limit_w": float("nan")}),
            ("factor one int", {**FRBC_INSTRUCTION, "operation_mode_factor": 1}),
            ("factor above one", {**FRBC_INSTRUCTION, "operation_mode_factor": 1.5}),
        ],
    ),
    "FRBCSystemDescription": (
        {"valid_from": T0, "actuators": [], "storage": {"fill_level_range": _range(0.0, 1.0),
         "status": STORAGE_STATUS, "provides_leakage_behaviour": False,
         "provides_fill_level_target_profile": False, "provides_usage_forecast": False}},
        {"valid_from": T0, "actuators": [FRBC_ACTUATOR], "storage": STORAGE},
        [],
    ),
    # DDBC
    "DDBCOperationMode": (
        {k: v for k, v in DDBC_MODE.items() if k not in ("diagnostic_label", "abnormal_condition_only")},
        DDBC_MODE,
        [],
    ),
    "DDBCActuatorStatus": (
        {"active_operation_mode_id": "boost", "operation_mode_factor": 0.5},
        DDBC_ACTUATOR_STATUS,
        [],
    ),
    "DDBCActuatorDefinition": (
        {**DDBC_ACTUATOR_DEFINITION, "operation_modes": [], "transitions": [], "timers": []},
        DDBC_ACTUATOR_DEFINITION,
        [("description instance", emplan.DDBCActuatorDescription.model_validate(DDBC_ACTUATOR))],
    ),
    "DDBCActuatorDescription": (
        {**DDBC_ACTUATOR, "operation_modes": [], "transitions": [], "timers": []},
        DDBC_ACTUATOR,
        [],
    ),
    "DDBCSystemDescription": (
        {"valid_from": T0, "actuators": [], "present_demand_rate": _range(0.0, 1.0),
         "provides_average_demand_rate_forecast": False},
        {"valid_from": T0, "actuators": [DDBC_ACTUATOR], "present_demand_rate": _range(0.5, 2.5),
         "provides_average_demand_rate_forecast": True},
        [],
    ),
    "DDBCInstruction": _instruction(
        {"execution_time": T0, "actuator_id": "heatpump", "operation_mode_id": "boost",
         "operation_mode_factor": 0.5},
        DDBC_INSTRUCTION,
        [],
    ),
    "DDBCAverageDemandRateForecastElement": (
        {"duration": "PT1H", "demand_rate_expected": 3.5},
        _forecast("demand_rate", 3.5, "PT1H"),
        [],
    ),
    "DDBCAverageDemandRateForecast": (
        {"start_time": T0, "elements": []},
        {"start_time": T0, "elements": [_forecast("demand_rate", 3.5, "PT1H"),
                                        _forecast("demand_rate", 0.0, "PT30M")]},
        [],
    ),
}  # fmt: skip


def _signature(value: Any) -> Any:
    """``_signature`` of a pendulum ``Duration`` (the arguments it was made of), else None."""
    signature = getattr(value, "_signature", None)
    return None if signature is None else dict(signature)


def duration(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """``duration()`` of the instance of ``model`` validated from ``data``.

    With its ``_signature``: of equal envelopes the first is returned, whose signature can
    differ from the others'.
    """
    with _call(ctx):
        instance = MODELS[model].model_validate(_decode(data))
        if not isinstance(instance, emplan.BaseInstruction):
            raise TypeError(f"{model} is no instruction")
        result = instance.duration()
        return {"duration": encode(result), "signature": _signature(result)}


def constructed_duration(ctx: dict[str, Any], model: str, data: Any) -> Any:
    """``duration()`` of ``model.model_construct(**data)``: its fields hold what ``data`` holds."""
    with _call(ctx):
        instance = MODELS[model].model_construct(**_decode(data))
        if not isinstance(instance, emplan.BaseInstruction):
            raise TypeError(f"{model} is no instruction")
        return encode(instance.duration())


def real_uuid(ctx: dict[str, Any], model: str, data: Any) -> dict[str, Any]:
    """The id ``accept_resource_id`` makes with the system ``uuid.uuid4``: its shape only."""
    with _call(ctx):
        saved = emplan.uuid
        emplan.uuid = uuid
        try:
            instance = MODELS[model].model_validate(_decode(data))
        finally:
            emplan.uuid = saved
    if not isinstance(instance, emplan.BaseInstruction) or instance.id is None:
        raise TypeError(f"{model} gave no instruction id")
    prefix, _, tail = instance.id.rpartition("@")
    return {
        "prefix": prefix,
        "resource_id": instance.resource_id,
        "uuid4": re.fullmatch(
            r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", tail
        )
        is not None,
    }


def _base_case() -> Case:
    """``BaseInstruction``: abstract, so a valid input raises ``TypeError``."""
    case = Case(
        f"{FOLDER}/base_instruction/validate",
        validate,
        "BaseInstruction of core/emplan.py, an abstract class: a valid input in every kind raises "
        "the TypeError of ABC after the validation, an invalid one the ValidationError, an input "
        "that is no dict the error of accept_resource_id; the class called and model_construct "
        "raise the TypeError before the validation; an instance of a subclass is given back.",
    )
    valid = {"execution_time": T0, "resource_id": "battery1"}
    for kind in ("python", "strict", "init"):
        case.call(f"valid {kind}", UTC_CTX, "BaseInstruction", encode(valid), kind)
    for kind in ("json", "json_strict"):
        case.call(
            f"valid {kind}", UTC_CTX, "BaseInstruction", '{"execution_time": "%s"}' % T0, kind
        )
    case.call(
        "invalid python", UTC_CTX, "BaseInstruction", encode({"execution_time": "x"}), "python"
    )
    case.call("invalid json", UTC_CTX, "BaseInstruction", '{"abnormal_condition": "x"}', "json")
    case.call("list python", UTC_CTX, "BaseInstruction", encode([1]), "python")
    case.call("str json", UTC_CTX, "BaseInstruction", '"x"', "json")
    # The class called and model_construct make the instance first: the TypeError of ABC
    # comes before the validation (and before accept_resource_id asks for a UUID).
    for label, data in (("invalid", {"execution_time": "x"}), ("empty", {}), ("valid", valid)):
        for kind in ("init", "construct"):
            if (label, kind) != ("valid", "init"):
                case.call(f"{label} {kind}", UTC_CTX, "BaseInstruction", encode(data), kind)
    # A valid instance of a subclass: model_validate gives it back as it is.
    ombc = _instance(emplan.OMBCInstruction, INPUTS["OMBCInstruction"][1])
    case.call("subclass instance python", UTC_CTX, "BaseInstruction", encode(ombc), "python")
    return case


# The element durations of the seeded sweep of `duration()`: large values that cancel,
# fractions of a second whose float sum depends on the order, months and years.
SWEEP_DURATIONS = [
    "P1000Y", "-P1000Y", "P10000D", "-P10000D", "PT0.000001S", "-PT0.000001S", "PT0.1S",
    "PT0.2S", "PT0.3S", "PT0.7S", "PT1H", "-PT1H", "P1D", "P1M", "P1Y", "PT59.999999S",
]  # fmt: skip


def _duration_sweep() -> list[tuple[str, list[dict[str, Any]]]]:
    """Envelopes of seeded random elements of ``SWEEP_DURATIONS``, for ``duration()``."""
    rng = random.Random(20261213)  # noqa: S311 (seeded test data)

    def envelope(name: str) -> dict[str, Any]:
        texts = [rng.choice(SWEEP_DURATIONS) for _ in range(rng.randint(1, 5))]
        return {
            "id": name,
            "commodity_quantity": L1,
            "power_envelope_elements": [
                {"duration": text, "upper_limit": 1.0, "lower_limit": 0.0} for text in texts
            ],
        }

    return [
        (f"sweep {n}", [envelope(f"e{k}") for k in range(rng.randint(1, 3))]) for n in range(40)
    ]


def _duration_case() -> Case:
    case = Case(
        f"{FOLDER}/instruction/duration",
        duration,
        "duration() of each instruction class: PEBCInstruction sums the durations of the "
        "elements of each power envelope from Duration(seconds=0) and returns the longest (the "
        "first of equal ones, with its _signature); the other classes return None. Sums whose "
        "float result depends on the order, and a seeded sweep.",
    )
    for model, (minimal, full, _) in INPUTS.items():
        if issubclass(MODELS[model], emplan.BaseInstruction):
            case.call(f"{model} minimal", UTC_CTX, model, encode(minimal))
            case.call(f"{model} full", BERLIN_CTX, model, encode(full))

    def element(text: str) -> dict[str, Any]:
        return {"duration": text, "upper_limit": 1.0, "lower_limit": 0.0}

    def envelope(name: str, *texts: str) -> dict[str, Any]:
        return {
            "id": name,
            "commodity_quantity": L1,
            "power_envelope_elements": [element(t) for t in texts],
        }

    for label, envelopes in (
        ("equal envelopes", [envelope("a", "PT1H"), envelope("b", "PT30M", "PT30M")]),
        ("months and years", [envelope("a", "P1M"), envelope("b", "P1Y", "P1M")]),
        ("negative element", [envelope("a", "PT1H", "-PT2H")]),
        ("fractions", [envelope("a", "PT0.1S", "PT0.2S", "PT0.000001S")]),
        ("weeks", [envelope("a", "P2W"), envelope("b", "P13D", "PT23H59M59.999999S")]),
        ("later longer", [envelope("a", "PT1M"), envelope("b", "PT2M"), envelope("c", "PT2M")]),
        # The float sum depends on the order: 1 µs, where the reversed order gives 0.
        ("order of the sum", [envelope("a", "P1000Y", "-P1000Y", "PT0.000001S")]),
        # Equal envelopes of other signatures: 0.3 and 0.1 + 0.2 seconds (300,000 µs each).
        ("equal, other signature", [envelope("a", "PT0.3S"), envelope("b", "PT0.1S", "PT0.2S")]),
        (
            "equal, other signature reversed",
            [envelope("b", "PT0.1S", "PT0.2S"), envelope("a", "PT0.3S")],
        ),
        *_duration_sweep(),
    ):
        data = {"execution_time": T0, "power_constraints_id": "pc", "power_envelopes": envelopes}
        case.call(label, UTC_CTX, "PEBCInstruction", encode(data))
    return case


# Date objects as the value of a field that model_construct filled: exception texts name
# a type of the standard library with its module (its tp_name, "datetime.date"), a pendulum
# type without.
DATE_OBJECTS: tuple[tuple[str, Any], ...] = (
    ("datetime.date", datetime.date(1999, 1, 1)),
    ("datetime.time", datetime.time(2, 32, 1, 3)),
    ("datetime.datetime", datetime.datetime(2024, 1, 1)),
    ("datetime.timedelta", datetime.timedelta(microseconds=-1)),
    ("datetime.timezone", datetime.timezone.utc),
    ("pendulum Date", pendulum.date(2024, 2, 29)),
    ("pendulum Time", pendulum.time(12, 1, 2, 3)),
    ("pendulum Duration", pendulum.duration(hours=1)),
    ("pendulum Timezone", pendulum.timezone("Europe/Berlin")),
    ("pendulum FixedTimezone", pendulum.FixedTimezone(3600)),
)


def _constructed_duration_case() -> Case:
    case = Case(
        f"{FOLDER}/instruction/constructed_duration",
        constructed_duration,
        "duration() of a PEBCInstruction made by model_construct: power_envelopes holds a "
        "value of any type, which the method iterates as Python does.",
    )
    envelope = _instance(emplan.PEBCPowerEnvelope, ENVELOPE)
    power = emplan.PowerValue(
        commodity_quantity=emplan.CommodityQuantity.ELECTRIC_POWER_L1, value=1
    )
    # model_construct takes the values as they are: str elements, a str commodity.
    fields: dict[str, Any] = {"id": "e", "commodity_quantity": L1}
    hollow = emplan.PEBCPowerEnvelope.model_construct(**{**fields, "power_envelope_elements": ""})
    letters = emplan.PEBCPowerEnvelope.model_construct(
        **{**fields, "power_envelope_elements": "ab"}
    )
    hidden = construct(emplan.PowerValue).model_copy(update={"_hidden": 5})

    def holding(*elements: Any) -> list[Any]:
        return [construct(emplan.PEBCPowerEnvelope, **fields, power_envelope_elements=elements)]

    # element.duration of an instruction is its method duration, unless its __dict__ holds
    # the name (a method is a non-data descriptor).
    instruction = construct(emplan.OMBCInstruction)
    timed = instruction.model_copy(update={"duration": pendulum.duration(hours=1)})
    for label, envelopes in (
        ("empty str", ""),
        ("str", "oops"),
        ("empty tuple", ()),
        ("tuple", (envelope,)),
        ("list", [envelope, envelope]),
        ("empty dict", {}),
        ("dict", {"a": envelope}),
        ("set", {"a"}),
        ("frozenset", frozenset()),
        ("empty bytes", b""),
        ("bytes", b"x"),
        ("None", None),
        ("int", 5),
        ("enum", emplan.CommodityQuantity.ELECTRIC_POWER_L1),
        ("model", power),
        ("model with a hidden attribute", hidden),
        ("envelope with empty str elements", [hollow]),
        ("envelope with str elements", [letters]),
        ("envelope with an instruction as element", holding(instruction)),
        ("envelope with an instruction holding a duration", holding(timed)),
        (
            "envelope with an element of an int duration",
            holding(construct(emplan.PEBCPowerEnvelopeElement, duration=2)),
        ),
        *DATE_OBJECTS,
    ):
        data: dict[str, Any] = {
            "execution_time": T0,
            "power_constraints_id": "pc",
            "power_envelopes": envelopes,
        }
        case.call(label, UTC_CTX, "PEBCInstruction", encode(data))
    return case


def _input_after_case() -> Case:
    case = Case(
        f"{FOLDER}/instruction/validate_input_after",
        validate_input_after,
        "accept_resource_id changes the dict of the caller: model_validate(data) pops "
        "resource_id from data and writes the new id into it.",
    )
    base = {"execution_time": T0, "operation_mode_id": "heat", "operation_mode_factor": 0.5}
    for label, data in (
        ("resource_id", {**base, "resource_id": "heatpump"}),
        ("resource_id and id", {**base, "resource_id": "heatpump", "id": "given"}),
        ("no resource_id", base),
        (
            "resource_id and invalid",
            {**base, "resource_id": "heatpump", "operation_mode_factor": 2},
        ),
    ):
        case.call(label, UTC_CTX, "OMBCInstruction", encode(data))
    return case


def _real_uuid_case() -> Case:
    case = Case(
        f"{FOLDER}/instruction/real_uuid",
        real_uuid,
        "The id accept_resource_id makes with the system uuid4: `{resource_id}@{uuid4}`, "
        "compared by its shape.",
    )
    base = {"execution_time": T0, "operation_mode_id": "heat", "operation_mode_factor": 0.5}
    case.call(
        "resource_id", UTC_CTX, "OMBCInstruction", encode({**base, "resource_id": "heatpump"})
    )
    case.call(
        "resource_id with at", UTC_CTX, "OMBCInstruction", encode({**base, "resource_id": "a@b"})
    )
    return case


def _without_inputs(error: dict[str, Any]) -> list[Any]:
    """The line errors of an ``error_outcome`` without their ``input``."""
    return [
        "list",
        *(
            {key: value for key, value in line.items() if key != "input"}
            for line in error["errors"][1:]
        ),
    ]


def _built_resource_id(sign: int, exponent: int, before: Any, holder: Any = None) -> Any:
    """``sign * 10**exponent``, held by ``holder``, at the start of the list ``before``.

    ``holder`` is ``None`` (the int itself), ``"model"`` (the value of
    ``PowerValue.model_construct``) or ``"member"`` (the value of the member ``A`` of a
    plain enum ``BigPayload``); ``before`` is ``None`` or the encoded list that follows.
    """
    value: Any = sign * 10**exponent
    if holder == "model":
        value = construct(emplan.PowerValue, value=value)
    elif holder == "member":
        BigPayload: Any = enum.Enum("BigPayload", {"A": value})  # noqa: N806
        value = BigPayload.A
    return value if before is None else [value, *_decode(before)]


def _nested_resource_id(leaf: Any, dicts: int) -> Any:
    """The decoded ``leaf`` nested in ``dicts`` dicts ``{"a": ...}``."""
    value = _decode(leaf)
    for _ in range(dicts):
        value = {"a": value}
    return value


def resource_id_steps(ctx: dict[str, Any], steps: list[list[Any]]) -> dict[str, Any]:
    """Steps on instructions in one process, so the UUID counter runs on from step to step.

    A step is ``["validate", model, data]`` (``model_validate``), ``["validate", model,
    data, built]`` (with ``resource_id`` set to ``_built_resource_id(*built)``: the codec
    writes no int of more than 4300 digits, or to ``_nested_resource_id(**built)`` for a
    dict ``built``: the codec writes no value that deep) or ``["setattr", model, data, name, value]``
    (``setattr`` on the instance validated from ``data``). Step ``i`` gives the entry ``"i ok"`` (the
    outcome), ``"i raised"`` (``[class, message]``) or ``"i error"`` (the ``error_outcome``)
    with ``"i lines"``, its line errors without their input: Python's error holds the input
    after ``accept_resource_id`` popped ``resource_id`` from it.
    """
    out: dict[str, Any] = {}
    with _call(ctx):
        for index, step in enumerate(steps):
            data = _decode(step[2])
            if step[0] == "validate" and len(step) > 3:
                data["resource_id"] = (
                    _nested_resource_id(**step[3])
                    if isinstance(step[3], dict)
                    else _built_resource_id(*step[3])
                )
            try:
                instance = MODELS[step[1]].model_validate(data)
                if step[0] == "setattr":
                    setattr(instance, step[3], _decode(step[4]))
                out[f"{index} ok"] = outcome(instance)
            except ValidationError as error:
                out[f"{index} error"] = error_outcome(error)
                out[f"{index} lines"] = copy.deepcopy(_without_inputs(out[f"{index} error"]))
            except (AttributeError, RecursionError, TypeError, ValueError) as error:
                out[f"{index} raised"] = [type(error).__name__, str(error)]
    return out


def _resource_id_case() -> Case:
    case = Case(
        f"{FOLDER}/instruction/resource_id_steps",
        resource_id_steps,
        "str() of the resource_id that accept_resource_id formats before it asks for a UUID: "
        "the ValueError of an int beyond 4300 digits and of a date-time with an offset of "
        "+24:00 (and none in the repr inside a container), the repr of containers and other "
        "values; then a valid instruction, whose id shows the UUIDs asked for. Assigning the "
        "computed resource_id.",
    )
    base = {"execution_time": T0, "operation_mode_id": "heat", "operation_mode_factor": 0.5}
    plan = emplan.EnergyManagementPlan.model_validate(
        {"id": "p", "generated_at": "2024-01-01T12:00:00+24:00", "instructions": []}
    )
    day_after = plan.generated_at
    power = emplan.PowerValue(
        commodity_quantity=emplan.CommodityQuantity.ELECTRIC_POWER_L1, value=1
    )
    deep: Any = "x"
    for _ in range(50):
        deep = {"a": deep}
    for label, resource_id in (
        ("date-time +24:00", day_after),
        ("date-time +24:00 in a list", [day_after]),
        ("date-time", pendulum.datetime(2024, 10, 27, 2, 30, tz="Europe/Berlin")),
        ("duration", pendulum.duration(hours=1, seconds=1.5)),
        (
            "containers",
            {"a": [1, (2,), {3}, frozenset({4}), set(), frozenset(), (), [], {}], (1, 2): "b"},
        ),
        # A set writes its items in the order it iterates them (by their hashes).
        ("set of numbers", set(_SET_NUMBERS)),
        ("frozenset of numbers in a list", [frozenset(_FROZENSET_NUMBERS)]),
        ("scalars in a list", ["it's", 'say "x"', "\n\t\u00e9", b"x'", 1.5, 1e16, None, True]),
        ("non-finite floats", [float("nan"), float("inf"), -float("inf")]),
        ("objects in a tuple", (emplan.CommodityQuantity.ELECTRIC_POWER_L1, day_after, power)),
        ("model", power),
        ("constructed model in a list", [construct(emplan.PowerValue, value=5)]),
        (
            "model with a hidden attribute",
            construct(emplan.PowerValue, value=5).model_copy(update={"_hidden": 5}),
        ),
        ("enum", emplan.CommodityQuantity.ELECTRIC_POWER_L1),
        ("enum in a list", [emplan.CommodityQuantity.ELECTRIC_POWER_L1]),
        # The repr of an instruction evaluates its computed resource_id first:
        # self.id.rsplit("@", 1)[0] if self.id else "".
        ("constructed instruction", construct(emplan.OMBCInstruction, id="xyz@q")),
        ("constructed instruction in a list", [construct(emplan.OMBCInstruction, id="a@b@c")]),
        ("constructed instruction with id 0", construct(emplan.OMBCInstruction, id=0)),
        ("constructed instruction with an int id", construct(emplan.OMBCInstruction, id=2)),
        (
            "constructed instruction with an int id in a list",
            [construct(emplan.OMBCInstruction, id=2)],
        ),
        ("constructed instruction with a bytes id", construct(emplan.OMBCInstruction, id=b"a@b")),
        (
            "constructed instruction with a datetime.date id",
            construct(emplan.OMBCInstruction, id=datetime.date(1999, 1, 1)),
        ),
        (
            "constructed instruction with a StrEnum id",
            construct(emplan.OMBCInstruction, id=emplan.CommodityQuantity.ELECTRIC_POWER_L1),
        ),
        ("50 dicts", deep),
    ):
        case.call(
            label,
            UTC_CTX,
            [
                ["validate", "OMBCInstruction", encode({**base, "resource_id": resource_id})],
                ["validate", "OMBCInstruction", encode({**base, "resource_id": "next"})],
            ],
        )
    for label, big in (
        ("int of 4300 digits", [1, 4299, None]),
        ("int of 4301 digits", [1, 4300, None]),
        ("negative int of 4300 digits", [-1, 4299, None]),
        ("negative int of 4301 digits", [-1, 4300, None]),
        ("int of 4301 digits in a list", [1, 4300, encode([1])]),
        ("int of 4301 digits before a date-time +24:00", [1, 4300, encode([day_after])]),
        # The repr of a model writes its fields, the repr of an enum member its value; the
        # str of a plain member at the top writes only its name.
        ("int of 4300 digits in a model", [1, 4299, None, "model"]),
        ("int of 4301 digits in a model", [1, 4300, None, "model"]),
        ("int of 4301 digits in a model in a list", [1, 4300, encode([]), "model"]),
        ("int of 4301 digits as the value of a member", [1, 4300, None, "member"]),
        ("int of 4300 digits as the value of a member in a list", [1, 4299, encode([]), "member"]),
        ("int of 4301 digits as the value of a member in a list", [1, 4300, encode([]), "member"]),
    ):
        case.call(
            label,
            UTC_CTX,
            [
                ["validate", "OMBCInstruction", encode(base), big],
                ["validate", "OMBCInstruction", encode({**base, "resource_id": "next"})],
            ],
        )
    # The repr of an enum member and of a model is Python code, which takes more of the
    # recursion limit than the port counts for them, and more the deeper the caller's
    # stack is (see rust/PORTING.md): Python refuses these, the port writes them.
    for label, leaf, dicts in (
        ("Commodity.GAS in 9992 dicts", emplan.Commodity.GAS, 9992),
        ("constructed PowerValue in 9989 dicts", construct(emplan.PowerValue, value=5), 9989),
    ):
        case.call(
            label,
            UTC_CTX,
            [
                [
                    "validate",
                    "OMBCInstruction",
                    encode(base),
                    {"leaf": encode(leaf), "dicts": dicts},
                ],
                ["validate", "OMBCInstruction", encode({**base, "resource_id": "next"})],
            ],
        )
    # accept_resource_id calls pop on what it receives.
    case.call(
        "datetime.date as the input",
        UTC_CTX,
        [
            ["validate", "OMBCInstruction", encode(datetime.date(1999, 1, 1))],
            ["validate", "OMBCInstruction", encode({**base, "resource_id": "next"})],
        ],
    )
    case.call(
        "setattr resource_id",
        UTC_CTX,
        [
            ["setattr", "OMBCInstruction", encode(base), "resource_id", "new"],
            ["validate", "OMBCInstruction", encode({**base, "resource_id": "next"})],
        ],
    )
    return case


def record() -> list[Case]:
    """Record the cases of BaseInstruction and the five control types."""
    with _bundled_zone_data(), _frozen_clock(), counted_uuids():
        proven = proven_declarations([*LEAF, *INPUTS])
        cases = [
            validate_case(FOLDER, model, minimal, full, more, proven)
            for model, (minimal, full, more) in INPUTS.items()
        ]
        cases.append(
            dump_case(
                FOLDER,
                [("full", model, full) for model, (_, full, _) in INPUTS.items()],
            )
        )
        cases += [_base_case(), _duration_case(), _constructed_duration_case()]
        cases += [_input_after_case(), _real_uuid_case()]
        cases.append(_resource_id_case())
        cases += describe_case(FOLDER, ["BaseInstruction", *INPUTS], [])
        return cases
