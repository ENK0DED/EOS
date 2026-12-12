"""Thermal devices for the golden cases of the thermal model and of the kernel.

Not a target: ``parity.targets.modelsthermal`` and the kernel targets build their devices here.

Two kinds of devices:

- Devices as a server builds them, with ``thermal.planninginput.build_thermal_device``: a
  building, a heat pump with a performance map or with paired operating points, and direct
  heating (2 states) or an air distribution (3 states). The profiles are those of
  ``tests/test_searchscenarios.py`` and ``tests/test_thermaldevice.py``.
- Rough devices made by hand from random numbers that use all bits of a double, with what
  the built devices do not have: slots without operating points, operating points of the
  same heat, a first point of 0 W, weights per tier, defrost rates.
"""

import math
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.heatpump import (
    HeatPumpDefrostSettings,
    HeatPumpElectricalSettings,
    HeatPumpProfile,
)
from akkudoktoreos.devices.models import thermal as thm
from akkudoktoreos.thermal.planninginput import build_thermal_device
from akkudoktoreos.thermal.thermaldistribution import (
    AirDistributionSettings,
    AirFanLevel,
    DirectDistributionSettings,
    DistributionTemperatureBounds,
)
from akkudoktoreos.thermal.thermalmodels import (
    ThermalBuildingRC2Parameters,
    ThermalComfortBand,
)

# A heat pump with a performance map (coefficient of performance and maximum heat).
MAP_PROFILE = HeatPumpProfile.model_validate(
    {
        "profile_id": "scenario_air_to_air",
        "heat_pump_type": "air_to_air",
        "cop_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "cop": c}
            for t, c in [(-20, 2.0), (-7, 2.6), (2, 3.3), (7, 4.0), (20, 5.0)]
        ],
        "thermal_max_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "thermal_power_w": q}
            for t, q in [(-20, 4000.0), (-7, 5000.0), (2, 5800.0), (7, 6300.0), (20, 7000.0)]
        ],
        "thermal_min_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "thermal_power_w": 1200.0}
            for t in (-20, 20)
        ],
        "provenance": {
            "source": "scenario",
            "quality": "user_supplied",
            "electric_power_basis": "total_system",
        },
    }
)

# A heat pump with paired operating points that interpolate between outdoor temperatures.
POINTS_PROFILE = HeatPumpProfile.model_validate(
    {
        "profile_id": "operating",
        "heat_pump_type": "air_to_air",
        "cop_points": [
            {"outdoor_temperature_c": -10.0, "delivery_temperature_c": 20.0, "cop": 2.5},
            {"outdoor_temperature_c": 10.0, "delivery_temperature_c": 20.0, "cop": 4.0},
        ],
        "thermal_max_points": [
            {"outdoor_temperature_c": t, "delivery_temperature_c": 20.0, "thermal_power_w": 4500.0}
            for t in (-10.0, 10.0)
        ],
        "operating_points": [
            {
                "outdoor_temperature_c": t,
                "delivery_temperature_c": 20.0,
                "thermal_power_w": q,
                "electric_power_w": e,
                "point_id": f"p{t}-{q}",
                "source": "test",
            }
            for t, rows in {
                -10.0: [(1500, 700), (3000, 1500), (4500, 2500)],
                0.0: [(1500, 500), (3000, 1000), (4500, 1700)],
                10.0: [(1500, 350), (3000, 700), (4500, 1200)],
            }.items()
            for q, e in rows
        ],
        "operating_point_interpolation": "linear_common_heat",
        "provenance": {
            "source": "test",
            "quality": "user_supplied",
            "electric_power_basis": "total_system",
        },
    }
)

BUILDING = ThermalBuildingRC2Parameters(
    room_loss_per_hour=0.12,
    room_mass_exchange_per_hour=0.6,
    mass_capacity_ratio=4.0,
    heat_gain_kelvin_per_kwh=1.8,
)
ELECTRICAL = HeatPumpElectricalSettings(
    standby_power_w=5.0,
    running_auxiliary_power_w=20.0,
    startup_energy_wh=30.0,
    extras_are_outside_cop=True,
    startup_warmup_seconds=120.0,
)
AIR = AirDistributionSettings(
    air_capacity_j_per_k=200_000.0,
    air_temperature_bounds=DistributionTemperatureBounds(
        min_temperature_c=5.0, max_temperature_c=45.0
    ),
    fan_levels=(
        AirFanLevel(
            level_id="mid",
            conductance_w_per_k=400.0,
            electric_power_w=30.0,
            electricity_included_in_cop=False,
        ),
    ),
    default_fan_level_id="mid",
    circulation_operation="fixed_entire_horizon",
)
DAY = ThermalComfortBand(min_temperature_c=20.5, target_temperature_c=21.5, max_temperature_c=23.0)
NIGHT = ThermalComfortBand(
    min_temperature_c=18.5, target_temperature_c=19.5, max_temperature_c=24.0
)


def outdoor_forecast(seed: int, slots: int, mean_c: float, swing_k: float) -> np.ndarray:
    """Return an outdoor temperature per slot: a day wave around a mean plus noise [°C]."""
    rng = np.random.default_rng(seed)
    wave = np.sin(np.linspace(0.0, 2.0 * math.pi, slots, endpoint=False) - 2.0)
    return np.asarray(mean_c + swing_k * wave + rng.uniform(-0.8, 0.8, slots))


def comfort_bands(slots: int) -> list[ThermalComfortBand]:
    """Return a band per slot: a night band in the first and last sixth, a day band between."""
    edge = slots // 6
    return [NIGHT if slot < edge or slot >= slots - edge else DAY for slot in range(slots)]


def built_thermal(
    kind: str,
    slots: int,
    *,
    seed: int,
    slot_seconds: float,
    first_slot_fraction: float = 1.0,
    mean_c: float = 0.0,
    profile: HeatPumpProfile = MAP_PROFILE,
    **kwargs: Any,
) -> thm.ThermalParams:
    """Return a thermal device as a server builds it.

    Args:
        kind: ``"direct"`` (2 states) or ``"air"`` (3 states).
        slots: Number of slots of the horizon.
        seed: Seed of the outdoor temperature and the initial temperatures.
        slot_seconds: Slot duration [s].
        first_slot_fraction: Part of slot 0 still ahead.
        mean_c: Mean outdoor temperature [°C].
        profile: The heat pump.
        **kwargs: Further arguments of ``build_thermal_device``.

    Returns:
        The device, with the arrays of the compiled functions already built.
    """
    direct = kind == "direct"
    rng = np.random.default_rng(seed)
    arguments: dict[str, Any] = {
        "outdoor_c": outdoor_forecast(seed, slots, mean_c, 4.0),
        "comfort_bands": comfort_bands(slots),
        "initial_temperature_c": rng.uniform(19.0, 22.5, 2 if direct else 3),
        "delivery_temperature_c": 20.0,
        "slot_seconds": slot_seconds,
        "first_slot_fraction": first_slot_fraction,
        "electrical": ELECTRICAL,
    }
    arguments.update(kwargs)
    unit = build_thermal_device(
        BUILDING, DirectDistributionSettings() if direct else AIR, profile, **arguments
    )
    unit.arrays()
    return unit


def frost_thermal(
    slots: int, *, seed: int, slot_seconds: float, **kwargs: Any
) -> thm.ThermalParams:
    """Return an air device around 0 °C with defrost rates, a power limit and barred slots."""
    rng = np.random.default_rng(seed + 1)
    blocked = rng.random(slots) < 0.15
    blocked[0] = False
    arguments: dict[str, Any] = {
        "profile": POINTS_PROFILE,
        "blocked": blocked,
        "relative_humidity": rng.uniform(75.0, 100.0, slots),
        "defrost": HeatPumpDefrostSettings(mode="frost_physics", allow_unknown_cop_basis=True),
        "max_electric_power_w": 1400.0,
        "initial_running": True,
        "under_weight": rng.uniform(0.2, 3.0, (slots, 3)),
        "name": "frost",
    }
    arguments.update(kwargs)
    return built_thermal("air", slots, seed=seed, slot_seconds=slot_seconds, **arguments)


def rough_thermal_arguments(
    seed: int,
    slots: int,
    states: int,
    *,
    points: int = 5,
    slot_hours: Optional[np.ndarray] = None,
    limit_w: float = math.inf,
    defrost: bool = True,
) -> dict[str, Any]:
    """Return the constructor arguments of a rough thermal device.

    Args:
        seed: Seed of all numbers.
        slots: Number of slots of the horizon.
        states: 2 or 3 temperature states.
        points: Width of the operating table.
        slot_hours: Hours of each slot; random by default.
        limit_w: Electric power limit [W].
        defrost: Whether the device has defrost rates.

    Returns:
        The keyword arguments of ``ThermalParams``.
    """
    rng = np.random.default_rng(seed)
    weight = rng.uniform(0.05, 1.0, (slots, states, states))
    dynamics_a = (
        weight / weight.sum(axis=2, keepdims=True) * rng.uniform(0.85, 0.995, (slots, 1, 1))
    )
    count = rng.integers(0, points + 1, slots)
    if slots:
        count[0] = points
    steps = rng.uniform(100.0, 1500.0, (slots, points))
    steps[rng.random((slots, points)) < 0.2] = 0.0
    heat = np.cumsum(steps, axis=1)
    electric = heat / rng.uniform(2.0, 5.0, (slots, points))
    for slot in range(slots):
        if count[slot] > 0:
            heat[slot, count[slot] :] = heat[slot, count[slot] - 1]
            electric[slot, count[slot] :] = electric[slot, count[slot] - 1]
    comfort_min = rng.uniform(17.0, 21.0, slots)
    protection = comfort_min - rng.uniform(1.0, 6.0, slots)
    protection[rng.random(slots) < 0.2] = -math.inf
    arguments: dict[str, Any] = {
        "initial_temperature_c": rng.uniform(18.0, 23.0, states),
        "dynamics_a": dynamics_a,
        "dynamics_b": rng.uniform(0.0, 1e-3, (slots, states)),
        "dynamics_e": rng.uniform(0.0, 0.1, (slots, states)),
        "outdoor_c": rng.uniform(-15.0, 15.0, slots),
        "slot_hours": rng.uniform(0.05, 1.0, slots) if slot_hours is None else slot_hours,
        "comfort_min_c": comfort_min,
        "comfort_max_c": comfort_min + rng.uniform(0.5, 4.0, slots),
        "operating_heat_w": heat,
        "operating_electric_w": electric,
        "operating_count": count,
        "capacity_wh_per_k": rng.uniform(50.0, 3000.0, states),
        "reference_temperature_c": rng.uniform(19.0, 23.0, states),
        "protection_min_c": protection,
        "blocked": rng.random(slots) < 0.15,
        "fixed_power_w": rng.uniform(0.0, 60.0, slots),
        "initial_running": bool(rng.random() < 0.5),
        "running_auxiliary_power_w": float(rng.uniform(0.0, 50.0)),
        "startup_energy_wh": float(rng.uniform(0.0, 60.0)),
        "startup_warmup_s": float(rng.uniform(0.0, 300.0)),
        "max_electric_power_w": limit_w,
        "reference_heat_w": float(rng.uniform(0.0, 2000.0)),
        "under_weight": rng.uniform(0.1, 3.0, (slots, 3)),
        "name": f"rough{seed}",
    }
    if defrost:
        arguments["defrost_rate_per_hour"] = rng.uniform(0.0, 1.5, (slots, points))
        arguments["defrost_electric_w"] = rng.uniform(0.0, 200.0, (slots, points))
        arguments["defrost_flags"] = ("made_by_hand",)
    return arguments


def rough_thermal(seed: int, slots: int, states: int, **kwargs: Any) -> thm.ThermalParams:
    """Return a rough thermal device, with the arrays of the compiled functions already built.

    Args:
        seed: Seed of all numbers.
        slots: Number of slots of the horizon.
        states: 2 or 3 temperature states.
        **kwargs: Further arguments of ``rough_thermal_arguments``.
    """
    unit = thm.ThermalParams(**rough_thermal_arguments(seed, slots, states, **kwargs))
    unit.arrays()
    return unit


def barred(unit: thm.ThermalParams) -> np.ndarray:
    """Return per slot whether the heat pump must not run.

    ``ThermalParams.blocked`` is optional for the constructor and an array of the device
    after it: this is that array.
    """
    return np.asarray(unit.blocked, dtype=bool)


def random_heat(seed: int, unit: thm.ThermalParams, count: int = 1) -> np.ndarray:
    """Return heat plans that a planner could choose: ``(count, slots)``.

    Per slot one of: no heat, a share of the first operating point (time sharing), a heat
    between the first and the last point, exactly a point of the table. Barred slots get
    no heat.
    """
    rng = np.random.default_rng(seed)
    slots = unit.slots
    plans = np.zeros((count, slots))
    for plan in plans:
        for slot in range(slots):
            points = int(unit.operating_count[slot])
            if points == 0 or barred(unit)[slot]:
                continue
            table = unit.operating_heat_w[slot, :points]
            choice = rng.integers(0, 4)
            if choice == 1:
                plan[slot] = table[0] * rng.uniform(0.05, 1.0)
            elif choice == 2:
                plan[slot] = rng.uniform(table[0], table[-1])
            elif choice == 3:
                plan[slot] = table[rng.integers(0, points)]
    return plans
