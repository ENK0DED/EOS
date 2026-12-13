"""Golden cases of the models of ``thermal/`` and ``measurement/quality.py``.

``rust/crates/eos-thermal`` declares these models on ``eos-pydantic`` and
``eos-pydantic-time``:

- ``thermal/thermalmodels.py``: the RC2 parameters, ``ThermalObservation``,
  ``ThermalState``, the comfort band, ``TemperatureInterval`` and ``ThermalPlan``;
- ``thermal/thermaldistribution.py``: the distribution settings and
  ``DistributionStepResult``, and the discriminated union ``ThermalDistributionSettings``
  as the field of a model of this module (``DistributionField``);
- ``thermal/thermallearning.py``: ``ThermalFitResult``;
- ``thermal/thermaldistributionlearning.py``: ``ThermalEmitterEstimate``;
- ``measurement/quality.py``: ``SampleQuality`` and ``MeasurementSample``;
- ``thermal/thermalabsences.py``: ``AbsenceInput`` and ``AbsenceRecord``;
- ``prediction/presence.py``: ``PresenceAbsence``, ``PresenceCorrection`` and
  ``PresenceEstimate``;
- ``thermal/thermaltracking.py``: the settings, operator, presence, source, request and
  proposal of the tracking pilot;
- ``thermal/thermalsettings.py``: the measurement bindings, the observer, the zone and the
  common thermal settings.

Each input is validated with ``model_validate`` (lax and strict, in UTC and in Berlin) and
``model_validate_json`` (lax and strict), with the errors, dumps and ``repr``. ``describe``
records ``model_fields``, the configuration and the decorators of each model
(``parity.targets.pydanticmodels.describe_class``).
"""

import datetime
import json
import zoneinfo
from typing import Any

import pendulum
from pydantic import BaseModel

from akkudoktoreos.measurement.quality import MeasurementSample, SampleQuality
from akkudoktoreos.prediction.presence import (
    PresenceAbsence,
    PresenceCorrection,
    PresenceEstimate,
)
from akkudoktoreos.thermal.thermalabsences import AbsenceInput, AbsenceRecord
from akkudoktoreos.thermal.thermaldistribution import (
    AirDistributionSettings,
    AirFanLevel,
    DirectDistributionSettings,
    DistributionStepResult,
    DistributionTemperatureBounds,
    ThermalDistributionSettings,
    WaterBufferSettings,
    WaterDistributionSettings,
)
from akkudoktoreos.thermal.thermaldistributionlearning import ThermalEmitterEstimate
from akkudoktoreos.thermal.thermallearning import ThermalFitResult
from akkudoktoreos.thermal.thermalsettings import (
    ThermalCommonSettings,
    ThermalDistributionMeasurementBindings,
    ThermalDistributionObserverSettings,
    ThermalZoneSettings,
)
from akkudoktoreos.thermal.thermaltracking import (
    ThermalTrackingOperator,
    ThermalTrackingPresence,
    ThermalTrackingProposal,
    ThermalTrackingRequest,
    ThermalTrackingSettings,
    ThermalTrackingSource,
)
from akkudoktoreos.thermal.thermalmodels import (
    TemperatureInterval,
    ThermalBuildingRC2Parameters,
    ThermalComfortBand,
    ThermalModel,
    ThermalObservation,
    ThermalPlan,
    ThermalRC2Parameters,
    ThermalState,
)
from parity.case import Case
from parity.pydantictimecodec import decode, encode
from parity.targets.datetimeutil import _bundled_zone_data, _frozen_clock
from parity.targets.pydanticmodels import describe_class
from parity.targets.pydantictime import BERLIN_CTX, UTC_CTX, validate_in


class DistributionField(ThermalModel):
    """A model of this module that holds the discriminated ``ThermalDistributionSettings``."""

    distribution: ThermalDistributionSettings


MODELS: dict[str, type[BaseModel]] = {
    cls.__name__: cls
    for cls in (
        ThermalModel,
        ThermalRC2Parameters,
        ThermalBuildingRC2Parameters,
        ThermalObservation,
        ThermalState,
        ThermalComfortBand,
        TemperatureInterval,
        ThermalPlan,
        SampleQuality,
        MeasurementSample,
        DistributionTemperatureBounds,
        DirectDistributionSettings,
        AirFanLevel,
        AirDistributionSettings,
        WaterBufferSettings,
        WaterDistributionSettings,
        DistributionField,
        DistributionStepResult,
        ThermalFitResult,
        ThermalEmitterEstimate,
        AbsenceInput,
        AbsenceRecord,
        PresenceAbsence,
        PresenceCorrection,
        PresenceEstimate,
        ThermalTrackingSettings,
        ThermalTrackingOperator,
        ThermalTrackingPresence,
        ThermalTrackingSource,
        ThermalTrackingRequest,
        ThermalTrackingProposal,
        ThermalDistributionMeasurementBindings,
        ThermalDistributionObserverSettings,
        ThermalZoneSettings,
        ThermalCommonSettings,
    )
}


def validate(ctx: dict[str, Any], model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model`` in the process of ``ctx``.

    ``kind`` is ``python``, ``strict``, ``json`` (``data`` is the JSON text) or
    ``json_strict``, as in ``parity.targets.pydantictime.validate``.
    """
    return validate_in(MODELS, ctx, model, _instances(data), kind)


def _instances(value: Any) -> Any:
    """``value`` with each encoded model instance replaced by the instance.

    ``parity.pydantictimecodec.decode`` passes an encoded instance to the codec of plain
    values, which knows no date-times. This decodes the fields here and builds the
    instance with exactly its recorded fields set; the rest stays encoded. An instance is
    the full tag ``["model", name, fields, fields_set, extra]``; the key and value pairs
    of a tagged dict are no instances, even a pair whose key is ``"model"``.
    """
    if isinstance(value, dict):
        return {key: _instances(item) for key, item in value.items()}
    if not isinstance(value, list) or not value:
        return value
    if value[0] == "dict":
        return ["dict", *([_instances(key), _instances(item)] for key, item in value[1:])]
    if not _is_instance(value):
        return [_instances(item) for item in value]
    _, name, fields, fields_set, _extra = value
    decoded = {key: decode(_instances(item), MODELS) for key, item in fields.items()}
    return MODELS[name].model_construct(_fields_set=set(fields_set), **decoded)


def _is_instance(value: list[Any]) -> bool:
    """Whether ``value`` is the codec's tag of a model instance."""
    return (
        len(value) == 5
        and value[0] == "model"
        and isinstance(value[1], str)
        and isinstance(value[2], dict)
        and isinstance(value[3], list)
    )


def describe(model: str) -> dict[str, Any]:
    """Return what the fields, configuration and decorators of model ``model`` state.

    This is ``parity.targets.pydanticmodels.describe_class`` of the class.
    """
    return describe_class(MODELS[model])


_AT = "2024-01-01T00:00:00Z"


def _rc2(gain: str) -> list[tuple[str, Any]]:
    base = {
        "room_loss_per_hour": 0.1,
        "room_mass_exchange_per_hour": 0.3,
        "mass_capacity_ratio": 4.0,
        gain: 1.0,
    }
    return [
        ("valid", base),
        ("ints", {**base, "room_loss_per_hour": 1, gain: 2}),
        ("zero", {**base, "mass_capacity_ratio": 0.0}),
        ("negative", {**base, gain: -1.0}),
        ("tiny", {**base, "room_loss_per_hour": 5e-324}),
        ("nan", {**base, "room_mass_exchange_per_hour": float("nan")}),
        ("inf", {**base, "room_loss_per_hour": float("inf")}),
        ("str", {**base, "room_loss_per_hour": "0.1"}),
        ("bool", {**base, gain: True}),
        ("missing", {"room_loss_per_hour": 0.1}),
        ("extra", {**base, "other": 1}),
        ("other gain", {**base, "electric_gain_kelvin_per_kwh": 1.0,
                        "heat_gain_kelvin_per_kwh": 1.0}),
    ]  # fmt: skip


def _comfort() -> list[tuple[str, Any]]:
    return [
        ("ordered", {"min_temperature_c": 19.0, "target_temperature_c": 21.0,
                     "max_temperature_c": 23.0}),
        ("equal", {"min_temperature_c": 21, "target_temperature_c": 21,
                   "max_temperature_c": 21}),
        ("target above", {"min_temperature_c": 19.0, "target_temperature_c": 24.0,
                          "max_temperature_c": 23.0}),
        ("min above", {"min_temperature_c": 22.0, "target_temperature_c": 21.0,
                       "max_temperature_c": 23.0}),
        ("nan", {"min_temperature_c": float("nan"), "target_temperature_c": 21.0,
                 "max_temperature_c": 23.0}),
        ("missing", {"target_temperature_c": 21.0}),
    ]  # fmt: skip


def _interval(start: str, end: str, **extra: Any) -> dict[str, Any]:
    return {"min_temperature_c": 19.0, "target_temperature_c": 21.0, "max_temperature_c": 23.0,
            "start_datetime": start, "end_datetime": end, **extra}  # fmt: skip


def _temperature_interval() -> list[tuple[str, Any]]:
    t0, t1 = "2024-01-01T00:00:00Z", "2024-01-01T00:15:00Z"
    return [
        ("valid", _interval(t0, t1)),
        ("defrost", _interval(t0, t1, heating_allowed=False, defrost_rate_per_run_hour=0.5,
                              defrost_extra_electric_w=12.5, defrost_probability=1)),
        ("probability above one", _interval(t0, t1, defrost_probability=1.0000000000000002)),
        ("negative rate", _interval(t0, t1, defrost_rate_per_run_hour=-0.0)),
        ("negative extra", _interval(t0, t1, defrost_extra_electric_w=-1e-300)),
        ("equal times", _interval(t0, "2024-01-01T01:00:00+01:00")),
        ("reversed", _interval(t1, t0)),
        ("band and times wrong", {**_interval(t1, t0), "target_temperature_c": 30.0}),
        ("offsets", _interval("2024-03-31T01:45:00+01:00", "2024-03-31T03:00:00+02:00")),
        ("naive", _interval("2024-01-01T00:00:00", t1)),
        ("heating str", _interval(t0, t1, heating_allowed="no")),
        ("extra", _interval(t0, t1, note="x")),
    ]  # fmt: skip


def _contiguous(count: int) -> dict[str, Any]:
    """A plan of ``count`` contiguous quarter hours, leased for the first."""
    start = datetime.datetime(2024, 1, 15, tzinfo=datetime.timezone.utc)
    dates = [(start + datetime.timedelta(minutes=15 * i)).isoformat() for i in range(count + 1)]
    return {"zone_id": "living", "plan_id": "p1", "source": "eos", "revision": 0,
            "basis_control_revision": 3, "issued_at": dates[0], "valid_until": dates[1],
            "intervals": [_interval(a, b) for a, b in zip(dates, dates[1:])]}  # fmt: skip


def _plan() -> list[tuple[str, Any]]:
    a = _interval("2024-01-01T00:00:00Z", "2024-01-01T00:15:00Z")
    b = _interval("2024-01-01T00:15:00Z", "2024-01-01T00:30:00Z")
    c = _interval("2024-01-01T00:45:00Z", "2024-01-01T01:00:00Z")
    base = {
        "zone_id": "living",
        "plan_id": "p1",
        "source": "eos",
        "revision": 0,
        "basis_control_revision": 3,
        "issued_at": "2024-01-01T00:00:00Z",
        "valid_until": "2024-01-01T00:20:00Z",
        "intervals": [a, b],
    }
    return [
        ("valid", base),
        ("flags", {**base, "defrost_flags": ["a", "b"], "intervals": (a, b)}),
        ("lease equal issue", {**base, "valid_until": "2024-01-01T00:00:00Z"}),
        ("gap", {**base, "intervals": [a, c]}),
        ("unordered", {**base, "intervals": [b, a]}),
        ("lease before horizon", {**base, "issued_at": "2023-12-31T23:00:00Z",
                                  "valid_until": "2023-12-31T23:30:00Z"}),
        ("lease past horizon", {**base, "valid_until": "2024-01-01T00:30:00.000001Z"}),
        ("lease at horizon end", {**base, "valid_until": "2024-01-01T00:30:00Z"}),
        ("blank id", {**base, "zone_id": " \t"}),
        ("empty id", {**base, "plan_id": ""}),
        ("unit separator id", {**base, "zone_id": "\x1f\x1c"}),
        ("no-break space id", {**base, "plan_id": "\xa0\u3000"}),
        ("id with spaces", {**base, "source": " eos "}),
        ("negative revision", {**base, "revision": -1}),
        ("float revision", {**base, "revision": 1.0}),
        ("str revision", {**base, "revision": "1"}),
        ("no intervals", {**base, "intervals": []}),
        ("bad interval", {**base, "intervals": [_interval("2024-01-01T00:15:00Z",
                                                           "2024-01-01T00:00:00Z")]}),
        ("missing", {"zone_id": "living"}),
    ]  # fmt: skip


def _quality() -> list[tuple[str, Any]]:
    return [
        ("empty", {}),
        ("estimated", {"status": "estimated", "reset": True, "generation": "meter-2"}),
        ("bad status", {"status": "guessed"}),
        ("long generation", {"generation": "g" * 129}),
        ("max generation", {"generation": "g" * 128}),
        ("reset int", {"reset": 1}),
        ("extra", {"status": "invalid", "note": "x"}),
    ]


def _sample() -> list[tuple[str, Any]]:
    berlin = zoneinfo.ZoneInfo("Europe/Berlin")
    return [
        ("value", {"date_time": _AT, "key": "room", "value": 20.5}),
        ("none", {"date_time": _AT, "key": "room", "value": None,
                  "quality": {"status": "unavailable"}}),
        ("int value", {"date_time": _AT, "key": "room", "value": 20}),
        ("str value", {"date_time": _AT, "key": "room", "value": "20.5"}),
        ("nan", {"date_time": _AT, "key": "room", "value": float("nan")}),
        ("missing value", {"date_time": _AT, "key": "room"}),
        ("naive", {"date_time": "2024-01-01T00:00:00", "key": "room", "value": 1.0}),
        ("object", {"date_time": datetime.datetime(2024, 7, 1, 12, tzinfo=berlin),
                    "key": "room", "value": 1.0}),
        ("pendulum", {"date_time": pendulum.datetime(2024, 10, 27, 2, 30, tz="Europe/Berlin"),
                      "key": "power", "value": -0.0}),
        ("quality object", {"date_time": _AT, "key": "room", "value": 1.0,
                            "quality": SampleQuality(status="invalid")}),
        ("bad quality", {"date_time": _AT, "key": "room", "value": 1.0,
                         "quality": {"status": "x"}}),
        ("int key", {"date_time": _AT, "key": 1, "value": 1.0}),
        ("extra", {"date_time": _AT, "key": "room", "value": 1.0, "unit": "C"}),
    ]  # fmt: skip


def _bounds(low: Any = 20.0, high: Any = 60.0) -> dict[str, Any]:
    return {"min_temperature_c": low, "max_temperature_c": high}


def _air() -> dict[str, Any]:
    return {"kind": "air", "air_capacity_j_per_k": 50000.0, "air_temperature_bounds": _bounds(),
            "fan_levels": [{"level_id": "low", "conductance_w_per_k": 100.0},
                           {"level_id": "high", "conductance_w_per_k": 300.0,
                            "electric_power_w": 25.0, "electricity_included_in_cop": False}],
            "default_fan_level_id": "low"}  # fmt: skip


def _water() -> dict[str, Any]:
    return {"kind": "water", "emitter_type": "radiator", "water_capacity_j_per_k": 200000.0,
            "emitter_capacity_j_per_k": 150000.0, "water_to_emitter_conductance_w_per_k": 400.0,
            "emitter_to_room_conductance_w_per_k": 250.0,
            "water_temperature_bounds": _bounds(), "emitter_temperature_bounds": _bounds(15, 55)}  # fmt: skip


def _buffer(**extra: Any) -> dict[str, Any]:
    return {"capacity_j_per_k": 1.2e6, "temperature_bounds": _bounds(), **extra}


def _distribution_models() -> dict[str, list[tuple[str, Any]]]:
    air, water = _air(), _water()
    fan = {"level_id": "low", "conductance_w_per_k": 100.0}
    return {
        "DistributionTemperatureBounds": [
            ("ordered", _bounds()), ("equal", _bounds(30, 30)), ("reversed", _bounds(61, 60)),
            ("inf", _bounds(float("-inf"))), ("missing", {"min_temperature_c": 1.0}),
        ],
        "DirectDistributionSettings": [
            ("empty", {}), ("kind", {"kind": "direct"}), ("other kind", {"kind": "air"}),
        ],
        "AirFanLevel": [
            ("valid", fan),
            ("all", {**fan, "electric_power_w": 0.0, "electricity_included_in_cop": True}),
            ("zero conductance", {**fan, "conductance_w_per_k": 0.0}),
            ("negative power", {**fan, "electric_power_w": -1.0}),
            ("int included", {**fan, "electricity_included_in_cop": 1}),
            ("blank id", {**fan, "level_id": "  "}),
        ],
        "AirDistributionSettings": [
            ("valid", air),
            ("fixed", {**air, "circulation_operation": "fixed_entire_horizon"}),
            ("duplicate levels", {**air, "fan_levels": [fan, fan]}),
            ("unknown default", {**air, "default_fan_level_id": "mid"}),
            ("no levels", {**air, "fan_levels": []}),
            ("33 levels", {**air, "fan_levels": [{**fan, "level_id": f"l{i}"}
                                                 for i in range(33)]}),
            ("bad bounds", {**air, "air_temperature_bounds": _bounds(70, 60)}),
            ("bad circulation", {**air, "circulation_operation": "always"}),
        ],
        "WaterBufferSettings": [
            ("conductance", _buffer(transfer_conductance_w_per_k=500.0)),
            ("flow", _buffer(transfer_mass_flow_kg_per_s=0.2,
                             fluid_specific_heat_j_per_kg_k=4180.0)),
            ("neither", _buffer()),
            ("both", _buffer(transfer_conductance_w_per_k=500.0,
                             transfer_mass_flow_kg_per_s=0.2)),
            ("flow without heat", _buffer(transfer_mass_flow_kg_per_s=0.2)),
            ("conductance with heat", _buffer(transfer_conductance_w_per_k=500.0,
                                              fluid_specific_heat_j_per_kg_k=4180.0)),
        ],
        "WaterDistributionSettings": [
            ("valid", water),
            ("underfloor buffered", {**water, "emitter_type": "underfloor",
                                     "buffer": _buffer(transfer_conductance_w_per_k=500.0),
                                     "source_mass_flow_kg_per_s": 0.3,
                                     "fluid_specific_heat_j_per_kg_k": 4180.0,
                                     "pump_electric_power_w": 40,
                                     "pump_electricity_included_in_cop": False}),
            ("flow without heat", {**water, "source_mass_flow_kg_per_s": 0.3}),
            ("bad emitter", {**water, "emitter_type": "convector"}),
            ("bad buffer", {**water, "buffer": _buffer()}),
            ("missing", {"kind": "water"}),
        ],
        "DistributionField": [
            ("direct", {"distribution": {"kind": "direct"}}),
            ("air", {"distribution": air}),
            ("water", {"distribution": water}),
            ("no kind", {"distribution": {"air_capacity_j_per_k": 1.0}}),
            ("bad kind", {"distribution": {"kind": "steam"}}),
            ("air errors", {"distribution": {**air, "fan_levels": []}}),
            ("distribution str", {"distribution": "direct"}),
            ("model object", {"distribution": DirectDistributionSettings()}),
        ],
    }  # fmt: skip


def _step_result() -> list[tuple[str, Any]]:
    base = {
        "state_names": ["room_temperature_c", "mass_temperature_c"],
        "temperatures_c": [20.0, 19.5],
        "source_thermal_energy_j": 1.0,
        "delivered_to_room_energy_j": 1.0,
        "outdoor_heat_loss_j": -0.5,
        "stored_energy_change_j": 0.5,
        "building_stored_energy_change_j": 0.5,
        "distribution_stored_energy_change_j": 0.0,
        "total_energy_balance_error_j": 0.0,
        "building_energy_balance_error_j": 0.0,
        "endpoint_temperature_bound_violation_c": 0.0,
        "quality_flags": ["x"],
    }
    return [
        ("valid", base),
        ("all", {**base, "buffer_to_water_energy_j": 2.0, "modeled_return_temperature_c": 30,
                 "source_flow_conductance_w_per_k": 100.0}),
        ("measured return", {**base, "return_temperature_is_measured": True}),
        ("negative violation", {**base, "endpoint_temperature_bound_violation_c": -1.0}),
        ("nan temperature", {**base, "temperatures_c": [20.0, float("nan")]}),
        ("missing", {"state_names": []}),
    ]  # fmt: skip


def _fit_result() -> list[tuple[str, Any]]:
    electric = {
        "room_loss_per_hour": 0.1,
        "room_mass_exchange_per_hour": 0.3,
        "mass_capacity_ratio": 4.0,
        "electric_gain_kelvin_per_kwh": 1.0,
    }
    thermal = {**electric}
    thermal["heat_gain_kelvin_per_kwh"] = thermal.pop("electric_gain_kelvin_per_kwh")
    base = {
        "model": electric,
        "training_intervals": 120,
        "validation_origins": 8,
        "heldout_known_input_mae_c": 0.25,
        "fitted_until": "2024-01-02T00:00:00+01:00",
        "input_basis": "electric",
    }
    return [
        ("electric", base),
        ("thermal", {**base, "model": thermal, "input_basis": "thermal"}),
        ("model object", {**base, "model": ThermalRC2Parameters(**electric)}),
        ("naive until", {**base, "fitted_until": "2024-01-02T00:00:00"}),
        ("negative mae", {**base, "heldout_known_input_mae_c": -0.1}),
        ("bad basis", {**base, "input_basis": "gas"}),
        ("bad model", {**base, "model": {"room_loss_per_hour": 1.0}}),
        ("float count", {**base, "training_intervals": 120.0}),
        ("proven", {**base, "physical_savings_proven": True}),
    ]  # fmt: skip


def _emitter_estimate() -> list[tuple[str, Any]]:
    base = {
        "temperature_c": 30.0,
        "lower_temperature_c": 29.5,
        "upper_temperature_c": 30.5,
        "remaining_initial_uncertainty_c": 1.0,
        "history_start": _AT,
        "estimated_at": "2024-01-01T06:00:00+01:00",
        "based_on_observed_at": "2024-01-01T04:59:00Z",
        "continuous_history_seconds": 18000.0,
        "used_segments": 3,
        "discarded_gap_segments": 0,
        "quality_flags": ["a"],
    }
    return [
        ("valid", base),
        ("negative width", {**base, "remaining_initial_uncertainty_c": -1.0}),
        ("negative count", {**base, "used_segments": -1}),
        ("naive", {**base, "history_start": "2024-01-01T00:00:00"}),
        ("int temperature", {**base, "temperature_c": 30}),
    ]  # fmt: skip


def _absence_bounds() -> list[tuple[str, Any]]:
    """Bounds and limits shared by ``AbsenceInput``, ``AbsenceRecord`` and ``PresenceAbsence``."""
    fold = datetime.datetime(2026, 10, 25, 2, 30)
    return [
        ("naive", {"start": "2026-12-24T08:00:00", "end": "2026-12-28T18:00:00"}),
        ("aware", {"start": "2026-12-24T08:00:00+01:00", "end": "2026-12-28T18:00:00Z"}),
        ("open end", {"start": "2026-12-24T08:00:00+01:00", "end": None}),
        ("mixed", {"start": "2026-12-24T08:00:00", "end": "2026-12-28T18:00:00Z"}),
        ("same instant", {"start": "2026-12-24T08:00:00+01:00", "end": "2026-12-24T07:00:00Z"}),
        ("end before start", {"start": "2026-12-24T08:00:00", "end": "2026-12-24T07:59:59"}),
        ("folds of one wall time", {"start": fold, "end": fold.replace(fold=1)}),
        ("aware folds", {"start": fold.replace(tzinfo=zoneinfo.ZoneInfo("Europe/Berlin")),
                         "end": fold.replace(tzinfo=zoneinfo.ZoneInfo("Europe/Berlin"), fold=1)}),
        ("limits", {"start": _AT, "zone_ids": [str(n) for n in range(16)], "label": "é" * 80}),
        ("17 zones", {"start": _AT, "zone_ids": [str(n) for n in range(17)]}),
        ("long label", {"start": _AT, "label": "x" * 81}),
        ("zone ids tuple", {"start": _AT, "zone_ids": ("a", "b")}),
        ("extra", {"start": _AT, "other": 1}),
        ("no start", {"end": _AT}),
        ("date start", {"start": "2026-12-24"}),
    ]  # fmt: skip


def _absence_record() -> list[tuple[str, Any]]:
    return [(label, {"id": "abc", **data}) for label, data in _absence_bounds()] + [
        ("no id", {"start": _AT}),
        ("int id", {"id": 5, "start": _AT}),
    ]


def _presence_correction() -> list[tuple[str, Any]]:
    base = {"zone_id": "living", "kind": "comfort", "issued_at": "2026-12-13T09:00:00Z",
            "valid_until": "2026-12-13T12:00:00+01:00"}  # fmt: skip
    return [
        ("valid", base),
        ("seven days", {**base, "kind": "away", "valid_until": "2026-12-20T10:00:00+01:00"}),
        ("seven days and a microsecond", {**base, "valid_until": "2026-12-20T09:00:00.000001Z"}),
        ("zero lease", {**base, "valid_until": "2026-12-13T10:00:00+01:00"}),
        ("negative lease", {**base, "valid_until": "2026-12-13T08:00:00Z"}),
        ("naive", {**base, "issued_at": "2026-12-13T09:00:00"}),
        ("other kind", {**base, "kind": "eco"}),
        ("empty zone", {**base, "zone_id": ""}),
        ("missing", {"zone_id": "a"}),
    ]  # fmt: skip


def _presence_estimate() -> list[tuple[str, Any]]:
    base = {"date_time": _AT, "source": "history"}
    return [
        ("minimal", base),
        ("full", {**base, "probability": 0.25, "historical_probability": 0,
                  "probability_upper": 1, "support_days": 14, "history_is_provisional": True,
                  "require_comfort": False, "source": "reported_return"}),  # fmt: skip
        ("probability above one", {**base, "probability": 1.0000000000000002}),
        ("negative zero", {**base, "probability": -0.0}),
        ("negative", {**base, "historical_probability": -1e-300}),
        ("nan", {**base, "probability": float("nan")}),
        ("inf", {**base, "probability_upper": float("inf")}),
        ("text probability", {**base, "probability": "0.5"}),
        ("negative support", {**base, "support_days": -1}),
        ("float support", {**base, "support_days": 1.5}),
        ("whole float support", {**base, "support_days": 2.0}),
        ("bool texts", {**base, "history_is_provisional": "yes", "require_comfort": "off"}),
        ("other source", {**base, "source": "guess"}),
        ("no source", {"date_time": _AT}),
        ("naive", {**base, "date_time": "2024-01-01T00:00:00"}),
    ]  # fmt: skip


def _observation() -> list[tuple[str, Any]]:
    return [
        ("room", {"observed_at": _AT, "room_temperature_c": 20.5}),
        ("none", {"observed_at": _AT}),
        ("negative power", {"observed_at": _AT, "electric_power_w": -0.0}),
        # The clock limits: the UTC conversion leaves the date range (OverflowError).
        ("first instant", {"observed_at": "0001-01-01T00:00:00+01:00", "electric_power_w": -0.0}),
        ("last instant", {"observed_at": "9999-12-31T23:59:59-05:00", "electric_power_w": -0.0}),
    ]


def _state() -> list[tuple[str, Any]]:
    temps = {"room_temperature_c": 21.0, "mass_temperature_c": 20.0}
    return [
        ("same", {"estimated_at": _AT, "based_on_observed_at": _AT, **temps}),
        (
            "after",
            {"estimated_at": _AT, "based_on_observed_at": "2024-01-01T00:00:00.000001Z", **temps},
        ),
    ]


def _tracking() -> dict[str, list[tuple[str, Any]]]:
    """Inputs of the six models of ``thermaltracking``."""
    at = "2026-12-13T06:00:00Z"
    interval = {
        "start_datetime": at,
        "end_datetime": "2026-12-13T06:15:00Z",
        "min_temperature_c": 20.0,
        "target_temperature_c": 21.0,
        "max_temperature_c": 22.0,
    }
    plan = {
        "zone_id": "living",
        "plan_id": "p1",
        "source": "eos",
        "revision": 1,
        "basis_control_revision": 7,
        "issued_at": at,
        "valid_until": "2026-12-13T06:10:00Z",
        "intervals": [interval],
    }
    operator = {
        "master_power": "On",
        "control_mode": "mpc",
        "target_temperature_c": 21.0,
        "control_revision": 7,
        "observed_at": at,
    }
    source = {"status": "optimal", "issued_at": at, "plan": plan}
    request = {
        "zone_id": "living",
        "operator": operator,
        "room_temperature_c": 21.0,
        "room_observed_at": at,
        "source": source,
        "pilot_expires_at": None,
    }
    proposal = {
        "pilot_tracking_allowed": False,
        "proposal_kind": "manual_fallback",
        "proposal_id": "tracking-x",
        "zone_id": "living",
        "basis_control_revision": 7,
        "manual_target_c": 21.0,
        "target_temperature_c": 21.0,
        "min_temperature_c": 21.0,
        "max_temperature_c": 21.0,
        "issued_at": at,
        "require_comfort": True,
        "quiet_max_fan": 3,
        "reason": "pilot_disabled",
    }
    correction = {
        "zone_id": "living",
        "kind": "away",
        "issued_at": at,
        "valid_until": "2026-12-13T07:00:00Z",
    }
    return {
        "ThermalTrackingSettings": [
            ("default", {}),
            ("enabled with a zone", {"enabled": True, "zone_id": "living"}),
            ("enabled without a zone", {"enabled": True}),
            ("enabled text", {"enabled": "true", "zone_id": "living"}),
            ("enabled 1", {"enabled": 1, "zone_id": "living"}),
            ("continuous", {"operation": "continuous"}),
            ("other operation", {"operation": "eco"}),
            ("minimum 5", {"minimum_temperature_c": 5}),
            ("minimum 4.999", {"minimum_temperature_c": 4.999}),
            ("minimum 30.000000000000004", {"minimum_temperature_c": 30.000000000000004}),
            ("increase 3.0", {"max_increase_c": 3.0}),
            ("increase 3.0000000000000004", {"max_increase_c": 3.0000000000000004}),
            ("decrease 0.5000000000000001", {"max_decrease_c": 0.5000000000000001}),
            ("ceiling 0", {"measured_room_ceiling_above_manual_c": 0}),
            ("ceiling 5e-324", {"measured_room_ceiling_above_manual_c": 5e-324}),
            ("lease 300", {"lease_seconds": 300}),
            ("lease 301", {"lease_seconds": 301}),
            ("lease 0", {"lease_seconds": 0}),
            ("lease 150.0", {"lease_seconds": 150.0}),
            ("lease text", {"lease_seconds": "150"}),
            ("lease bool", {"lease_seconds": True}),
            ("ages 1", {"operator_max_age_seconds": 1, "room_max_age_seconds": 1,
                        "presence_max_age_seconds": 1, "source_max_age_seconds": 1,
                        "absence_delay_seconds": 1}),
            ("delay 0", {"absence_delay_seconds": 0}),
            ("big age", {"source_max_age_seconds": 10**30}),
            ("nan tolerance", {"occupied_tolerance_c": float("nan")}),
            ("text tolerance", {"occupied_tolerance_c": "0.3"}),
            ("blank zone", {"zone_id": " "}),
            ("extra", {"note": 1}),
        ],
        "ThermalTrackingOperator": [
            ("valid", operator),
            ("target 15.9", {**operator, "target_temperature_c": 15.9}),
            ("target 30", {**operator, "target_temperature_c": 30}),
            ("direct", {**operator, "control_mode": "direct"}),
            ("off lowercase", {**operator, "master_power": "off"}),
            ("naive time", {**operator, "observed_at": "2026-12-13T06:00:00"}),
            ("Berlin time", {**operator, "observed_at": "2026-12-13T07:00:00+01:00"}),
            ("negative revision", {**operator, "control_revision": -1}),
            ("missing", {}),
        ],
        "ThermalTrackingPresence": [
            ("default", {}),
            ("full", {"valid": True, "present": False, "require_comfort": False,
                      "verified_at": at, "absent_since": "2026-12-13T05:00:00Z"}),
            ("valid text", {"valid": "true"}),
            ("present 1", {"present": 1}),
            ("naive", {"verified_at": "2026-12-13T06:00:00"}),
        ],
        "ThermalTrackingSource": [
            ("valid", source),
            ("no plan", {"status": "failed", "issued_at": at}),
            ("issue time differs", {**source, "issued_at": "2026-12-13T06:00:01Z"}),
            ("same instant in Berlin", {**source, "issued_at": "2026-12-13T07:00:00+01:00"}),
            ("power matches", {**source, "electric_power_w": [0.0]}),
            ("negative zero power", {**source, "electric_power_w": [-0.0]}),
            ("power too long", {**source, "electric_power_w": [0.0, 1.0]}),
            ("negative power", {**source, "electric_power_w": [-1e-300]}),
            ("power without a plan", {"status": "x", "issued_at": at, "electric_power_w": [1.0]}),
            ("shadow false", {**source, "shadow_only": False}),
            ("execution true", {**source, "execution_allowed": True}),
            ("empty status", {**source, "status": ""}),
        ],
        "ThermalTrackingRequest": [
            ("valid", request),
            ("no deadline key", {k: v for k, v in request.items() if k != "pilot_expires_at"}),
            ("room 85.00000000000001", {**request, "room_temperature_c": 85.00000000000001}),
            ("correction", {**request, "presence_correction": correction}),
            ("presence given", {**request, "presence": {"valid": True}}),
        ],
        "ThermalTrackingProposal": [
            ("minimal", proposal),
            ("granted", {**proposal, "pilot_tracking_allowed": True, "proposal_kind": "tracking",
                         "plan_id": "p1", "plan_revision": 1, "valid_until": at,
                         "interval_start": at, "interval_end": at, "plan_issued_at": at,
                         "absence_delay_satisfied": True, "operation": "continuous",
                         "heating_allowed": False, "electric_power_w": 0}),
            ("negative power", {**proposal, "electric_power_w": -1.0}),
            ("NaN power", {**proposal, "electric_power_w": float("nan")}),
            ("fan 4", {**proposal, "quiet_max_fan": 4}),
            ("execution true", {**proposal, "execution_allowed": True}),
            ("source other", {**proposal, "source": "user"}),
        ],
    }  # fmt: skip


def _settings() -> dict[str, list[tuple[str, Any]]]:
    """Inputs of the four models of ``thermalsettings``."""
    band = {"min_temperature_c": 20.0, "target_temperature_c": 21.0, "max_temperature_c": 22.0}
    building = dict(_rc2("heat_gain_kelvin_per_kwh"))["valid"]
    legacy = dict(_rc2("electric_gain_kelvin_per_kwh"))["valid"]
    zone = {"zone_id": "living"}
    enabled = {
        **zone,
        "enabled": True,
        "room_temperature_measurement_key": "sensor.room",
        "comfort": band,
        "model_reference": "rc2",
    }
    water, air = _water(), _air()
    buffered = {**water, "buffer": _buffer(transfer_conductance_w_per_k=500.0)}
    return {
        "ThermalDistributionMeasurementBindings": [
            ("empty", {}),
            ("all", {"air_temperature_measurement_key": "a", "water_temperature_measurement_key": "w",
                     "emitter_temperature_measurement_key": "e",
                     "buffer_temperature_measurement_key": "b"}),
            ("blank", {"air_temperature_measurement_key": " "}),
            ("empty text", {"water_temperature_measurement_key": ""}),
            ("padded", {"water_temperature_measurement_key": " w "}),
            ("int key", {"air_temperature_measurement_key": 1}),
            ("extra", {"key": "x"}),
        ],
        "ThermalDistributionObserverSettings": [
            ("valid", {"maximum_emitter_uncertainty_c": 0.5}),
            ("all", {"maximum_emitter_uncertainty_c": 1, "maximum_steps": 200000}),
            ("zero width", {"maximum_emitter_uncertainty_c": 0.0}),
            ("steps 200001", {"maximum_emitter_uncertainty_c": 1.0, "maximum_steps": 200001}),
            ("float steps", {"maximum_emitter_uncertainty_c": 1.0, "maximum_steps": 10.0}),
            ("missing", {}),
        ],
        "ThermalZoneSettings": [
            ("minimal", zone),
            ("enabled", enabled),
            ("enabled without comfort", {**enabled, "comfort": None}),
            ("enabled without a model", {k: v for k, v in enabled.items() if k != "model_reference"}),
            ("enabled int", {**enabled, "enabled": 1}),
            ("enabled without a room key", {"zone_id": "r", "enabled": True, "model_reference": "m",
                                            "comfort": {"min_temperature_c": 18.0,
                                                        "target_temperature_c": 21.0,
                                                        "max_temperature_c": 23.0}}),
            ("blank id", {"zone_id": "  "}),
            ("empty id", {"zone_id": ""}),
            ("blank presence key", {**zone, "presence_measurement_key": "\u3000"}),
            ("blank target key kept", {**zone, "target_measurement_key": " "}),
            ("building model", {**zone, "model_parameters": building}),
            ("legacy model", {**zone, "model_parameters": legacy}),
            ("both gains", {**zone, "model_parameters": {**building, **legacy}}),
            ("history bounds", {**zone, "state_history_hours": 168, "minimum_state_history_hours": 1}),
            ("history 169", {**zone, "state_history_hours": 169}),
            ("history float", {**zone, "state_history_hours": 48.0}),
            ("window 300", {**zone, "state_room_observation_window_seconds": 300}),
            ("window 299", {**zone, "state_room_observation_window_seconds": 299}),
            ("window with water", {**zone, "state_room_observation_window_seconds": 600,
                                   "distribution": water}),
            ("recovery 20", {**zone, "recovery_max_heating_rate_kelvin_per_hour": 20}),
            ("recovery 0", {**zone, "recovery_max_heating_rate_kelvin_per_hour": 0}),
            ("target age 86401", {**zone, "target_max_age_seconds": 86401}),
            ("absence minimum 25", {**zone, "absence_minimum_temperature_c": 25}),
            ("absence minimum 4.9", {**zone, "absence_minimum_temperature_c": 4.9}),
            ("coasting 1", {**zone, "allow_warm_coasting": 1}),
            ("air with an air key", {**zone, "distribution": air,
                                     "distribution_measurements": {
                                         "air_temperature_measurement_key": "a"}}),
            ("air with a water key", {**zone, "distribution": air,
                                      "distribution_measurements": {
                                          "water_temperature_measurement_key": "w"}}),
            ("direct with a key", {**zone, "distribution_measurements": {
                "air_temperature_measurement_key": "a"}}),
            ("water with keys", {**zone, "distribution": water, "distribution_measurements": {
                "water_temperature_measurement_key": "w",
                "emitter_temperature_measurement_key": "e"}}),
            ("water buffer key without a buffer", {**zone, "distribution": water,
                                                   "distribution_measurements": {
                                                       "buffer_temperature_measurement_key": "b"}}),
            ("water buffer key with a buffer", {**zone, "distribution": buffered,
                                                "distribution_measurements": {
                                                    "buffer_temperature_measurement_key": "b"}}),
            ("observer with water", {**zone, "distribution": water,
                                     "distribution_observer": {"maximum_emitter_uncertainty_c": 1}}),
            ("observer with air", {**zone, "distribution": air,
                                   "distribution_observer": {"maximum_emitter_uncertainty_c": 1}}),
            ("water with a legacy model", {**zone, "distribution": water,
                                           "model_parameters": legacy}),
            ("water with a building model", {**zone, "distribution": water,
                                             "model_parameters": building}),
            ("unknown kind", {**zone, "distribution": {"kind": "steam"}}),
            ("extra", {**zone, "note": 1}),
        ],
        "ThermalCommonSettings": [
            ("default", {}),
            ("shadow", {"mode": "shadow"}),
            ("other mode", {"mode": "auto"}),
            ("zones", {"zones": {"living": {}, "kitchen": {"zone_id": "kitchen"}}}),
            ("zone id mismatch", {"zones": {"living": {"zone_id": "kitchen"}}}),
            ("blank zone key", {"zones": {" ": {}}}),
            ("int zone key", {"zones": {1: {}}}),
            ("zone not a dict", {"zones": {"living": 3}}),
            ("zones a list", {"zones": [1]}),
            ("zone id None", {"zones": {"living": {"zone_id": None}}}),
            ("tracking", {"tracking": {"enabled": True, "zone_id": "living"}}),
            ("tracking without a zone", {"tracking": {"enabled": True}}),
            ("limit 3600", {"planning_time_limit_seconds": 3600}),
            ("limit 0", {"planning_time_limit_seconds": 0}),
            ("block None", {"electric_power_block_seconds": None}),
            ("block 2700", {"electric_power_block_seconds": 2700}),
            ("block 1000", {"electric_power_block_seconds": 1000}),
            ("block 0", {"electric_power_block_seconds": 0}),
            ("block 1800.0", {"electric_power_block_seconds": 1800.0}),
            ("memory 127", {"solver_process_memory_limit_mb": 127}),
            ("grace 30", {"solver_process_grace_seconds": 30}),
            ("polish 60.000000000000014", {"pattern_polish_seconds": 60.000000000000014}),
            ("bool ttl", {"plan_ttl_seconds": True}),
            ("bool delay", {"absence_delay_seconds": False}),
            ("text ttl", {"plan_ttl_seconds": "60"}),
            ("float ages", {"measurement_max_age_seconds": 60.0, "presence_max_age_seconds": 1.5}),
            ("zero ttl", {"plan_ttl_seconds": 0}),
            ("extra", {"live": True}),
        ],
    }  # fmt: skip


def _inputs() -> dict[str, list[tuple[str, Any]]]:
    return {
        "ThermalModel": [
            ("empty", {}),
            ("extra", {"note": "x"}),
            ("two extras", {"a": 1, "b": None}),
            ("text", "text"),
            ("list", []),
        ],  # fmt: skip
        "ThermalRC2Parameters": _rc2("electric_gain_kelvin_per_kwh"),
        "ThermalBuildingRC2Parameters": _rc2("heat_gain_kelvin_per_kwh"),
        "ThermalObservation": _observation(),
        "ThermalState": _state(),
        "ThermalComfortBand": _comfort(),
        "TemperatureInterval": _temperature_interval(),
        "ThermalPlan": _plan(),
        "SampleQuality": _quality(),
        "MeasurementSample": _sample(),
        **_distribution_models(),
        "DistributionStepResult": _step_result(),
        "ThermalFitResult": _fit_result(),
        "ThermalEmitterEstimate": _emitter_estimate(),
        "AbsenceInput": [*_absence_bounds(), ("empty", {})],
        "AbsenceRecord": _absence_record(),
        "PresenceAbsence": _absence_bounds(),
        "PresenceCorrection": _presence_correction(),
        "PresenceEstimate": _presence_estimate(),
        **_tracking(),
        **_settings(),
    }


def _json_text(data: dict[str, Any]) -> str | None:
    """The JSON text of ``data``, ``None`` if it holds an object JSON cannot write."""
    try:
        return json.dumps(data)
    except (TypeError, ValueError):
        return None


def _validate_case() -> Case:
    case = Case(
        "thermalmodels/validate",
        validate,
        "The thermal models and the sample quality: model_validate (lax, strict, UTC and "
        "Berlin), model_validate_json (lax, strict), errors, dumps and repr.",
    )
    inputs = _inputs()
    for model in MODELS:
        for label, data in inputs[model]:
            for ctx in (UTC_CTX, BERLIN_CTX):
                zone = "UTC" if ctx is UTC_CTX else "Berlin"
                case.call(f"{model} {zone} python {label}", ctx, model, encode(data), "python")
            case.call(f"{model} UTC strict {label}", UTC_CTX, model, encode(data), "strict")
            text = _json_text(data)
            if text is not None:
                for kind in ("json", "json_strict"):
                    case.call(f"{model} UTC {kind} {label}", UTC_CTX, model, text, kind)
        case.call(f"{model} UTC python not a dict", UTC_CTX, model, encode([1]), "python")
    # A model instance as input, of the model itself and of a subclass (TemperatureInterval
    # is a ThermalComfortBand), with its date-times.
    interval = encode(TemperatureInterval.model_validate(_temperature_interval()[0][1]))
    for kind in ("python", "strict"):
        for name in ("ThermalComfortBand", "TemperatureInterval"):
            case.call(f"{name} UTC {kind} TemperatureInterval instance", UTC_CTX, name,
                      interval, kind)  # fmt: skip
    # A dict with the key "model" is no instance: its pair ["model", 1] stays data.
    case.call("ThermalModel UTC python dict with the key model", UTC_CTX, "ThermalModel",
              encode({"model": 1, 2: 3}), "python")  # fmt: skip
    # The longest plan and one interval more (the bound does not depend on the mode).
    case.call("ThermalPlan UTC json 384 intervals", UTC_CTX, "ThermalPlan",
              json.dumps(_contiguous(384)), "json")  # fmt: skip
    case.call("ThermalPlan UTC json 385 intervals", UTC_CTX, "ThermalPlan",
              json.dumps(_contiguous(385)), "json")  # fmt: skip
    case.call("ThermalPlan UTC python 385 intervals", UTC_CTX, "ThermalPlan",
              encode(_contiguous(385)), "python")  # fmt: skip
    return case


def _describe_case() -> Case:
    case = Case(
        "thermalmodels/describe",
        describe,
        "model_fields, the configuration and the decorators of the thermal models: fields, "
        "defaults, factories, annotations and validators, which the Rust declarations state "
        "too.",
    )
    for model in MODELS:
        case.call(model, model)
    return case


def record() -> list[Case]:
    """Record the cases of the thermal models."""
    with _bundled_zone_data(), _frozen_clock():
        return [_validate_case(), _describe_case()]
