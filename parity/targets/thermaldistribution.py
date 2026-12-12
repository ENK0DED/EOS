"""Golden cases of ``akkudoktoreos/thermal/thermaldistribution.py``.

The direct, air and water distributions, each with their declared variants (fan levels,
fixed circulation, source flow, a buffer by conductance or by mass flow), are passed as the
dicts the settings validate; ``building`` is a dict with the name of its class. A
``flow_or_fan`` signal goes in ``options`` (left out: the default ``None``).

``step_distribution_sweep`` integrates seeded full-mantissa states, powers, outdoor
temperatures and durations with every distribution; each element is the encoded result or
the class and text of the error.
"""

from typing import Any

import numpy as np
from pydantic import BaseModel

from akkudoktoreos.thermal import thermaldistribution as td
from akkudoktoreos.thermal.thermalmodels import ThermalBuildingRC2Parameters, ThermalRC2Parameters
from parity.case import Case
from parity.pydantictimecodec import encode, instance_outcome

DISTRIBUTIONS: dict[str, type[BaseModel]] = {
    "direct": td.DirectDistributionSettings,
    "air": td.AirDistributionSettings,
    "water": td.WaterDistributionSettings,
}

BUILDINGS: dict[str, type[BaseModel]] = {
    "ThermalBuildingRC2Parameters": ThermalBuildingRC2Parameters,
    "ThermalRC2Parameters": ThermalRC2Parameters,
}


def _distribution(data: dict[str, Any]) -> Any:
    """The validated distribution of ``data``, chosen by its ``kind``."""
    return DISTRIBUTIONS[data["kind"]].model_validate(data)


def _building(data: dict[str, Any]) -> Any:
    """The validated building of ``data``, of the class named in ``data["class"]``."""
    fields = {key: value for key, value in data.items() if key != "class"}
    return BUILDINGS[data["class"]].model_validate(fields)


def distribution_state_names(distribution: dict[str, Any]) -> Any:
    """``distribution_state_names`` of the validated ``distribution``."""
    return td.distribution_state_names(_distribution(distribution))


def distribution_additional_state_names(distribution: dict[str, Any]) -> Any:
    """``distribution_additional_state_names`` of the validated ``distribution``."""
    return td.distribution_additional_state_names(_distribution(distribution))


def distribution_temperature_bounds(distribution: dict[str, Any]) -> Any:
    """``distribution_temperature_bounds`` of the validated ``distribution``."""
    return td.distribution_temperature_bounds(_distribution(distribution))


def source_temperature_state_index(distribution: dict[str, Any]) -> Any:
    """``source_temperature_state_index`` of the validated ``distribution``."""
    return td.source_temperature_state_index(_distribution(distribution))


def source_flow_conductance_w_per_k(distribution: dict[str, Any], options: dict[str, Any]) -> Any:
    """``source_flow_conductance_w_per_k`` with ``flow_or_fan`` from ``options``."""
    return td.source_flow_conductance_w_per_k(_distribution(distribution), **options)


def distribution_electric_power_w(distribution: dict[str, Any], options: dict[str, Any]) -> Any:
    """``distribution_electric_power_w`` with ``flow_or_fan`` from ``options``."""
    return td.distribution_electric_power_w(_distribution(distribution), **options)


def distribution_quality_flags(distribution: dict[str, Any], options: dict[str, Any]) -> Any:
    """``distribution_quality_flags`` with ``flow_or_fan`` from ``options``."""
    return td.distribution_quality_flags(_distribution(distribution), **options)


def distribution_capacities_j_per_k(building: dict[str, Any], distribution: dict[str, Any]) -> Any:
    """``distribution_capacities_j_per_k`` of the validated building and distribution."""
    return td.distribution_capacities_j_per_k(_building(building), _distribution(distribution))


def build_distribution_dynamics(
    building: dict[str, Any], distribution: dict[str, Any], seconds: Any, options: dict[str, Any]
) -> Any:
    """``build_distribution_dynamics``: the A, B and E slices of the transition."""
    return td.build_distribution_dynamics(
        _building(building), _distribution(distribution), seconds=seconds, **options
    )


def step_distribution(
    building: dict[str, Any],
    distribution: dict[str, Any],
    temperatures_c: list[Any],
    thermal_power_w: Any,
    outdoor_temperature_c: Any,
    seconds: Any,
    options: dict[str, Any],
) -> dict[str, Any]:
    """``step_distribution``: the repr, value and dumps of the result."""
    result = td.step_distribution(
        _building(building),
        _distribution(distribution),
        temperatures_c,
        thermal_power_w=thermal_power_w,
        outdoor_temperature_c=outdoor_temperature_c,
        seconds=seconds,
        **options,
    )
    return instance_outcome(result)


def step_distribution_sweep(
    building: dict[str, Any],
    distribution: dict[str, Any],
    temperatures_c: np.ndarray,
    thermal_power_w: np.ndarray,
    outdoor_temperature_c: np.ndarray,
    seconds: np.ndarray,
    options: dict[str, Any],
) -> list[Any]:
    """``step_distribution`` per element: the encoded result, or ``[class, text]``."""
    built, settings = _building(building), _distribution(distribution)
    results: list[Any] = []
    for state, power, outside, dt in zip(
        temperatures_c, thermal_power_w, outdoor_temperature_c, seconds
    ):
        try:
            result = td.step_distribution(
                built,
                settings,
                [float(value) for value in state],
                thermal_power_w=float(power),
                outdoor_temperature_c=float(outside),
                seconds=float(dt),
                **options,
            )
        except (ValueError, TypeError) as error:
            results.append([type(error).__name__, str(error)])
            continue
        results.append(encode(result))
    return results


def _bounds(low: float, high: float) -> dict[str, Any]:
    return {"min_temperature_c": low, "max_temperature_c": high}


def _settings() -> dict[str, dict[str, Any]]:
    air = {
        "kind": "air",
        "air_capacity_j_per_k": 50000.0,
        "air_temperature_bounds": _bounds(15.0, 45.0),
        "fan_levels": [
            {"level_id": "low", "conductance_w_per_k": 120.0},
            {
                "level_id": "high",
                "conductance_w_per_k": 340.5,
                "electric_power_w": 25.0,
                "electricity_included_in_cop": False,
            },
            {
                "level_id": "cop",
                "conductance_w_per_k": 200.0,
                "electric_power_w": 10.0,
                "electricity_included_in_cop": True,
            },
        ],
        "default_fan_level_id": "low",
    }
    water = {
        "kind": "water",
        "emitter_type": "radiator",
        "water_capacity_j_per_k": 210000.0,
        "emitter_capacity_j_per_k": 150000.0,
        "water_to_emitter_conductance_w_per_k": 410.0,
        "emitter_to_room_conductance_w_per_k": 255.0,
        "water_temperature_bounds": _bounds(20.0, 60.0),
        "emitter_temperature_bounds": _bounds(18.0, 55.0),
    }
    flow = {
        **water,
        "source_mass_flow_kg_per_s": 0.25,
        "fluid_specific_heat_j_per_kg_k": 4186.0,
        "pump_electric_power_w": 35.0,
        "pump_electricity_included_in_cop": False,
        "circulation_operation": "fixed_entire_horizon",
    }
    buffer = {
        "capacity_j_per_k": 1.25e6,
        "temperature_bounds": _bounds(20.0, 70.0),
        "transfer_conductance_w_per_k": 650.0,
    }
    flow_buffer = {
        "capacity_j_per_k": 8.0e5,
        "temperature_bounds": _bounds(25.0, 65.0),
        "transfer_mass_flow_kg_per_s": 0.15,
        "fluid_specific_heat_j_per_kg_k": 4180.0,
    }
    return {
        "direct": {"kind": "direct"},
        "air": air,
        "air fixed": {**air, "circulation_operation": "fixed_entire_horizon"},
        "water": water,
        "water flow": flow,
        "water no cp": {**water, "pump_electric_power_w": 20.0,
                        "circulation_operation": "fixed_entire_horizon"},
        "water included": {**water, "pump_electricity_included_in_cop": True,
                           "circulation_operation": "fixed_entire_horizon"},
        "underfloor buffer": {**water, "emitter_type": "underfloor", "buffer": buffer,
                              "source_mass_flow_kg_per_s": 0.3,
                              "fluid_specific_heat_j_per_kg_k": 4186.0},
        "water flow buffer": {**flow, "buffer": flow_buffer},
        "water zero flow buffer": {**water, "buffer": {**flow_buffer,
                                                      "transfer_mass_flow_kg_per_s": 0.0}},
    }  # fmt: skip


def _buildings() -> dict[str, dict[str, Any]]:
    return {
        "building": {"class": "ThermalBuildingRC2Parameters", "room_loss_per_hour": 0.12,
                     "room_mass_exchange_per_hour": 0.35, "mass_capacity_ratio": 4.5,
                     "heat_gain_kelvin_per_kwh": 0.9},
        "light building": {"class": "ThermalBuildingRC2Parameters", "room_loss_per_hour": 0.9,
                           "room_mass_exchange_per_hour": 4.0, "mass_capacity_ratio": 0.3,
                           "heat_gain_kelvin_per_kwh": 25.0},
        "tiny gain": {"class": "ThermalBuildingRC2Parameters", "room_loss_per_hour": 0.1,
                      "room_mass_exchange_per_hour": 0.3, "mass_capacity_ratio": 4.0,
                      "heat_gain_kelvin_per_kwh": 5e-324},
        "electric": {"class": "ThermalRC2Parameters", "room_loss_per_hour": 0.1,
                     "room_mass_exchange_per_hour": 0.3, "mass_capacity_ratio": 4.0,
                     "electric_gain_kelvin_per_kwh": 1.0},
    }  # fmt: skip


# Signals of ``flow_or_fan``: absent (the default), None, fan levels and flows.
SIGNALS: dict[str, dict[str, Any]] = {
    "default": {},
    "None": {"flow_or_fan": None},
    "low": {"flow_or_fan": "low"},
    "high": {"flow_or_fan": "high"},
    "cop": {"flow_or_fan": "cop"},
    "unknown level": {"flow_or_fan": "mid"},
    "empty level": {"flow_or_fan": ""},
    "flow": {"flow_or_fan": 0.4},
    "zero flow": {"flow_or_fan": 0.0},
    "negative zero flow": {"flow_or_fan": -0.0},
    "negative flow": {"flow_or_fan": -0.1},
    "int flow": {"flow_or_fan": 1},
    "bool flow": {"flow_or_fan": True},
    "nan flow": {"flow_or_fan": float("nan")},
    "inf flow": {"flow_or_fan": float("inf")},
    "huge flow": {"flow_or_fan": 1e305},
}


def _names_cases() -> list[Case]:
    cases = []
    for function in (
        distribution_state_names,
        distribution_additional_state_names,
        distribution_temperature_bounds,
        source_temperature_state_index,
    ):
        case = Case(
            f"thermaldistribution/{function.__name__}",
            function,
            f"{function.__name__} of each distribution.",
        )
        for label, data in _settings().items():
            case.call(label, data)
        cases.append(case)
    return cases


def _signal_cases() -> list[Case]:
    cases = []
    for function in (
        source_flow_conductance_w_per_k,
        distribution_electric_power_w,
        distribution_quality_flags,
    ):
        case = Case(
            f"thermaldistribution/{function.__name__}",
            function,
            f"{function.__name__} of each distribution with each flow/fan signal.",
        )
        for label, data in _settings().items():
            for signal, options in SIGNALS.items():
                case.call(f"{label} {signal}", data, options)
        cases.append(case)
    return cases


def _capacities_case() -> Case:
    case = Case(
        "thermaldistribution/distribution_capacities_j_per_k",
        distribution_capacities_j_per_k,
        "Absolute capacities from the thermal gain, the electric model refused, and "
        "capacities outside numerical support.",
    )
    for building_label, building in _buildings().items():
        for label, data in _settings().items():
            case.call(f"{building_label} {label}", building, data)
    return case


def _dynamics_case() -> Case:
    case = Case(
        "thermaldistribution/build_distribution_dynamics",
        build_distribution_dynamics,
        "The exact ZOH A, B and E of each distribution for zero, fractional and long steps, "
        "and the refused durations and signals.",
    )
    buildings = _buildings()
    building = buildings["building"]
    for label, data in _settings().items():
        for seconds in (0.0, 0.5, 60, 900.0, 3600.0, 86400.0 * 3):
            case.call(f"{label} {seconds!r}", building, data, seconds, {})
        case.call(f"{label} light", buildings["light building"], data, 900.0, {})
    settings = _settings()
    refused: tuple[tuple[str, Any], ...] = (
        ("negative", -1.0), ("nan", float("nan")), ("bool", True), ("str", "60"), ("huge", 1e300),
    )  # fmt: skip
    for label, duration in refused:
        case.call(f"water {label} seconds", building, settings["water"], duration, {})
    for signal in ("high", "unknown level", "flow", "negative flow", "bool flow"):
        for label in ("direct", "air", "water flow", "water"):
            case.call(f"{label} {signal}", building, settings[label], 300.0, SIGNALS[signal])
    case.call("electric", buildings["electric"], settings["air"], 300.0, {})
    case.call("tiny gain", buildings["tiny gain"], settings["water"], 300.0, {})
    return case


def _states(label: str) -> list[float]:
    count = len(td.distribution_state_names(_distribution(_settings()[label])))
    return [21.0, 20.5, 35.0, 30.0, 45.0][:count]


def _step_case() -> Case:
    case = Case(
        "thermaldistribution/step_distribution",
        step_distribution,
        "One integrated step of each distribution with its heat balances, and every refused input.",
    )
    buildings = _buildings()
    building = buildings["building"]
    settings = _settings()
    for label, data in settings.items():
        states = _states(label)
        case.call(f"{label} heat", building, data, states, 3500.0, -5.0, 900.0, {})
        case.call(f"{label} idle", building, data, states, 0.0, 10.0, 900.0, {})
        case.call(f"{label} zero", building, data, states, 1000.0, 0.0, 0.0, {})
        case.call(f"{label} day", building, data, states, 8000.0, -15.0, 86400.0, {})
        case.call(f"{label} int", building, data, [21] * len(states), 3000, 5, 600, {})
        hot = [21.0, 20.0, 70.0, 80.0, 90.0][: len(states)]
        case.call(f"{label} above bounds", building, data, hot, 9000.0, 0.0, 3600.0, {})
        cold = [21.0, 20.0, 1.0, 2.0, 3.0][: len(states)]
        case.call(f"{label} below bounds", building, data, cold, 0.0, -20.0, 3600.0, {})
    water, states = settings["water flow"], _states("water flow")
    for name, args in (
        ("negative power", (states, -1.0, 0.0, 60.0)),
        ("bool power", (states, True, 0.0, 60.0)),
        ("nan outdoor", (states, 1.0, float("nan"), 60.0)),
        ("negative seconds", (states, 1.0, 0.0, -60.0)),
        ("short state", (states[:-1], 1.0, 0.0, 60.0)),
        ("long state", ([*states, 1.0], 1.0, 0.0, 60.0)),
        ("nan state", ([float("nan"), *states[1:]], 1.0, 0.0, 60.0)),
        ("str state", (["21", *states[1:]], 1.0, 0.0, 60.0)),
        ("overflow", ([1e308, *states[1:]], 1e308, 0.0, 1e300)),
    ):
        case.call(f"water flow {name}", building, water, *args, {})
    for signal in ("high", "unknown level", "flow", "zero flow", "negative flow", "int flow"):
        for label in ("direct", "air", "water flow", "underfloor buffer"):
            case.call(
                f"{label} {signal}", building, settings[label], _states(label), 2000.0, 0.0,
                900.0, SIGNALS[signal],
            )  # fmt: skip
    case.call("electric", buildings["electric"], settings["direct"], [21.0, 20.0], 1.0, 0.0,
              60.0, {})  # fmt: skip
    case.call("light building", buildings["light building"], settings["underfloor buffer"],
              _states("underfloor buffer"), 2500.0, 3.0, 1800.0, {})  # fmt: skip
    # Results that overflow after the finiteness check: the reference computes the bound
    # violation and the buffer energy with NumPy scalars, which the error shows as
    # np.float64, next to fields it converted to Python floats.
    for label, bounds in (("air", "air_temperature_bounds"),
                          ("underfloor buffer", "water_temperature_bounds")):  # fmt: skip
        far = {**settings[label], bounds: {"min_temperature_c": 1e308, "max_temperature_c": 1e308}}
        state = [0.0, 0.0, -1e308, 0.0, 0.0][: len(_states(label))]
        case.call(f"{label} bound overflow", building, far, state, 0.0, 0.0, 0.0, {})
    for buffer in (1e306, 1e307, 1e308):
        case.call(f"buffer {buffer!r} overflow", building, settings["underfloor buffer"],
                  [0.0, 0.0, 0.0, 0.0, buffer], 0.0, 0.0, 1.0, {})  # fmt: skip
    return case


def _sweep_case() -> Case:
    case = Case(
        "thermaldistribution/step_distribution_sweep",
        step_distribution_sweep,
        "step_distribution over seeded full-mantissa states, powers, outdoor temperatures and "
        "durations (zero included) with every distribution.",
    )
    rng = np.random.default_rng(20240607)
    buildings = _buildings()
    for label, data in _settings().items():
        count = len(_states(label))
        size = 64
        states = rng.uniform(-10.0, 80.0, (size, count))
        powers = rng.uniform(0.0, 12000.0, size)
        powers[:4] = 0.0
        outdoor = rng.uniform(-25.0, 35.0, size)
        seconds = rng.uniform(0.0, 7200.0, size)
        seconds[4] = 0.0
        for building_label in ("building", "light building"):
            case.sweep(
                f"{building_label} {label}",
                ("temperatures_c", "thermal_power_w", "outdoor_temperature_c", "seconds"),
                buildings[building_label], data, states, powers, outdoor, seconds, {},
            )  # fmt: skip
    return case


def record() -> list[Case]:
    """Record the cases of the heat distribution."""
    return [
        *_names_cases(),
        *_signal_cases(),
        _capacities_case(),
        _dynamics_case(),
        _step_case(),
        _sweep_case(),
    ]
