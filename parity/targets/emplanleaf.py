"""Golden cases of the enums and leaf value models of ``akkudoktoreos/core/emplan.py``.

The ten ``StrEnum`` classes and the fourteen models before ``BaseInstruction``: power values
and ranges, measurements, roles, the reception status, transitions and timers, the status
update of an instruction, ``ResourceManagerDetails`` and the power forecast. For each model
``validate`` (``parity/emplanmodels.py``) records the minimal and the full input in every kind,
each field replaced by valid and invalid values, and inputs of its own; ``dump`` the dumps
with their options; ``describe`` the class as pydantic holds it.
"""

from typing import Any

from akkudoktoreos.core import emplan
from parity.case import Case
from parity.emplanmodels import (
    ENUMS,
    counted_uuids,
    describe_case,
    dump_case,
    proven_declarations,
    validate_case,
)
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock

FOLDER = "emplan/leaf"

L1 = "ELECTRIC.POWER.L1"


def _power_value(value: float = 1234.5678901234567) -> dict[str, Any]:
    return {"commodity_quantity": L1, "value": value}


def _forecast_value() -> dict[str, Any]:
    return {
        "value_upper_limit": 4100.0,
        "value_upper_95PPR": 3950.25,
        "value_upper_68PPR": 3600.125,
        "value_expected": 3333.3333333333335,
        "value_lower_68PPR": 3000.0,
        "value_lower_95PPR": 2800.5,
        "value_lower_limit": -0.0,
        "commodity_quantity": "HEAT.THERMAL_POWER",
    }


# (minimal, full, more labelled inputs) of each model.
INPUTS: dict[str, tuple[dict[str, Any], dict[str, Any], list[tuple[str, Any]]]] = {
    "PowerValue": (
        _power_value(),
        _power_value(-2.5e-7),
        [("member", {"commodity_quantity": emplan.CommodityQuantity.CURRENCY, "value": 1})],
    ),
    "PowerForecastValue": (
        {"value_expected": 1.0, "commodity_quantity": L1},
        _forecast_value(),
        [("upper below lower", {**_forecast_value(), "value_upper_limit": -1e300})],
    ),
    "PowerRange": (
        {"start_of_range": 0.0, "end_of_range": 11000.0, "commodity_quantity": L1},
        {"start_of_range": -4200.123, "end_of_range": 4200.123,
         "commodity_quantity": "ELECTRIC.POWER.3_PHASE_SYM"},
        [("reversed", {"start_of_range": 5.0, "end_of_range": -5.0, "commodity_quantity": L1})],
    ),
    "NumberRange": (
        {"start_of_range": 0, "end_of_range": 1},
        {"start_of_range": 0.1, "end_of_range": 0.30000000000000004},
        [("equal", {"start_of_range": 7.5, "end_of_range": 7.5})],
    ),
    "PowerMeasurement": (
        {"measurement_timestamp": "2024-06-15T10:20:30Z", "values": [_power_value()]},
        {"type": "PowerMeasurement", "measurement_timestamp": "2024-06-15T12:20:30+02:00",
         "values": [_power_value(), {"commodity_quantity": "ELECTRIC.POWER.L2", "value": -12.0}]},
        [("no values", {"measurement_timestamp": "2024-06-15T10:20:30Z", "values": []})],
    ),
    "EnergyMeasurement": (
        {"measurement_timestamp": "2024-06-15T10:20:30Z", "values": [_power_value(12.5)]},
        {"type": "EnergyMeasurement", "measurement_timestamp": "2024-10-27T02:30:00+01:00",
         "last_reset": "2024-01-01T00:00:00+01:00",
         "values": [_power_value(1e6), {"commodity_quantity": "HEAT.THERMAL_POWER",
                                        "value": 3.25}]},
        [("reset after measurement", {"measurement_timestamp": "2024-01-01T00:00:00Z",
                                      "last_reset": "2025-01-01T00:00:00Z", "values": []})],
    ),
    "Role": (
        {"role": "ENERGY_STORAGE", "commodity": "ELECTRICITY"},
        {"role": "ENERGY_PRODUCER", "commodity": "HEAT"},
        [("members", {"role": emplan.RoleType.ENERGY_CONSUMER,
                      "commodity": emplan.Commodity.GAS})],
    ),
    "ReceptionStatus": (
        {"status": "SUCCEEDED"},
        {"status": "REJECTED", "diagnostic_label": "parse error at byte 17"},
        [],
    ),
    "Transition": (
        {"id": "t1", "from": "idle", "to": "charge", "start_timers": [], "blocking_timers": [],
         "abnormal_condition_only": False},
        {"id": "t2", "from": "charge", "to": "idle", "start_timers": ["cooldown"],
         "blocking_timers": ["min_on", "min_off"], "transition_costs": 0.05,
         "transition_duration": "PT30S", "abnormal_condition_only": True},
        [
            ("by field name", {"id": "t3", "from_": "a", "to": "b", "start_timers": [],
                               "blocking_timers": [], "abnormal_condition_only": False}),
            ("alias and field name", {"id": "t3", "from_": "a", "from": "c", "to": "b",
                                      "start_timers": [], "blocking_timers": [],
                                      "abnormal_condition_only": False}),
            ("no from", {"id": "t3", "to": "b", "start_timers": [], "blocking_timers": [],
                         "abnormal_condition_only": False}),
        ],
    ),
    "Timer": (
        {"id": "min_on", "duration": "PT5M", "finished_at": "2024-06-15T10:00:00Z"},
        {"id": "cooldown", "diagnostic_label": "compressor cooldown", "duration": "PT1H",
         "finished_at": "2024-03-31T03:30:00+02:00"},
        [("never started", {"id": "x", "duration": "PT0S",
                            "finished_at": "1970-01-01T00:00:00Z"})],
    ),
    "InstructionStatusUpdate": (
        {"instruction_id": "battery1@1", "status_type": "NEW",
         "timestamp": "2024-06-15T10:20:30Z"},
        {"instruction_id": "heatpump@00000000-0000-4000-8000-000000000001",
         "status_type": "SUCCEEDED", "timestamp": "2024-10-27T02:59:59.999999+02:00"},
        [("aborted member", {"instruction_id": "i", "timestamp": "2024-06-15T10:20:30Z",
                             "status_type": emplan.InstructionStatus.ABORTED})],
    ),
    "ResourceManagerDetails": (
        {"resource_id": "battery1", "roles": [{"role": "ENERGY_STORAGE",
                                               "commodity": "ELECTRICITY"}],
         "instruction_processing_delay": "PT2S",
         "available_control_types": ["FILL_RATE_BASED_CONTROL"], "provides_forecast": False,
         "provides_power_measurement_types": [L1]},
        {"resource_id": "heatpump", "name": "Wärmepumpe", "roles": [
            {"role": "ENERGY_CONSUMER", "commodity": "ELECTRICITY"},
            {"role": "ENERGY_PRODUCER", "commodity": "HEAT"}],
         "manufacturer": "ACME", "model": "HP-9", "serial_number": "0042",
         "firmware_version": "1.2.3", "instruction_processing_delay": "PT0.5S",
         "available_control_types": ["OPERATION_MODE_BASED_CONTROL", "NOT_CONTROLABLE",
                                     "NO_SELECTION"],
         "currency": "EUR", "provides_forecast": True,
         "provides_power_measurement_types": [L1, "ELECTRIC.POWER.L2", "HEAT.TEMPERATURE"]},
        [
            ("currency lower", {"resource_id": "r", "roles": [], "currency": "eur",
                                "instruction_processing_delay": 1, "available_control_types": [],
                                "provides_forecast": False,
                                "provides_power_measurement_types": []}),
            ("unknown control type", {"resource_id": "r", "roles": [],
                                      "instruction_processing_delay": "PT1S",
                                      "available_control_types": ["NO_CONTROL"],
                                      "provides_forecast": "true",
                                      "provides_power_measurement_types": ["OIL.FLOW_RATE"]}),
        ],
    ),
    "PowerForecastElement": (
        {"duration": "PT15M", "power_values": [{"value_expected": 1.0, "commodity_quantity": L1}]},
        {"duration": "PT1H", "power_values": [_forecast_value(),
                                              {"value_expected": -5.0, "commodity_quantity": L1}]},
        [("no power values", {"duration": "PT1H", "power_values": []})],
    ),
    "PowerForecast": (
        {"start_time": "2024-06-15T00:00:00Z", "elements": [
            {"duration": "PT1H", "power_values": [{"value_expected": 1.0,
                                                   "commodity_quantity": L1}]}]},
        {"start_time": "2024-10-27T00:00:00+02:00", "elements": [
            {"duration": "PT1H", "power_values": [_forecast_value()]},
            {"duration": "PT2H", "power_values": [{"value_expected": 2.0,
                                                   "commodity_quantity": L1}]}]},
        [("no elements", {"start_time": "2024-06-15T00:00:00Z", "elements": []}),
         ("element without values", {"start_time": "2024-06-15T00:00:00Z",
                                     "elements": [{"duration": "PT1H", "power_values": []}]})],
    ),
}  # fmt: skip


def record() -> list[Case]:
    """Record the cases of the enums and the leaf models."""
    with _bundled_zone_data(), _frozen_clock(), counted_uuids():
        proven = proven_declarations(list(INPUTS))
        cases = [
            validate_case(FOLDER, model, minimal, full, more, proven)
            for model, (minimal, full, more) in INPUTS.items()
        ]
        cases.append(
            dump_case(
                FOLDER,
                [
                    (label, model, data)
                    for model, (minimal, full, _) in INPUTS.items()
                    for label, data in (("minimal", minimal), ("full", full))
                ],
            )
        )
        cases += describe_case(FOLDER, list(INPUTS), list(ENUMS))
        return cases
