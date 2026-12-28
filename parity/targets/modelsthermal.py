"""Golden cases of ``akkudoktoreos.devices.models.thermal``.

The devices are those of ``parity.targets.thermalscenarios``: two as a server builds them
(direct heating with hour slots; an air distribution with quarter hour slots, a shorter
first slot, defrost rates, a power limit and barred slots) and rough ones made by hand.

- ``thermal_params``: the constructor, with every message of its validation.
- One case per method and function with labelled calls that hit every branch.
- ``*_each`` cases: the function called once per element of arrays of random inputs.
"""

import dataclasses
import math
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.models import thermal as thm
from parity.case import Case
from parity.targets import thermalscenarios as ts

SEED = 20261216

SLOTS = 12
SWEEP = 160

NAN = math.nan
INF = math.inf


def devices() -> dict[str, thm.ThermalParams]:
    """Return the devices of the cases by name."""
    return {
        "direct": ts.built_thermal("direct", SLOTS, seed=SEED, slot_seconds=3600.0, mean_c=-2.0),
        "frost": ts.frost_thermal(
            SLOTS, seed=SEED + 1, slot_seconds=900.0, first_slot_fraction=0.4, mean_c=1.0
        ),
        "rough2": ts.rough_thermal(SEED + 2, SLOTS, 2),
        "rough3": ts.rough_thermal(SEED + 3, SLOTS, 3, limit_w=900.0),
    }


def thermal_params(arguments: dict[str, Any]) -> thm.ThermalParams:
    """Call the constructor ``ThermalParams(**arguments)``."""
    return thm.ThermalParams(**arguments)


def views(unit: thm.ThermalParams) -> dict[str, Any]:
    """Return what a device tells about itself.

    Returns:
        The properties ``states``, ``tiered``, ``slots`` and ``heat_limit_w``, the result of
        ``arrays()`` and the result of ``heat_range_w`` for each slot.
    """
    return {
        "states": unit.states,
        "tiered": unit.tiered,
        "slots": unit.slots,
        "heat_limit_w": unit.heat_limit_w,
        "arrays": unit.arrays(),
        "heat_range_w": [unit.heat_range_w(slot) for slot in range(unit.slots)],
    }


def base_electric_w_slot(
    op_heat: np.ndarray, op_electric: np.ndarray, op_count: np.ndarray, power: int, heat_w: float
) -> float:
    """Call ``thermal.base_electric_w`` with the slot ``2**power``.

    A golden value holds ints of 64 bits with a sign, so the slot is given by its power.
    Before, the function is called with slot 0 on tables of two dimensions: that compiles it
    for signed ints, as every use by the reference does. (A first call of a fresh process
    with a slot of 2**63 compiles it for unsigned ints instead, and returns a value.)
    """
    one = np.ones((1, 1))
    thm.base_electric_w(one, one, np.ones(1, dtype=np.int64), 0, 0.0)
    return float(thm.base_electric_w(op_heat, op_electric, op_count, 2**power, heat_w))


def _single() -> thm.ThermalParams:
    """Return a device of one slot, two states and one operating point of 1 W for 1 W."""
    return thm.ThermalParams(
        initial_temperature_c=np.zeros(2),
        dynamics_a=np.zeros((1, 2, 2)),
        dynamics_b=np.zeros((1, 2)),
        dynamics_e=np.zeros((1, 2)),
        outdoor_c=np.zeros(1),
        slot_hours=np.ones(1),
        comfort_min_c=np.zeros(1),
        comfort_max_c=np.ones(1),
        operating_heat_w=np.ones((1, 1)),
        operating_electric_w=np.ones((1, 1)),
        operating_count=np.ones(1, dtype=np.int64),
        capacity_wh_per_k=np.ones(2),
        reference_temperature_c=np.ones(2),
    )


def heat_range_w(unit: thm.ThermalParams, slot: int) -> Optional[tuple[float, float]]:
    """Call ``ThermalParams.heat_range_w``."""
    return unit.heat_range_w(slot)


def unsupported_heat(unit: thm.ThermalParams, heat_w: np.ndarray) -> np.ndarray:
    """Call ``ThermalParams.unsupported_heat``."""
    return unit.unsupported_heat(heat_w)


def _plain(seed: int, slots: int, points: int, **changes: Any) -> thm.ThermalParams:
    """Return a rough device whose slots all run and have every operating point.

    Args:
        seed: Seed of all numbers.
        slots: Number of slots of the horizon.
        points: Width of the operating table.
        **changes: Constructor arguments that replace those of the rough device.
    """
    arguments = ts.rough_thermal_arguments(seed, slots, 2, points=points, defrost=False)
    arguments["blocked"] = np.zeros(slots, dtype=bool)
    arguments["operating_count"] = np.full(slots, points)
    arguments.update(changes)
    return thm.ThermalParams(**arguments)


# Heat plans of no, one, two and three values: a device of two slots takes two.
_PLANS = (
    ("no value", np.zeros(0)),
    ("one value", np.array([500.0])),
    ("two values", np.array([500.0, NAN])),
    ("three values", np.array([500.0, 1e9, 0.0])),
)


def _length_cases() -> list[Case]:
    units = {
        "two slots": _plain(SEED + 80, 2, 3),
        "one slot": _plain(SEED + 81, 1, 3),
        "no operating column": _plain(SEED + 82, 2, 0),
    }
    ranges = Case(
        "models/thermal/heat_range_w",
        heat_range_w,
        "Slots in and behind the horizon (an IndexError of numpy) on devices of two slots, of "
        "one slot and without an operating column (every slot is barred).",
    )
    unsupported = Case(
        "models/thermal/unsupported_heat",
        unsupported_heat,
        "Heat plans of another length than the horizon: numpy repeats one value for every "
        "slot and the one slot of a device for every value, and raises a ValueError for other "
        "lengths. Without an operating column the table cannot be read: an IndexError.",
    )
    for name, unit in units.items():
        for slot in (0, 1, 2, 5):
            ranges.call(f"{name}: slot {slot}", unit, slot)
        for label, plan in _PLANS:
            unsupported.call(f"{name}: {label}", unit, plan)
    return [ranges, unsupported]


def defrost_at(
    unit: thm.ThermalParams, slot: int, heat_w: float
) -> Optional[tuple[float, float, float]]:
    """Call ``ThermalParams.defrost_at``."""
    return unit.defrost_at(slot, heat_w)


def defrost_at_each(unit: thm.ThermalParams, slot: np.ndarray, heat_w: np.ndarray) -> np.ndarray:
    """Call ``ThermalParams.defrost_at`` for each pair of slot and heat."""
    return np.array([unit.defrost_at(int(s), float(q)) for s, q in zip(slot, heat_w, strict=True)])


def unsupported_heat_each(unit: thm.ThermalParams, heat_w: np.ndarray) -> np.ndarray:
    """Call ``ThermalParams.unsupported_heat`` for each row of ``heat_w``."""
    return np.array([unit.unsupported_heat(plan) for plan in heat_w])


def clip_heat_plan_each(unit: thm.ThermalParams, heat_w: np.ndarray) -> np.ndarray:
    """Call ``thermal.clip_heat_plan`` for each row of ``heat_w``."""
    return np.array([thm.clip_heat_plan(unit, plan) for plan in heat_w])


def base_electric_w_each(
    op_heat: np.ndarray,
    op_electric: np.ndarray,
    op_count: np.ndarray,
    slot: np.ndarray,
    heat_w: np.ndarray,
) -> np.ndarray:
    """Call ``thermal.base_electric_w`` for each pair of slot and heat."""
    return np.array(
        [
            thm.base_electric_w(op_heat, op_electric, op_count, int(s), float(q))
            for s, q in zip(slot, heat_w, strict=True)
        ]
    )


def heat_share_each(data: tuple[Any, ...], slot: np.ndarray, heat_w: np.ndarray) -> np.ndarray:
    """Call ``thermal.heat_share`` for each pair of slot and heat."""
    return np.array(
        [thm.heat_share(data, int(s), float(q)) for s, q in zip(slot, heat_w, strict=True)]
    )


def thermal_electric_wh_each(
    data: tuple[Any, ...], slot: np.ndarray, heat_w: np.ndarray, previous_share: np.ndarray
) -> tuple[np.ndarray, np.ndarray]:
    """Call ``thermal.thermal_electric_wh`` for each triple; return energies and supports."""
    results = [
        thm.thermal_electric_wh(data, int(s), float(q), float(p))
        for s, q, p in zip(slot, heat_w, previous_share, strict=True)
    ]
    return np.array([r[0] for r in results]), np.array([bool(r[1]) for r in results])


def electric_within_limit_each(
    data: tuple[Any, ...], slot: np.ndarray, heat_w: np.ndarray, energy_wh: np.ndarray
) -> np.ndarray:
    """Call ``thermal.electric_within_limit`` for each triple."""
    return np.array(
        [
            bool(thm.electric_within_limit(data, int(s), float(q), float(e)))
            for s, q, e in zip(slot, heat_w, energy_wh, strict=True)
        ]
    )


def thermal_step_each(
    data: tuple[Any, ...],
    slot: np.ndarray,
    temperature: np.ndarray,
    heat_w: np.ndarray,
    previous_share: np.ndarray,
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Call ``thermal.thermal_step`` for each row; return temperatures, energies, supports."""
    out = np.zeros_like(temperature)
    energy = np.zeros(len(slot))
    supported = np.zeros(len(slot), dtype=bool)
    for row in range(len(slot)):
        energy[row], supported[row] = thm.thermal_step(
            data,
            int(slot[row]),
            temperature[row],
            float(heat_w[row]),
            float(previous_share[row]),
            out[row],
        )
    return out, energy, supported


def fit_electric_limit_each(
    unit: thm.ThermalParams,
    slot: np.ndarray,
    heat_w: np.ndarray,
    previous_share: np.ndarray,
    electric_budget_wh: np.ndarray,
) -> np.ndarray:
    """Call ``thermal.fit_electric_limit`` for each row of the arrays."""
    return np.array(
        [
            thm.fit_electric_limit(unit, int(s), float(q), float(p), electric_budget_wh=float(b))
            for s, q, p, b in zip(slot, heat_w, previous_share, electric_budget_wh, strict=True)
        ]
    )


def _arguments(unit: thm.ThermalParams) -> dict[str, Any]:
    """Return the constructor arguments that give a device again."""
    return {
        field.name: getattr(unit, field.name) for field in dataclasses.fields(unit) if field.init
    }


def _heats(rng: np.random.Generator, unit: thm.ThermalParams, count: int) -> tuple[Any, Any]:
    """Return ``count`` slots and heats around the operating table of each slot."""
    slot = rng.integers(0, unit.slots, count)
    top = unit.operating_heat_w[slot, np.maximum(unit.operating_count[slot] - 1, 0)]
    heat = rng.uniform(0.0, 1.0, count) * top * 1.08
    exact = rng.random(count) < 0.2
    point = rng.integers(0, unit.operating_heat_w.shape[1], count)
    heat[exact] = unit.operating_heat_w[slot[exact], point[exact]]
    heat[rng.random(count) < 0.05] = 0.0
    return slot, heat


def _params_case() -> Case:
    case = Case(
        "models/thermal/thermal_params",
        thermal_params,
        "The constructor: devices that are valid (their fields after the validation), and "
        "every message of the validation, alone and where two apply (the first wins). One "
        "valid device has no slot and operating tables of 2**60 - 1 columns, the widest "
        "numpy has.",
    )
    for name, unit in devices().items():
        case.call(f"again: {name}", _arguments(unit))
    base = ts.rough_thermal_arguments(SEED + 10, 4, 2, points=3)
    base["operating_count"] = np.array([3, 2, 0, 1])
    base["operating_heat_w"] = np.array(
        [[900.0, 1800.0, 2700.0], [0.0, 2000.0, 1000.0], [-3.0, 4.0, 5.0], [1500.0, -1.0, 0.0]]
    )
    required = {
        name: base[name]
        for name in (
            "initial_temperature_c",
            "dynamics_a",
            "dynamics_b",
            "dynamics_e",
            "outdoor_c",
            "slot_hours",
            "comfort_min_c",
            "comfort_max_c",
            "operating_heat_w",
            "operating_electric_w",
            "operating_count",
            "capacity_wh_per_k",
            "reference_temperature_c",
        )
    }
    base["expected_heat_w"] = 1234.567
    base["expected_slot_heat_w"] = np.array([1100.25, -3.5, NAN, 1300.125])
    case.call("valid: all arguments", base)
    case.call("valid: required arguments only, the defaults", required)
    three = ts.rough_thermal_arguments(SEED + 11, 3, 3, points=2, defrost=False)
    case.call("valid: three states, no defrost", three)
    empty = ts.rough_thermal_arguments(SEED + 12, 0, 2, points=2)
    empty["operating_count"] = np.zeros(0, dtype=np.int64)
    case.call("valid: no slots", empty)
    # Without a slot the operating tables have no element, and numpy takes any width whose
    # bytes fit 63 bits: 2**60 - 1 columns of floats. No array of the device is made by
    # that width.
    widest = dict(empty)
    widest["operating_heat_w"] = np.zeros((0, 2**60 - 1))
    widest["operating_electric_w"] = np.zeros((0, 2**60 - 1))
    widest.pop("defrost_rate_per_hour", None)
    widest.pop("defrost_electric_w", None)
    case.call("valid: no slots, operating tables of 2**60 - 1 columns", widest)

    def broken(label: str, **changes: Any) -> None:
        case.call(label, {**required, **changes})

    broken("states: 1", initial_temperature_c=np.array([20.0]))
    broken("states: 4", initial_temperature_c=np.array([20.0, 21.0, 22.0, 23.0]))
    broken("states: 0", initial_temperature_c=np.zeros(0))
    broken("shape: dynamics_a", dynamics_a=np.zeros((4, 2, 3)))
    broken("shape: dynamics_a of two dimensions", dynamics_a=np.zeros((4, 2)))
    broken("shape: dynamics_b", dynamics_b=np.zeros((4, 3)))
    broken("shape: dynamics_e", dynamics_e=np.zeros((3, 2)))
    broken("shape: slot_hours", slot_hours=np.ones(3))
    broken("shape: comfort_min_c", comfort_min_c=np.ones(5))
    broken("shape: comfort_max_c", comfort_max_c=np.ones(0))
    broken("shape: protection_min_c", protection_min_c=np.ones(1))
    broken("shape: fixed_power_w", fixed_power_w=np.ones(2))
    broken("shape: capacity_wh_per_k", capacity_wh_per_k=np.ones(3))
    broken("shape: reference_temperature_c", reference_temperature_c=np.ones(1))
    broken("shape: under_weight", under_weight=np.ones((4, 2)))
    broken(
        "shape: expected_slot_heat_w, after under_weight and before operating_heat_w",
        expected_slot_heat_w=np.ones(3),
        operating_heat_w=np.ones(4),
    )
    broken("shape: operating_heat_w of one dimension", operating_heat_w=np.ones(4))
    broken("shape: operating_heat_w of three dimensions", operating_heat_w=np.ones((4, 3, 1)))
    broken("shape: operating_heat_w of other slots", operating_heat_w=np.ones((3, 3)))
    broken("shape: operating_electric_w", operating_electric_w=np.ones((4, 2)))
    broken("shape: defrost_rate_per_hour", defrost_rate_per_hour=np.ones((4, 2)))
    broken("shape: defrost_electric_w", defrost_electric_w=np.ones((4, 4)))
    broken("count: other slots", operating_count=np.array([1, 1, 1]))
    broken("count: negative", operating_count=np.array([1, -1, 1, 1]))
    broken("count: above the points", operating_count=np.array([1, 1, 4, 1]))
    broken("blocked: other slots", blocked=np.array([True, False, True]))
    broken("points: descend", operating_count=np.array([3, 3, 0, 1]))
    broken("points: negative", operating_count=np.array([3, 2, 1, 1]))
    broken("points: descend and negative", operating_count=np.array([3, 2, 0, 2]))
    nan_heat = base["operating_heat_w"].copy()
    nan_heat[0, 1] = NAN
    broken("valid: a heat that is NaN", operating_heat_w=nan_heat)
    broken("capacity: 0", capacity_wh_per_k=np.array([500.0, 0.0]))
    broken("capacity: negative", capacity_wh_per_k=np.array([-500.0, 100.0]))
    broken("valid: a capacity that is NaN", capacity_wh_per_k=np.array([NAN, 100.0]))
    broken("limit: negative", max_electric_power_w=-1.0)
    broken("limit: NaN", max_electric_power_w=NAN)
    broken("valid: a limit of -0.0", max_electric_power_w=-0.0)
    broken("valid: a limit of 0", max_electric_power_w=0.0)
    broken("hours: 0", slot_hours=np.array([1.0, 0.0, 1.0, 1.0]))
    broken("hours: negative", slot_hours=np.array([1.0, 1.0, 1.0, -0.25]))
    broken("valid: hours that are NaN", slot_hours=np.array([1.0, NAN, 1.0, 1.0]))
    broken(
        "order: dynamics_b before slot_hours", dynamics_b=np.zeros((4, 3)), slot_hours=np.ones(3)
    )
    broken(
        "order: under_weight before operating_heat_w",
        under_weight=np.ones((4, 4)),
        operating_heat_w=np.ones(4),
    )
    broken(
        "order: count before blocked",
        operating_count=np.array([1, 1, 4, 1]),
        blocked=np.array([True]),
    )
    broken(
        "order: blocked before the points",
        operating_count=np.array([3, 3, 0, 1]),
        blocked=np.array([True]),
    )
    broken(
        "order: capacity before limit before hours",
        capacity_wh_per_k=np.array([0.0, 1.0]),
        max_electric_power_w=-1.0,
        slot_hours=np.zeros(4),
    )
    broken("order: limit before hours", max_electric_power_w=-1.0, slot_hours=np.zeros(4))
    return case


def _method_cases(rng: np.random.Generator) -> list[Case]:
    units = devices()
    flat = thm.ThermalParams(
        **{**ts.rough_thermal_arguments(SEED + 20, 5, 2), "under_weight": np.ones((5, 3))}
    )
    flat.arrays()
    view_case = Case(
        "models/thermal/views",
        views,
        "Per device: the properties states, tiered, slots and heat_limit_w, arrays() and "
        "heat_range_w of every slot (None where the heat pump must not run).",
    )
    for name, unit in {**units, "flat": flat}.items():
        view_case.call(name, unit)

    unsupported = Case(
        "models/thermal/unsupported_heat_each",
        unsupported_heat_each,
        "Per device four heat plans: the top of the table of each slot, the top plus the "
        "tolerance, the next double above that, and random heat from 0 to above the table "
        f"with a NaN, an inf, a -inf and a negative heat. Seed {SEED}.",
    )
    for name, unit in units.items():
        top = unit.operating_heat_w[
            np.arange(unit.slots), np.maximum(unit.operating_count - 1, 0)
        ] * (unit.operating_count > 0)
        plan = top * rng.uniform(0.0, 1.3, unit.slots)
        plan[rng.choice(unit.slots, 4, replace=False)] = [NAN, INF, -INF, -1.0]
        at_tolerance = top + thm.RUN_TOLERANCE_W
        unsupported.call(
            name, unit, np.array([top, at_tolerance, np.nextafter(at_tolerance, INF), plan])
        )
    return [view_case, unsupported]


def _defrost_cases(rng: np.random.Generator) -> list[Case]:
    units = devices()
    case = Case(
        "models/thermal/defrost_at",
        defrost_at,
        "Expected defrosts: a device without rates, slots without points and barred slots, "
        "no heat, time sharing below the first point, interpolation above it, a negative "
        "rate that makes math.exp overflow, slots behind the horizon (an IndexError of numpy, "
        "None without rates) and a first operating point whose heat is NaN: between the "
        "points the formula of np.interp gives NaN, which numpy replaces by the value of the "
        "points only where both have the same value (rates 1 and 1 give 1, rates 2 and 1 "
        "give NaN); at and behind the last point the result is its value.",
    )
    case.call("no rates", units["direct"], 0, 2000.0)
    grids: dict[str, tuple[list[int], list[float]]] = {}
    for name in ("frost", "rough2", "rough3"):
        unit = units[name]
        grids[name] = ([], [])
        seen: set[str] = set()
        for slot in range(unit.slots):
            count = int(unit.operating_count[slot])
            table = unit.operating_heat_w[slot, : max(count, 1)]
            kind = "no points" if count == 0 else "barred" if ts.barred(unit)[slot] else "runs"
            for label, heat in (
                ("no heat", 0.0),
                ("at the tolerance", thm.RUN_TOLERANCE_W),
                ("half the first point", 0.5 * float(table[0])),
                ("the first point", float(table[0])),
                ("between", 0.5 * float(table[0] + table[-1])),
                ("the last point", float(table[-1])),
                ("above the table", 1.5 * float(table[-1]) + 10.0),
                ("NaN", NAN),
                ("inf", INF),
            ):
                grids[name][0].append(slot)
                grids[name][1].append(heat)
                if name == "rough2" and kind not in seen:
                    case.call(f"slot {slot} ({kind}): {label}", unit, slot, heat)
            seen.add(kind)
    arguments = ts.rough_thermal_arguments(SEED + 30, 3, 2, points=3)
    arguments["operating_count"] = np.array([3, 3, 3])
    arguments["blocked"] = np.zeros(3, dtype=bool)
    arguments["slot_hours"] = np.array([1.0, 1.0, 1e-3])
    arguments["defrost_rate_per_hour"] = np.array(
        [[-1e6, -1e6, -1e6], [-700.0, -709.0, -710.0], [-1e6, 0.0, NAN]]
    )
    overflow = thm.ThermalParams(**arguments)
    overflow.arrays()
    top = overflow.operating_heat_w[:, 2]
    case.call("negative rate: exp overflows", overflow, 0, float(top[0]))
    case.call("negative rate: exp overflows in time sharing", overflow, 0, 1.0)
    case.call(
        "negative rate: exp stays finite", overflow, 1, float(overflow.operating_heat_w[1, 0])
    )
    case.call("negative rate: exp just overflows", overflow, 1, float(top[1]))
    case.call("negative rate: short slot", overflow, 2, float(overflow.operating_heat_w[2, 0]))
    case.call("rate that is NaN", overflow, 2, float(top[2]))
    case.call("a slot behind the horizon", overflow, 3, 1.0)
    case.call("a slot far behind the horizon, no heat", overflow, 7, 0.0)
    case.call("a slot behind the horizon, no rates", units["direct"], units["direct"].slots, 1.0)
    points = np.array([[NAN, 1.0]])
    ones = np.ones((1, 2))
    first_nan = _plain(
        SEED + 83,
        1,
        2,
        operating_heat_w=points,
        operating_electric_w=ones,
        defrost_rate_per_hour=ones,
        defrost_electric_w=ones,
    )
    for heat in (0.5, 1.0, 2.0):
        case.call(f"a first point that is NaN: heat {heat}", first_nan, 0, heat)
    falling = np.array([[2.0, 1.0]])
    first_nan_falling = _plain(
        SEED + 83,
        1,
        2,
        operating_heat_w=points,
        operating_electric_w=ones,
        defrost_rate_per_hour=falling,
        defrost_electric_w=falling,
    )
    for heat in (0.5, 1.0, 2.0):
        case.call(
            f"a first point that is NaN, values 2 and 1: heat {heat}", first_nan_falling, 0, heat
        )

    each = Case(
        "models/thermal/defrost_at_each",
        defrost_at_each,
        f"Per device with rates: {SWEEP} random slots and heats, then every slot with no "
        "heat, the tolerance, half the first point, the first point, between, the last point, "
        f"above the table, NaN and inf. Seed {SEED}.",
    )
    for name in ("frost", "rough2", "rough3"):
        slot, heat = _heats(rng, units[name], SWEEP)
        each.call(
            name,
            units[name],
            np.concatenate([slot, np.array(grids[name][0])]),
            np.concatenate([heat, np.array(grids[name][1])]),
        )
    return [case, each]


def _electric_cases(rng: np.random.Generator) -> list[Case]:
    units = devices()
    heat = np.array(
        [
            [1000.0, 2000.0, 2000.0, 3500.0],
            [0.0, 0.0, 800.0, 800.0],
            [500.0, 500.0, 500.0, 500.0],
            [1200.0, 2400.0, 3000.0, NAN],
            [700.0, 900.0, 1100.0, 1300.0],
        ]
    )
    electric = np.array(
        [
            [310.0, 655.5, 700.25, 1333.3],
            [11.0, 22.0, 290.7, 301.0],
            [150.0, 151.0, 152.0, 153.0],
            [400.1, 800.2, 1000.3, 1400.4],
            [200.0, 270.0, 345.0, 425.0],
        ]
    )
    count = np.array([4, 3, 0, 4, -1], dtype=np.int64)
    base = Case(
        "models/thermal/base_electric_w",
        thm.base_electric_w,
        "Every branch on a table made by hand: no heat, no points, above the table, the "
        "chord below the first point, the points, between points, points of the same heat, a "
        "first point of 0 W, a last point that is NaN (the loop ends without a hit), a heat "
        "that is NaN, a count of -1 (compiled code counts the index from the end) and a "
        "count of -2**63: count - 1 does not fit 64 bits, and compiled code still counts it "
        "from the end (it decides that by the count, not by the wrapped difference), so the "
        "last point is the last column of the row.",
    )
    tolerance = thm.RUN_TOLERANCE_W
    for label, slot, value in (
        ("no heat", 0, 0.0),
        ("negative heat", 0, -5.0),
        ("-inf", 0, -INF),
        ("at the tolerance", 0, tolerance),
        ("above the tolerance: chord", 0, np.nextafter(tolerance, 1.0)),
        ("chord", 0, 333.3),
        ("below the first point", 0, np.nextafter(1000.0, 0.0)),
        ("the first point", 0, 1000.0),
        ("between the first points", 0, 1234.5),
        ("the point of the same heat", 0, 2000.0),
        ("behind the points of the same heat", 0, 2000.5),
        ("between the last points", 0, 3141.59),
        ("below the last point", 0, np.nextafter(3500.0, 0.0)),
        ("the last point", 0, 3500.0),
        ("above the last point, within the tolerance", 0, 3500.0 + 0.5 * tolerance),
        ("at the tolerance above the last point", 0, 3500.0 + tolerance),
        ("above the tolerance above the last point", 0, 3500.0 + 3.0 * tolerance),
        ("inf", 0, INF),
        ("NaN", 0, NAN),
        ("first point 0: small heat", 1, 0.001),
        ("first point 0: between", 1, 321.0),
        ("first point 0: the last point", 1, 800.0),
        ("first point 0: above", 1, 800.1),
        ("no points: heat", 2, 100.0),
        ("no points: no heat", 2, 0.0),
        ("last point NaN: chord", 3, 600.0),
        ("last point NaN: between", 3, 2000.0),
        ("last point NaN: above the others", 3, 5000.0),
        ("last point NaN: NaN", 3, NAN),
        ("count -1: below the point before the last", 4, 1000.0),
        ("count -1: at it", 4, 1100.0),
        ("count -1: within the tolerance above it", 4, 1100.0 + 0.5 * tolerance),
        ("count -1: above it", 4, 1200.0),
        ("count -1: chord", 4, 350.0),
    ):
        base.call(label, heat, electric, count, slot, float(value))
    lowest = np.iinfo(np.int64).min
    for width in (1, 2, 3):
        table = np.arange(1.0, 1.0 + 2 * width).reshape(2, width)
        counts = np.array([1, lowest], dtype=np.int64)
        for label, value in (
            ("below the first point", width + 0.5),
            ("the first point", width + 1.0),
            ("between the first and the last point", 1.5 * width + 0.75),
            ("the last point", 2.0 * width),
            ("above the last point", 2.0 * width + 1.0),
        ):
            if width == 1 and label.startswith("between"):
                continue  # one point: nothing lies between the first and the last
            base.call(
                f"count -2**63, {width} columns: {label} of the row",
                table, 10.0 * table, counts, 1, value,
            )  # fmt: skip
    one = np.ones((1, 1))
    base.call("count -2**63, one row", one, one.copy(), np.array([lowest], dtype=np.int64), 0, 1.0)

    base_each = Case(
        "models/thermal/base_electric_w_each",
        base_electric_w_each,
        f"{SWEEP} random slots and heats on the table of each device. Seed {SEED}.",
    )
    share = Case(
        "models/thermal/heat_share",
        thm.heat_share,
        "Run time: no heat, the tolerance, below, at and above the first point, a slot "
        "without points, a first point of 0 W, NaN. Then arrays of another number of "
        "dimensions: only the operating heat is indexed, with another one the compilation "
        "fails (TypingError).",
    )
    share_each = Case(
        "models/thermal/heat_share_each",
        heat_share_each,
        f"{SWEEP} random slots and heats per device. Seed {SEED}.",
    )
    energy = Case(
        "models/thermal/thermal_electric_wh",
        thm.thermal_electric_wh,
        "Electric energy of a slot: no heat, time sharing, between points, above the table "
        "(not supported), each with the heat pump off, half and fully running before. Then "
        "arrays of another number of dimensions: the operating heat and electricity are "
        "indexed (TypingError), the dynamics are not.",
    )
    energy_each = Case(
        "models/thermal/thermal_electric_wh_each",
        thermal_electric_wh_each,
        f"{SWEEP} random slots, heats and run shares before per device. Seed {SEED}.",
    )
    within = Case(
        "models/thermal/electric_within_limit",
        thm.electric_within_limit,
        "The power limit: no heat is not checked, energies below, at and above the limit "
        "times the hours of the slot, at the tolerance and next to it, NaN. Then arrays of "
        "another number of dimensions: none of them is indexed, the result is the same.",
    )
    within_each = Case(
        "models/thermal/electric_within_limit_each",
        electric_within_limit_each,
        f"{SWEEP} random slots, heats and energies around the limit per device. Seed {SEED}.",
    )
    for name, unit in units.items():
        data = unit.arrays()
        slot, heats = _heats(rng, unit, SWEEP)
        base_each.call(
            name,
            unit.operating_heat_w,
            unit.operating_electric_w,
            unit.operating_count,
            slot,
            heats,
        )
        share_each.call(name, data, slot, heats)
        previous = rng.uniform(0.0, 1.0, SWEEP)
        previous[rng.random(SWEEP) < 0.3] = 0.0
        previous[rng.random(SWEEP) < 0.3] = 1.0
        energies, _ = energy_each.call(name, data, slot, heats, previous)
        limit = unit.max_electric_power_w if math.isfinite(unit.max_electric_power_w) else 1500.0
        around = limit * unit.slot_hours[slot] * rng.uniform(0.6, 1.4, SWEEP)
        chosen = np.where(rng.random(SWEEP) < 0.5, energies, around)
        within_each.call(name, data, slot, heats, chosen)

        if name not in ("frost", "rough3"):
            continue
        runs = [s for s in range(unit.slots) if unit.operating_count[s] > 0]
        none = [s for s in range(unit.slots) if unit.operating_count[s] == 0]
        first = float(unit.operating_heat_w[runs[1], 0])
        last = float(unit.operating_heat_w[runs[1], unit.operating_count[runs[1]] - 1])
        samples: list[tuple[str, int, float]] = [
            ("no heat", runs[1], 0.0),
            ("at the tolerance", runs[1], thm.RUN_TOLERANCE_W),
            ("half the first point", runs[1], 0.5 * first),
            ("the first point", runs[1], first),
            ("between", runs[1], 0.5 * (first + last)),
            ("the last point", runs[1], last),
            ("above the table", runs[1], last + 1.0),
            ("NaN", runs[1], NAN),
        ]
        if none:
            samples.append(("no points", none[0], 1000.0))
        for label, s, q in samples:
            share.call(f"{name}: {label}", data, s, q)
            for before in (0.0, 0.5, 1.0):
                energy.call(f"{name}: {label}, before {before}", data, s, q, before)
        hours = float(unit.slot_hours[runs[1]])
        edge = (limit + thm.ELECTRIC_LIMIT_TOLERANCE_W) * hours
        for label, q, e in (
            ("no heat, above the limit", 0.0, 2.0 * edge),
            ("below the limit", first, 0.5 * edge),
            ("at the limit", first, limit * hours),
            ("at the tolerance", first, edge),
            ("above the tolerance", first, np.nextafter(edge, INF)),
            ("NaN energy", first, NAN),
            ("NaN heat", NAN, 0.5 * edge),
        ):
            within.call(f"{name}: {label}", data, runs[1], float(q), float(e))
    free = units["direct"].arrays()
    within.call("no limit", free, 1, 2000.0, 1e300)
    within.call("no limit, infinite energy", free, 1, 2000.0, INF)
    within.call("no limit, NaN", free, 1, 2000.0, NAN)
    zero = ts.rough_thermal_arguments(SEED + 40, 2, 2, points=2)
    zero["operating_count"] = np.array([2, 2])
    zero["operating_heat_w"] = np.array([[0.0, 1500.0], [1e-6, 1500.0]])
    zero_unit = thm.ThermalParams(**zero)
    for slot_index, text in ((0, "0 W"), (1, "below the tolerance")):
        for q in (5e-6, 2e-5, 1.0, 1500.0):
            share.call(f"first point {text}: heat {q}", zero_unit.arrays(), slot_index, q)
            energy.call(f"first point {text}: heat {q}", zero_unit.arrays(), slot_index, q, 0.25)
    # Arrays of another number of dimensions. numba compiles a function for the types of
    # its arguments, and the compilation fails only for an array that the function or one
    # it calls indexes: the three functions never read the dynamics, heat_share reads the
    # operating heat, thermal_electric_wh also the operating electricity, and
    # electric_within_limit neither.
    single = _single().arrays()
    vector = np.ones(1)
    cube = np.ones((1, 1, 1))
    for label, position, replacement in (
        ("the dynamics matrix a as a vector", 0, vector),
        ("the dynamics b as a vector", 1, vector),
        ("the dynamics e of three dimensions", 2, cube),
        ("the operating heat as a vector", 5, vector),
        ("the operating heat of three dimensions", 5, cube),
        ("the operating electricity as a vector", 6, vector),
        ("the operating electricity of three dimensions", 6, cube),
    ):
        changed = (*single[:position], replacement, *single[position + 1 :])
        share.call(f"one point: {label}", changed, 0, 0.5)
        energy.call(f"one point: {label}", changed, 0, 0.5, 0.0)
        within.call(f"one point: {label}", changed, 0, 0.5, 0.5)

    big = Case(
        "models/thermal/base_electric_w_slot",
        base_electric_w_slot,
        "A slot of 2**63 after the function was compiled for signed ints: the int does not "
        "fit, OverflowError. With a table of another number of dimensions numba compiles "
        "the function again and fails at that, before it converts the int: TypingError.",
    )
    one = np.ones((1, 1))
    ones = np.ones(1, dtype=np.int64)
    big.call("tables of two dimensions", one, one.copy(), ones, 63, 0.0)
    big.call("an operating heat of three dimensions", cube, one, ones, 63, 0.0)
    big.call("an operating electricity as a vector", one, vector, ones, 63, 0.0)
    return [base, base_each, share, share_each, energy, energy_each, within, within_each, big]


def _run_cases(rng: np.random.Generator) -> list[Case]:
    units = devices()
    step = Case(
        "models/thermal/thermal_step",
        thm.thermal_step,
        "One slot of each device: no heat, time sharing, a point of the table and heat above "
        "the table (the temperatures follow it all the same). A dynamics matrix of another "
        "number of dimensions fails the compilation (TypingError).",
    )
    step_each = Case(
        "models/thermal/thermal_step_each",
        thermal_step_each,
        f"{SWEEP // 2} random slots, temperatures, heats and run shares before per device. "
        f"Seed {SEED}.",
    )
    run = Case(
        "models/thermal/run_thermal",
        thm.run_thermal,
        "Whole heat plans a planner could choose, from slot 0 and from later slots, with the "
        "heat pump off and running before; plans with heat above the table in one and in two "
        "slots (the status is the first of them, counted from 1), a start behind the horizon. "
        "Temperatures of three dimensions and a dynamics matrix as a vector fail the "
        "compilation (TypingError), and nothing is written.",
    )
    comfort = Case(
        "models/thermal/comfort_hours",
        thm.comfort_hours,
        "Violations of the bands along the temperatures of run_thermal and along "
        "temperatures moved below, into and above the bands, from slot 0 and from later slots; "
        "at the edges of the tiers, at the bounds, with temperatures of many magnitudes, and "
        "with rooms and bands on both sides of 16 degrees (the order in which the tiers are "
        "taken off the shortfall shows there).",
    )
    for name, unit in units.items():
        data = unit.arrays()
        states = unit.states
        slots = unit.slots
        runs = [s for s in range(slots) if unit.operating_count[s] > 0]
        slot = runs[2]
        table = unit.operating_heat_w[slot, : unit.operating_count[slot]]
        start = unit.initial_temperature_c
        for label, q in (
            ("no heat", 0.0),
            ("time sharing", 0.4 * float(table[0])),
            ("the last point", float(table[-1])),
            ("above the table", float(table[-1]) + 500.0),
        ):
            step.call(f"{name}: {label}", data, slot, start, q, 0.5, np.zeros(states))
        count = SWEEP // 2
        each_slot, each_heat = _heats(rng, unit, count)
        step_each.call(
            name,
            data,
            each_slot,
            rng.uniform(12.0, 28.0, (count, states)),
            each_heat,
            rng.uniform(0.0, 1.0, count),
        )

        plans = ts.random_heat(SEED + 50, unit, 4)
        calls: list[tuple[str, int, float, np.ndarray]] = [
            ("plan 0 from slot 0, off before", 0, 0.0, plans[0]),
            ("plan 1 from slot 0, running before", 0, 1.0, plans[1]),
            ("plan 2 from slot 5, half running before", 5, 0.5, plans[2]),
            ("plan 3 from the last slot", slots - 1, 0.0, plans[3]),
            ("plan 3 from behind the horizon", slots, 1.0, plans[3]),
            ("no heat", 0, 1.0, np.zeros(slots)),
        ]
        above = plans[0].copy()
        above[runs[1]] = unit.operating_heat_w[runs[1], unit.operating_count[runs[1]] - 1] * 1.5
        calls.append(("heat above the table in one slot", 0, 0.0, above))
        twice = above.copy()
        twice[runs[-1]] = INF
        twice[runs[0]] = NAN
        calls.append(("heat above the table in two slots, a NaN", 0, 0.0, twice))
        calls.append(("heat above the table before the start", runs[1] + 1, 0.0, twice))
        for label, first_slot, before, plan in calls:
            temperatures = np.zeros((slots - first_slot + 1, states))
            run.call(
                f"{name}: {label}",
                data,
                first_slot,
                rng.uniform(17.0, 24.0, states),
                before,
                plan,
                temperatures,
                np.zeros(slots - first_slot),
                np.zeros(slots - first_slot),
            )
            if "above" in label or "behind" in label:
                continue
            moves = [("as simulated", 0.0)]
            if label.startswith("plan 0"):
                moves += [("colder", -3.0), ("much colder", -9.0), ("warmer", 4.0)]
            for move, shift in moves:
                moved = (
                    temperatures
                    + shift
                    + rng.uniform(-0.6, 0.6, temperatures.shape) * (shift != 0.0)
                )
                comfort.call(
                    f"{name}: {label}, {move}",
                    moved,
                    first_slot,
                    unit.comfort_min_c,
                    unit.comfort_max_c,
                    unit.protection_min_c,
                    unit.slot_hours,
                    unit.under_weight,
                    np.zeros(3),
                )
    # thermal_step and run_thermal index every array: each needs its dimensions.
    single = _single().arrays()
    flat = (np.ones(1), *single[1:])
    step.call("one point: the dynamics matrix a as a vector", flat, 0, np.zeros(2), 0.5, 0.0, np.zeros(2))  # fmt: skip
    run.call(
        "one point: temperatures of three dimensions",
        single, 0, np.zeros(2), 0.0, np.zeros(1), np.full((2, 2, 2), -1.0), np.zeros(1), np.zeros(1),
    )  # fmt: skip
    run.call(
        "one point: the dynamics matrix a as a vector",
        flat, 0, np.zeros(2), 0.0, np.zeros(1), np.full((2, 2), -1.0), np.zeros(1), np.zeros(1),
    )  # fmt: skip
    unit = units["rough2"]
    comfort.call(
        "one row of temperatures: nothing counts",
        np.full((1, 2), -50.0),
        3,
        unit.comfort_min_c,
        unit.comfort_max_c,
        unit.protection_min_c,
        unit.slot_hours,
        unit.under_weight,
        np.full(3, 7.0),
    )
    edges = np.full((unit.slots + 1, 2), 20.0)
    edges[1:, 0] = unit.comfort_min_c - np.resize([0.0, 0.25, 0.5, 0.75, 1.5, 1.75], unit.slots)
    comfort.call(
        "at the edges of the tiers",
        edges,
        0,
        unit.comfort_min_c,
        unit.comfort_max_c,
        unit.protection_min_c,
        unit.slot_hours,
        unit.under_weight,
        np.zeros(3),
    )
    bounds = np.full((unit.slots + 1, 2), 20.0)
    bounds[1:, 0] = np.where(np.arange(unit.slots) % 2 == 0, unit.comfort_min_c, unit.comfort_max_c)
    bounds[-1, 0] = NAN
    comfort.call(
        "at the bounds, a NaN at the end",
        bounds,
        0,
        unit.comfort_min_c,
        unit.comfort_max_c,
        unit.protection_min_c,
        unit.slot_hours,
        unit.under_weight,
        np.zeros(3),
    )
    # Temperatures near a band subtract without rounding, whatever the order; these do not.
    wide = np.exp(rng.uniform(math.log(1e-4), math.log(1e4), (unit.slots + 1, 2)))
    wide *= rng.choice([-1.0, 1.0, 1.0], wide.shape)
    comfort.call(
        "temperatures of many magnitudes",
        wide,
        0,
        unit.comfort_min_c,
        unit.comfort_max_c,
        unit.protection_min_c,
        unit.slot_hours,
        unit.under_weight,
        np.zeros(3),
    )
    # A room just below 16 degrees plus the first tier rounds, the band less the room does
    # not: the tiers are taken off the shortfall one after the other. The sum over the slots
    # hides one unit in the last place of a tier, so the second tier weighs much more here.
    below = np.full((unit.slots + 1, 2), 20.0)
    below[1:, 0] = rng.uniform(15.5, 16.0, unit.slots)
    comfort.call(
        "rooms just below 16 degrees, bands just above, a heavy second tier",
        below,
        0,
        rng.uniform(16.0, 17.5, unit.slots),
        unit.comfort_max_c,
        unit.protection_min_c,
        unit.slot_hours,
        unit.under_weight * np.array([1.0, 64.0, 1.0 / 64.0]),
        np.zeros(3),
    )
    return [step, step_each, run, comfort]


def _limit_cases(rng: np.random.Generator) -> list[Case]:
    units = devices()
    units["tight"] = ts.rough_thermal(SEED + 60, SLOTS, 2, limit_w=250.0, defrost=False)
    units["none"] = ts.rough_thermal(SEED + 61, SLOTS, 3, limit_w=0.0, defrost=False)
    fit = Case(
        "models/thermal/fit_electric_limit",
        thm.fit_electric_limit,
        "The largest heat within the power limit and within an energy budget, on a device "
        "with a tight limit: heat that fits as it is, heat cut by the limit and by the budget, "
        "no heat, heat above the table and a NaN.",
    )
    fit_each = Case(
        "models/thermal/fit_electric_limit_each",
        fit_electric_limit_each,
        f"Per device {SWEEP // 4} random slots, heats, run shares before and budgets, then "
        f"the rows of the case fit_electric_limit on a slot of that device. Seed {SEED}.",
    )
    clip = Case(
        "models/thermal/clip_heat_plan",
        thm.clip_heat_plan,
        "Two heat plans cut back to a device with a tight limit. Then plans of another "
        "length than the horizon: numpy repeats one value for every slot, raises a ValueError "
        "for other lengths, and on a device of one slot only the first value is fitted (no "
        "value: an IndexError). Without an operating column the limit of every slot is 0 and "
        "the table is not read.",
    )
    clip_each = Case(
        "models/thermal/clip_heat_plan_each",
        clip_heat_plan_each,
        "Per device six heat plans: two a planner could choose, one from below 0 to above "
        "the table, the same with a NaN and an inf, the highest heat in every slot, and heat "
        f"around the tolerance. Seed {SEED}.",
    )
    for name, unit in units.items():
        barred = ts.barred(unit)
        runs = [s for s in range(unit.slots) if unit.operating_count[s] > 0 and not barred[s]]
        slot = runs[1]
        first = float(unit.operating_heat_w[slot, 0])
        last = float(unit.operating_heat_w[slot, unit.operating_count[slot] - 1])
        hours = float(unit.slot_hours[slot])
        full, _ = thm.thermal_electric_wh(unit.arrays(), slot, last, 0.0)
        special = (
            ("the last point, off before", last, 0.0, INF),
            ("the last point, running before", last, 1.0, INF),
            ("the first point, off before", first, 0.0, INF),
            ("time sharing, off before", 0.3 * first, 0.0, INF),
            ("no heat", 0.0, 0.0, INF),
            ("below the tolerance", 5e-6, 0.0, 0.0),
            ("above the table", last * 1.2 + 1.0, 0.0, INF),
            ("NaN", NAN, 0.0, INF),
            ("the last point, 60 percent of its energy", last, 0.0, 0.6 * float(full)),
            ("the last point, a budget of 0", last, 1.0, 0.0),
            ("the last point, a negative budget", last, 1.0, -1.0),
            ("the last point, a budget that is NaN", last, 1.0, NAN),
            ("the first point, the budget of an hour at 100 W", first, 0.5, 100.0 * hours),
        )
        if name == "tight":
            for label, q, before, budget in special:
                fit.call(label, unit, slot, float(q), before, electric_budget_wh=budget)
        count = SWEEP // 4
        each_slot, each_heat = _heats(rng, unit, count)
        budgets = rng.uniform(0.0, 1.2, count) * float(full)
        budgets[rng.random(count) < 0.5] = INF
        fit_each.call(
            name,
            unit,
            np.concatenate([each_slot, np.full(len(special), slot)]),
            np.concatenate([each_heat, np.array([float(row[1]) for row in special])]),
            np.concatenate([rng.uniform(0.0, 1.0, count), np.array([row[2] for row in special])]),
            np.concatenate([budgets, np.array([row[3] for row in special])]),
        )

        plans = ts.random_heat(SEED + 70, unit, 2)
        wide = unit.heat_limit_w * rng.uniform(-0.3, 1.5, unit.slots) + rng.uniform(
            -50.0, 50.0, unit.slots
        )
        with_nan = wide.copy()
        with_nan[runs[0]] = NAN
        with_nan[runs[-1]] = INF
        around = np.resize([5e-6, 1e-5, 2e-5], unit.slots)
        clip_each.call(
            name, unit, np.array([plans[0], plans[1], wide, with_nan, unit.heat_limit_w, around])
        )
        if name == "tight":
            clip.call("a plan a planner could choose", unit, plans[0])
            clip.call("from below 0 to above the table, a NaN and an inf", unit, with_nan)
    for name, unit in (
        ("two slots", _plain(SEED + 80, 2, 3)),
        ("one slot", _plain(SEED + 81, 1, 3)),
        ("no operating column", _plain(SEED + 82, 2, 0)),
    ):
        for label, plan in _PLANS:
            clip.call(f"{name}: {label}", unit, plan)
    return [fit, fit_each, clip, clip_each]


def record() -> list[Case]:
    """Record the cases of ``devices/models/thermal.py``."""
    rng = np.random.default_rng(SEED)
    return [
        _params_case(),
        *_method_cases(rng),
        *_length_cases(),
        *_defrost_cases(rng),
        *_electric_cases(rng),
        *_run_cases(rng),
        *_limit_cases(rng),
    ]
