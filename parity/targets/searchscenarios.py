"""Problems, objectives, settings and plans for the golden cases of the search.

Not a target: the search targets build their inputs here.

Problems are named like those of ``objectivescenarios`` (``house``, ``many+tail``, ...), and
``<problem>~<variant>`` is that problem with the fields ``VARIANTS`` changes (the case
``search/basics/variant`` records those fields), for what the scenarios of the kernel do not
have: a held full charge, an inverter that cannot charge from the grid, a discharge curve of
the inverter with a single battery, charge power steps behind a grid import limit, a thermal
device whose fixed power lies just above its electric power limit in one slot (the heat plan
is infeasible), a thermal device that may never run, a thermal device whose first two operating
heats are finite but sum to infinity, a thermal device whose operating table starts at 0 W in
every other slot (no minimum modulation), a vehicle that is never plugged in, and a feed-in limit
that cuts PV off (``~curtail``: with one battery, with a held full charge, with a battery that
starts above its operating ceiling, and with several batteries);
``<problem>~long`` repeats the forecasts and every per-slot value of the devices of a problem
(the larger searches: ``many`` and ``rough`` four times, ``quarter`` twice).

Objectives are ``(problem, objective settings)`` with the settings of ``objectivescenarios``
(the case ``search/basics/objective_settings`` records them for the problem a variant is made
from), and ``deadline``: the ``targets`` of a problem without the value steps of its vehicles
(a vehicle target with a deadline and nothing else). Search settings are named in ``SETTINGS`` (case ``search/basics/settings``).
"""

from dataclasses import fields, is_dataclass, replace
from typing import Any, Callable, Optional

import numpy as np

from akkudoktoreos.devices.models.inverter import InverterParams
from akkudoktoreos.devices.models.storage import StorageParams
from akkudoktoreos.optimization.kernel import GridConnection, Plan, PlanningProblem
from akkudoktoreos.optimization.objective import Objective, ObjectiveSettings, VehicleTarget
from akkudoktoreos.optimization.search.checks import repair_plan
from akkudoktoreos.optimization.search.settings import SearchSettings
from parity.targets import objectivescenarios as osc

SEED = 20261212


def base(name: str) -> str:
    """Return the problem of ``objectivescenarios`` a problem is made from."""
    return name.split("~")[0]


def _battery(problem: PlanningProblem, index: int, **changes: Any) -> tuple[StorageParams, ...]:
    batteries = list(problem.batteries)
    batteries[index] = replace(batteries[index], **changes)
    return tuple(batteries)


def _inverter(problem: PlanningProblem, index: int, **changes: Any) -> tuple[InverterParams, ...]:
    inverters = list(problem.inverters)
    inverters[index] = replace(inverters[index], **changes)
    return tuple(inverters)


def _vehicle(problem: PlanningProblem, index: int, **changes: Any) -> tuple[StorageParams, ...]:
    vehicles = list(problem.vehicles)
    vehicles[index] = replace(vehicles[index], **changes)
    return tuple(vehicles)


def _rough(seed: int, count: int, low: float, high: float) -> tuple[float, ...]:
    rng = np.random.default_rng(SEED + seed)
    return tuple(float(v) for v in rng.uniform(low, high, count))


def _curve(seed: int, points: int) -> tuple[tuple[float, float], ...]:
    fractions = sorted(_rough(seed, points, 0.02, 1.0))
    return tuple(zip(fractions, _rough(seed + 1, points, 0.85, 0.99)))


def _small_hold(p: PlanningProblem) -> dict[str, Any]:
    return {"batteries": _battery(p, 0, full_charge_hold_slots=2)}


def _small_noac(p: PlanningProblem) -> dict[str, Any]:
    return {
        "batteries": _battery(p, 0, full_charge_hold_slots=3),
        "inverters": _inverter(p, 0, max_ac_charge_power_w=0.0),
    }


def _small_curve(p: PlanningProblem) -> dict[str, Any]:
    return {
        "inverters": _inverter(p, 0, dc_to_ac_efficiency_curve=_curve(1, 4)),
        "direct_marketing": True,
    }


def _small_limit(p: PlanningProblem) -> dict[str, Any]:
    (power,) = _rough(3, 1, 2000.0, 3000.0)
    (ac_limit,) = _rough(4, 1, 2500.0, 4000.0)
    (step,) = _rough(5, 1, 200.0, 450.0)
    return {
        "batteries": _battery(p, 0, charge_power_step_w=step, peak_shaving=True),
        "inverters": _inverter(
            p, 0, ac_to_dc_efficiency_curve=_curve(6, 3), max_ac_charge_power_w=ac_limit
        ),
        "grid": GridConnection(import_limit_w=power),
        "first_slot_fraction": 0.625,
    }


def _small_level(p: PlanningProblem) -> dict[str, Any]:
    (power,) = _rough(8, 1, 2000.0, 3000.0)
    (ac_limit,) = _rough(9, 1, 1500.0, 2500.0)
    return {
        "batteries": _battery(p, 0, charge_rates=(0.0, 0.2, 0.45, 0.7, 1.0)),
        "inverters": _inverter(p, 0, max_ac_charge_power_w=ac_limit, ac_to_dc_efficiency=0.93),
        "grid": GridConnection(import_limit_w=power),
    }


def _many_hold(p: PlanningProblem) -> dict[str, Any]:
    batteries = list(p.batteries)
    batteries[0] = replace(batteries[0], full_charge_hold_slots=4)
    batteries[2] = replace(batteries[2], full_charge_hold_slots=200)
    return {"batteries": tuple(batteries)}


def _many_holdshave(p: PlanningProblem) -> dict[str, Any]:
    # the battery with a reserve and an import threshold holds a full charge into its
    # reserve window (slots 10 to 29)
    batteries = list(p.batteries)
    batteries[1] = replace(batteries[1], full_charge_hold_slots=13)
    return {"batteries": tuple(batteries)}


def _many_vstep(p: PlanningProblem) -> dict[str, Any]:
    (step,) = _rough(10, 1, 400.0, 900.0)
    return {"vehicles": _vehicle(p, 0, charge_power_step_w=step)}


def _many_away(p: PlanningProblem) -> dict[str, Any]:
    # plugged in in no slot: vehicle_rule_plan draws its noise, then skips it
    return {"vehicles": _vehicle(p, 0, available=(False,) * p.slots)}


def _quarter_hold(p: PlanningProblem) -> dict[str, Any]:
    return {"batteries": _battery(p, 1, full_charge_hold_slots=6)}


def _export_limit(p: PlanningProblem, seed: int, low: float, high: float) -> GridConnection:
    (limit,) = _rough(seed, 1, low, high)
    return replace(p.grid, export_limit_w=limit)


def _small_curtail(p: PlanningProblem) -> dict[str, Any]:
    return {"grid": _export_limit(p, 30, 1100.0, 1700.0)}


def _small_curtailhold(p: PlanningProblem) -> dict[str, Any]:
    return {
        "grid": _export_limit(p, 31, 1100.0, 1700.0),
        "batteries": _battery(p, 0, full_charge_hold_slots=4),
    }


def _small_curtailfull(p: PlanningProblem) -> dict[str, Any]:
    # starts above its operating ceiling
    return {
        "grid": _export_limit(p, 32, 600.0, 900.0),
        "batteries": _battery(p, 0, initial_soc_pct=93.0, max_soc_pct=80.0, min_soc_pct=10.0),
    }


def _house_curtail(p: PlanningProblem) -> dict[str, Any]:
    return {"grid": _export_limit(p, 33, 1500.0, 2500.0)}


def _many_curtail(p: PlanningProblem) -> dict[str, Any]:
    return {"grid": _export_limit(p, 34, 2000.0, 3000.0)}


def _many_curtailnone(p: PlanningProblem) -> dict[str, Any]:
    # a battery without capacity and one without charge power: neither can limit its PV charge
    batteries = list(p.batteries)
    batteries[0] = replace(batteries[0], capacity_wh=0.0)
    batteries[1] = replace(batteries[1], max_charge_power_w=0.0)
    return {"grid": _export_limit(p, 35, 2000.0, 3000.0), "batteries": tuple(batteries)}


# The thermal variants copy every device: a copy has not cached its kernel arrays yet
# (``ThermalParams._arrays``), so the record of a variant does not depend on what ran before.
def _heated_fixed(p: PlanningProblem) -> dict[str, Any]:
    unit = p.thermal[1]
    fixed = np.array(unit.fixed_power_w, dtype=float)
    fixed[3] = unit.max_electric_power_w + 5e-7  # runnable, the limit row still infeasible
    return {"thermal": (replace(p.thermal[0]), replace(unit, fixed_power_w=fixed))}


def _heated_huge(p: PlanningProblem) -> dict[str, Any]:
    unit = p.thermal[0]
    heat = np.array(unit.operating_heat_w, dtype=float)
    heat[0, :2] = (1e308, 1.1e308)  # finite, but their sum is not
    return {"thermal": (replace(unit, operating_heat_w=heat), replace(p.thermal[1]))}


def _heated_blocked(p: PlanningProblem) -> dict[str, Any]:
    blocked = np.ones(p.slots, dtype=bool)
    return {"thermal": (replace(p.thermal[0], blocked=blocked), replace(p.thermal[1]))}


def _heated_zero(p: PlanningProblem) -> dict[str, Any]:
    # No minimum modulation: the operating table of every other slot starts at 0 W.
    unit = p.thermal[0]
    heat = np.array(unit.operating_heat_w, dtype=float)
    electric = np.array(unit.operating_electric_w, dtype=float)
    heat[::2, 0] = 0.0
    electric[::2, 0] = 0.0
    changed = replace(unit, operating_heat_w=heat, operating_electric_w=electric)
    return {"thermal": (changed, replace(p.thermal[1]))}


def _tiled(value: Any, slots: int, times: int) -> Any:
    """Return a value with its slot axis repeated ``times`` times; devices are copied."""
    if isinstance(value, np.ndarray) and slots in value.shape:
        return np.concatenate([value] * times, axis=value.shape.index(slots))
    if (
        isinstance(value, tuple)
        and len(value) == slots
        and all(isinstance(item, (bool, int, float)) for item in value)
    ):
        return value * times
    if is_dataclass(value) and not isinstance(value, type):
        changes = {
            field.name: _tiled(getattr(value, field.name), slots, times)
            for field in fields(value)
            if field.init
        }
        return replace(value, **changes)
    if isinstance(value, tuple):
        return tuple(_tiled(item, slots, times) for item in value)
    return value


def _long(times: int) -> Callable[[PlanningProblem], dict[str, Any]]:
    def changes(p: PlanningProblem) -> dict[str, Any]:
        names = ("pv_wh", "load_wh", "import_price_per_wh", "feed_in_tariff_per_wh")
        devices = ("batteries", "vehicles", "appliances", "thermal")
        return {
            name: _tiled(getattr(p, name), p.slots, times)
            for name in (*names, *devices)
            if name in names or getattr(p, name)
        }

    return changes


# Changes of a problem by the name of the variant.
VARIANTS: dict[str, Callable[[PlanningProblem], dict[str, Any]]] = {
    "small~hold": _small_hold,
    "small~noac": _small_noac,
    "small~curve": _small_curve,
    "small~limit": _small_limit,
    "small~level": _small_level,
    "many~hold": _many_hold,
    "many~holdshave": _many_holdshave,
    "many~vstep": _many_vstep,
    "many~away": _many_away,
    "quarter~hold": _quarter_hold,
    "heated~fixed": _heated_fixed,
    "heated~blocked": _heated_blocked,
    "heated~huge": _heated_huge,
    "many~long": _long(4),
    "quarter~long": _long(2),
    "rough~long": _long(4),
    "small~curtail": _small_curtail,
    "small~curtailhold": _small_curtailhold,
    "small~curtailfull": _small_curtailfull,
    "house~curtail": _house_curtail,
    "many~curtail": _many_curtail,
    "many~curtailnone": _many_curtailnone,
    "heated~zero": _heated_zero,
}

_problems: dict[str, PlanningProblem] = {}


def variant(name: str) -> dict[str, Any]:
    """Return the fields a variant changes in its problem."""
    return VARIANTS[name](osc.problem(base(name)))


def problem(name: str) -> PlanningProblem:
    """Return the problem with the given name (built once)."""
    if "~" not in name:
        return osc.problem(name)
    if name not in _problems:
        _problems[name] = replace(osc.problem(base(name)), **variant(name))
    return _problems[name]


def objective_settings(problem_name: str, settings_name: str) -> Optional[ObjectiveSettings]:
    """Return the objective settings of ``objectivescenarios`` for a problem, or ``deadline``."""
    if settings_name != "deadline":
        return osc.settings(settings_name, base(problem_name))
    targets = osc.settings("targets", base(problem_name))
    if targets is None:
        raise ValueError("the targets of objectivescenarios have settings")
    vehicles = tuple(
        None if target is None else VehicleTarget(target.target_soc_pct, target.deadline_slot, ())
        for target in targets.vehicle_targets
    )
    return replace(targets, vehicle_targets=vehicles)


_objectives: dict[tuple[str, str], Objective] = {}


def objective(problem_name: str, settings_name: str) -> Objective:
    """Return the objective of a problem with settings of ``objectivescenarios`` (built once)."""
    key = (problem_name, settings_name)
    if key not in _objectives:
        _objectives[key] = Objective(
            problem(problem_name), objective_settings(problem_name, settings_name)
        )
    return _objectives[key]


def plan(name: str, choice: Optional[int]) -> Plan:
    """Return a random plan of the base problem by position, None for the idle plan."""
    if choice is None:
        return Plan.idle(problem(name))
    return osc.plan(base(name), choice)


def _settings_fields() -> dict[str, dict[str, Any]]:
    rough = _rough(20, 6, 0.05, 1.0)
    return {
        "default": {},
        "coarse": {
            "discharge_levels": (1.0, 0.5),
            "export_levels": (1.0,),
            "pv_charge_switchable": False,
        },
        "own": {
            "discharge_levels": tuple(sorted(rough[:4], reverse=True)),
            "battery_discharge_levels": ((rough[4], 1.0, rough[5]), ()),
            "battery_export_levels": ((), (rough[1], 1.0)),
            "battery_pv_switchable": (False,),
            "pv_charge_switchable": True,
        },
        "fewer": {
            "soc_nodes": 5,
            "soc_nodes_max": 41,
            "dp_transitions": 2000,
            "pair_levels": 2,
            "pair_cells": 6,
            "pair_moves": ("ee", "eb", "bb"),
            "thermal_order": "first",
            "start_orders": ("vehicles_first",),
            "random_starts": 1,
            "refine_factor": 2,
            "max_passes": 3,
        },
        "badlevel": {"discharge_levels": (0.5, 1.5)},
        "nanlevel": {"export_levels": (float("nan"),)},
        "zerolevel": {"discharge_levels": (0.0, 1.0)},
        "badown": {"battery_export_levels": ((0.5,), (1.0, 2.0))},
        "badowndischarge": {"battery_discharge_levels": ((-0.5,),)},
        "fewnodes": {"soc_nodes": 2},
        "fewcells": {"pair_cells": 1},
        "nocorridor": {"pair_corridor": 0},
        "noorders": {"start_orders": ()},
        "badorder": {"start_orders": ("batteries_first", "random")},
        "badthermal": {"thermal_order": "middle"},
        "badmargin": {"warm_start_keep_margin_eur": -0.001},
        "badmoves": {"pair_moves": ("zz", "ee", "a'b", "zz", "Bb")},
        "limit": {"battery_pv_limitable": (True, True, True)},
        "limitsome": {
            "battery_pv_limitable": (False, True),
            "pv_charge_switchable": False,
            "discharge_levels": (0.5, 1.0),
        },
        "limitrest": {
            "battery_pv_limitable": (True,),
            "battery_discharge_levels": ((),),
            "pv_charge_switchable": False,
        },
        "limitfewer": {
            "battery_pv_limitable": (True, True, True),
            "soc_nodes": 5,
            "soc_nodes_max": 41,
            "dp_transitions": 2000,
            "pair_levels": 2,
            "pair_cells": 6,
            "pair_moves": ("ee", "eb", "bb"),
            "start_orders": ("vehicles_first",),
            "random_starts": 1,
            "refine_factor": 2,
            "max_passes": 3,
        },
    }


SETTINGS = _settings_fields()


def settings(name: str) -> SearchSettings:
    """Return the search settings of the given name."""
    return SearchSettings(**SETTINGS[name])


# The pairs of problem and objective settings the search cases use.
SETUPS = (
    ("house", "none"),
    ("house+tail", "lookahead"),
    ("many", "targets"),
    ("many~hold", "targets"),
    ("many~vstep", "fixed"),
    ("quarter", "thermal"),
    ("quarter~hold", "targets"),
    ("heated", "thermal"),
    ("pvonly", "targets"),
    ("rough", "targets"),
    ("uneven", "auto"),
    ("derated", "auto"),
    ("hollow", "targets"),
    ("small", "fixed"),
    ("small~hold", "fixed"),
    ("small~noac", "default"),
    ("small~curve", "fixed"),
    ("small~limit", "fixed"),
    ("small~level", "targets"),
    ("moment", "targets"),
    ("flat", "default"),
    ("nothing", "default"),
)

# Setups with a feed-in limit that cuts PV off, for the PV charge ceilings (search settings
# ``limit``, ``limitsome`` and ``limitrest``). Not part of ``SETUPS``: the cases of the other
# setups stay as they are.
LIMIT_SETUPS = (
    ("small~curtail", "fixed"),
    ("small~curtailhold", "fixed"),
    ("small~curtailfull", "fixed"),
    ("house~curtail", "none"),
    ("many~curtail", "targets"),
)


def move_plan(problem_name: str, settings_name: str) -> Plan:
    """Return the plan the cases of the moves start from: a repaired random plan.

    With settings that let a battery limit its PV charge power (``limit...``) the plan has
    PV charge ceilings between 0 and 1 in more than half of its slots.
    """
    task = problem(problem_name)
    chosen = plan(problem_name, 3)
    if not settings_name.startswith("limit"):
        return repair_plan(task, chosen)
    index = [name for name, _ in LIMIT_SETUPS].index(problem_name)
    rng = np.random.default_rng(SEED + 500 + index)
    chosen = chosen.copy()
    shape = chosen.battery_pv_charge.shape
    drawn = rng.random(shape)
    chosen.battery_pv_charge = np.where(rng.random(shape) < 0.6, drawn, chosen.battery_pv_charge)
    return repair_plan(task, chosen, settings=settings(settings_name))


# Objectives of setups outside ``SETUPS`` (whose problems appear there once each).
EXTRA_OBJECTIVES = (("many", "deadline"), ("quarter", "targets"))
