"""Golden cases of ``akkudoktoreos.optimization.kernel.simulate``.

The cases name their problem (see ``kernel/problem/scenario``) and mostly their plan too:

- ``plans``: ten random plans per valid problem, the last two with any numbers (levels
  between and outside the allowed ones, starts outside the horizon). The other cases refer
  to a plan by its position.
- ``simulate``: whole results for some plans, from slot 0 and from later slots, with
  reference states, and every failure.
- ``simulate_each``: totals, final states and thermal measures of all plans of ``plans``.
- ``simulate_batch``, ``shared_thermal_load``: the same plans as a batch.
- ``simulate_thermal``, ``thermal_load_wh``, ``started``, ``state_at``: the thermal part.
- ``initial_state``, ``initial_thermal_state``, ``plan_arrays``, ``kernel_arguments``: the
  small functions.
"""

import math
from typing import Any, Mapping, Optional, Union

import numpy as np

from akkudoktoreos.optimization.kernel import simulate as simulate_plan
from akkudoktoreos.optimization.kernel import simulate_batch as simulate_plans
from akkudoktoreos.optimization.kernel.problem import Plan
from akkudoktoreos.optimization.kernel.simulate import (
    BatchResult,
    SimulationResult,
    ThermalResult,
    ThermalStart,
    _kernel_arguments,
    _plan_arrays,
)
from akkudoktoreos.optimization.kernel.simulate import (
    initial_state as initial_state_of,
)
from akkudoktoreos.optimization.kernel.simulate import (
    initial_thermal_state as initial_thermal_state_of,
)
from akkudoktoreos.optimization.kernel.simulate import (
    shared_thermal_load as shared_thermal_load_of,
)
from akkudoktoreos.optimization.kernel.simulate import (
    simulate_thermal as simulate_thermal_of,
)
from akkudoktoreos.optimization.kernel.simulate import (
    thermal_load_wh as thermal_load_wh_of,
)
from parity.case import Case
from parity.targets import kernelscenarios as ks

SEED = 20261224

# Plans per problem, and the position from which they are rough.
PLANS = 10
ROUGH_FROM = 8

NAN = math.nan
INF = math.inf

# A plan of a call: None for the idle plan, a position in ``plans(scenario)``, or the arrays
# that replace those of the idle plan.
PlanChoice = Union[None, int, dict[str, Any]]

_plans: dict[str, list[Plan]] = {}


def _random_plans(scenario: str) -> list[Plan]:
    if scenario not in _plans:
        seed = SEED + 1000 * ks.names().index(scenario)
        _plans[scenario] = ks.random_plans(
            ks.scenario(scenario),
            seed,
            PLANS,
            rough_from=ROUGH_FROM,
            hollow=scenario == "hollow",
            ceilings=scenario == "standby",
        )
    return _plans[scenario]


def _again(changes: Mapping[str, np.ndarray]) -> dict[str, np.ndarray]:
    """Return the same changes of a plan with arrays of their own.

    The same dict twice in a list of plans would be recorded as one object, which no
    function of the reference needs here: it reads the plans.
    """
    return {name: array.copy() for name, array in changes.items()}


def _plan(scenario: str, choice: PlanChoice) -> Plan:
    if isinstance(choice, int):
        return _random_plans(scenario)[choice]
    fields = ks.plan_fields(Plan.idle(ks.scenario(scenario)))
    if choice is not None:
        fields.update(choice)
    return Plan(**fields)


def _batch(scenario: str, plans: Optional[list[PlanChoice]], shared_heat: bool) -> list[Plan]:
    if plans is None:
        chosen = _random_plans(scenario)
    else:
        chosen = [_plan(scenario, choice) for choice in plans]
    if shared_heat:
        chosen = [plan.copy() for plan in chosen]
        for plan in chosen[1:]:
            plan.thermal_heat_w = chosen[0].thermal_heat_w.copy()
    return chosen


def plans(scenario: str) -> dict[str, np.ndarray]:
    """Return the random plans of a problem of ``kernelscenarios``.

    Returns:
        The arrays of ``Plan`` by name, each with the plans as its first dimension.
    """
    fields = [ks.plan_fields(plan) for plan in _random_plans(scenario)]
    return {name: np.stack([plan[name] for plan in fields]) for name in fields[0]}


def simulate(
    scenario: str,
    plan: PlanChoice = None,
    start_slot: int = 0,
    initial_soc_wh: Optional[np.ndarray] = None,
    initial_thermal: Optional[ThermalStart] = None,
    slot_soc_wh: Optional[np.ndarray] = None,
) -> SimulationResult:
    """Call ``simulate`` on a problem of ``kernelscenarios``.

    Args:
        scenario: Name of the problem.
        plan: None for the idle plan, the position of a plan in ``plans(scenario)``, or the
            arrays that replace those of the idle plan.
        start_slot: As ``simulate``.
        initial_soc_wh: As ``simulate``.
        initial_thermal: As ``simulate``.
        slot_soc_wh: As ``simulate``.
    """
    return simulate_plan(
        ks.scenario(scenario),
        _plan(scenario, plan),
        start_slot,
        initial_soc_wh,
        initial_thermal,
        slot_soc_wh=slot_soc_wh,
    )


def _digest(result: SimulationResult) -> list[float]:
    row = [
        result.total_cost_eur,
        result.total_revenue_eur,
        result.total_balance_eur,
        result.total_losses_wh,
        result.total_import_excess_wh,
        result.total_export_curtailed_wh,
        *result.final_soc_wh,
    ]
    thermal = result.thermal
    if thermal is not None:
        for device, trajectory in enumerate(thermal.temperature_c):
            row.extend(
                (thermal.under_kh[device], thermal.over_kh[device], thermal.protection_kh[device])
            )
            row.extend(trajectory[-1])
    return [float(value) for value in row]


def simulate_each(scenario: str) -> np.ndarray:
    """Simulate every plan of ``plans(scenario)`` from slot 0.

    Returns:
        One row per plan: the six totals (cost, revenue, balance, losses, import excess,
        curtailed export), the final state of charge of every storage, and per thermal
        device the Kelvin hours under, over and below protection and its last temperatures.
    """
    problem = ks.scenario(scenario)
    return np.array([_digest(simulate_plan(problem, plan)) for plan in _random_plans(scenario)])


def simulate_batch(
    scenario: str, plans: Optional[list[PlanChoice]] = None, shared_heat: bool = False
) -> BatchResult:
    """Call ``simulate_batch`` on a problem of ``kernelscenarios``.

    Args:
        scenario: Name of the problem.
        plans: None for all plans of ``plans(scenario)``; else the plans, each as the
            argument ``plan`` of ``simulate`` of this module.
        shared_heat: Whether every plan gets the thermal heat of the first one.
    """
    return simulate_plans(ks.scenario(scenario), _batch(scenario, plans, shared_heat))


def shared_thermal_load(
    scenario: str, plans: Optional[list[PlanChoice]] = None, shared_heat: bool = False
) -> Optional[np.ndarray]:
    """Call ``shared_thermal_load``; the arguments are those of ``simulate_batch`` here."""
    return shared_thermal_load_of(ks.scenario(scenario), _batch(scenario, plans, shared_heat))


def initial_state(scenario: str) -> np.ndarray:
    """Call ``initial_state`` on a problem of ``kernelscenarios``."""
    return initial_state_of(ks.scenario(scenario))


def initial_thermal_state(scenario: str) -> ThermalStart:
    """Call ``initial_thermal_state`` on a problem of ``kernelscenarios``."""
    return initial_thermal_state_of(ks.scenario(scenario))


def plan_arrays(scenario: str, plan: PlanChoice = None) -> tuple[np.ndarray, ...]:
    """Call ``_plan_arrays``; ``plan`` is the argument of ``simulate`` of this module."""
    return _plan_arrays(ks.scenario(scenario), _plan(scenario, plan))


def kernel_arguments(scenario: str, load: Optional[np.ndarray] = None) -> tuple[Any, ...]:
    """Call ``_kernel_arguments`` and leave out the three arrays of the load table."""
    arguments = _kernel_arguments(ks.scenario(scenario), load)
    return arguments[:5] + arguments[8:]


def simulate_thermal(
    scenario: str,
    heat_w: Union[int, np.ndarray],
    start_slot: int = 0,
    start: Optional[ThermalStart] = None,
) -> ThermalResult:
    """Call ``simulate_thermal`` on a problem of ``kernelscenarios``.

    Args:
        scenario: Name of the problem.
        heat_w: The thermal heat of the plan, or the position of a plan in
            ``plans(scenario)`` whose heat is taken. Nothing else of a plan is read.
        start_slot: As ``simulate_thermal``.
        start: As ``simulate_thermal``.
    """
    problem = ks.scenario(scenario)
    if isinstance(heat_w, int):
        plan = _random_plans(scenario)[heat_w]
    else:
        plan = Plan.idle(problem)
        plan.thermal_heat_w = heat_w
    return simulate_thermal_of(problem, plan, start_slot, start)


def simulate_thermal_from(
    scenario: str, start: Optional[ThermalStart], power: int, more: int
) -> ThermalResult:
    """Call ``simulate_thermal`` with the idle plan from the slot ``2**power + more``.

    A golden value holds ints of 64 bits with a sign, so the slot is given by a power.
    """
    problem = ks.scenario(scenario)
    return simulate_thermal_of(problem, Plan.idle(problem), 2**power + more, start)


def simulate_batch_starts(scenario: str, count: int, power: int) -> BatchResult:
    """Call ``simulate_batch`` with idle plans whose appliance starts have ``2**power`` columns.

    The plans are ``count`` idle plans of a problem without appliances, each with
    ``appliance_starts`` of shape ``(0, 2**power)``: an array without elements.
    """
    problem = ks.scenario(scenario)
    plans = []
    for _ in range(count):
        plan = Plan.idle(problem)
        plan.appliance_starts = np.empty((0, 2**power), dtype=np.int64)
        plans.append(plan)
    return simulate_plans(problem, plans)


def _thermal_result(
    start_slot: int,
    share: np.ndarray,
    *,
    temperature_c: tuple[np.ndarray, ...] = (),
    electric_wh: Optional[np.ndarray] = None,
    initial_share: tuple[float, ...] = (),
) -> ThermalResult:
    """Return a thermal result of the given arrays; what is not given is zero."""
    devices = share.shape[0]
    return ThermalResult(
        start_slot=start_slot,
        temperature_c=temperature_c,
        heat_w=np.zeros(share.shape),
        electric_wh=np.zeros(share.shape) if electric_wh is None else electric_wh,
        share=share,
        under_kh=np.zeros(devices),
        over_kh=np.zeros(devices),
        protection_kh=np.zeros(devices),
        initial_share=initial_share,
    )


def thermal_load_wh(scenario: str, start_slot: int, electric_wh: np.ndarray) -> np.ndarray:
    """Call ``thermal_load_wh`` with a thermal result of the given electricity."""
    result = _thermal_result(start_slot, np.zeros(electric_wh.shape), electric_wh=electric_wh)
    return thermal_load_wh_of(ks.scenario(scenario), result)


def started(initial_share: tuple[float, ...], share: np.ndarray) -> np.ndarray:
    """Return ``ThermalResult.started`` of a result with the given run shares."""
    return _thermal_result(0, share, initial_share=initial_share).started


def state_at(
    start_slot: int,
    temperature_c: tuple[np.ndarray, ...],
    share: np.ndarray,
    initial_share: tuple[float, ...],
    slot: int,
) -> ThermalStart:
    """Call ``ThermalResult.state_at`` on a result of the given trajectories."""
    result = _thermal_result(
        start_slot, share, temperature_c=temperature_c, initial_share=initial_share
    )
    return result.state_at(slot)


def _plans_case() -> Case:
    case = Case(
        "kernel/simulate/plans",
        plans,
        f"{PLANS} random plans per valid problem of kernelscenarios, as arrays with the plans "
        f"as first dimension. Up to position {ROUGH_FROM - 1} on the allowed values (charge "
        "levels of the storage, ceilings 0, 0.5 and 1, starts in the horizon or none, heat of "
        f"the operating table), from {ROUGH_FROM} on any numbers. Seed {SEED}.",
    )
    for name in ks.VALID:
        case.call(name, name)
    return case


def _states(rng: np.random.Generator, scenario: str, columns: int) -> np.ndarray:
    """Return random states of charge ``(storages, columns)`` within the capacities."""
    problem = ks.scenario(scenario)
    capacity = np.array([s.capacity_wh for s in problem.batteries + problem.vehicles])
    return rng.uniform(0.03, 1.0, (len(capacity), columns)) * capacity[:, None]


def _simulate_case(rng: np.random.Generator) -> Case:
    case = Case(
        "kernel/simulate/simulate",
        simulate,
        "Whole results. A plan (position 0) of every valid problem and a rough one of the "
        "larger ones; runs from a later slot that start with the state an earlier run "
        "reached there; given states at slot 0; reference states per slot (also for the "
        "problem hollow, whose NaN values would spoil all later slots otherwise); a start behind "
        "the last slot; batteries that only export behind several inverters of which PV used "
        "a part. Then every failure: the messages of simulate, of the plan and of "
        "the thermal devices, in the order of the checks, and the divisions by zero. Then "
        "the problems of one slot (EDGES of kernelscenarios): indices outside an efficiency "
        "curve that read another table inside the packed arrays, and decisions of the "
        "kernel that only these problems show: among them the standby of idle inverters "
        "without PV (its part of the grid import limit, what ends it) and PV charge ceilings "
        "between 0 and 1.",
    )
    for name in ks.VALID:
        case.call(f"{name}: plan 0", name, 0)
    for name in ("many", "quarter", "rough", "uneven", "hollow"):
        case.call(f"{name}: plan {PLANS - 1} (rough)", name, PLANS - 1)

    def later(name: str, position: int, slot: int, **options: Any) -> None:
        problem = ks.scenario(name)
        whole = simulate_plan(problem, _random_plans(name)[position])
        state = whole.soc_wh[:, slot].copy() if slot < problem.slots else whole.final_soc_wh
        thermal = None if whole.thermal is None else whole.thermal.state_at(slot)
        label = f"{name}: plan {position} from slot {slot}"
        if options:
            label += " with reference states"
        case.call(label, name, position, slot, state, thermal, **options)

    later("many", 1, 17)
    later("quarter", 1, 40)
    later("rough", PLANS - 1, 11)
    later("heated", 2, 23)
    later("heated", 2, 24)
    later("house", 1, 48)
    later("quarter", 2, 61, slot_soc_wh=_states(rng, "quarter", 35))
    case.call("many: plan 2 with reference states", "many", 2, slot_soc_wh=_states(rng, "many", 48))
    case.call(
        "rough: plan 3 with reference states", "rough", 3, slot_soc_wh=_states(rng, "rough", 36)
    )
    heated = ks.scenario("heated")
    start = ThermalStart(
        tuple(
            unit.initial_temperature_c + rng.uniform(-2.0, 2.0, unit.states)
            for unit in heated.thermal
        ),
        (0.37, 1.0),
    )
    case.call(
        "heated: plan 3 with given states at slot 0",
        "heated",
        3,
        0,
        _states(rng, "heated", 1)[:, 0],
        start,
    )
    # One slot does not spoil the next: every slot starts from a reference state.
    for position in (0, ROUGH_FROM, PLANS - 1):
        case.call(
            f"hollow: plan {position} with reference states",
            "hollow",
            position,
            slot_soc_wh=_states(rng, "hollow", 24),
        )
    case.call("many: the idle plan", "many")
    case.call("nothing: the idle plan with a given state", "nothing", None, 0, np.array([123.5]))
    # Batteries export through what the PV feed-in left of each of several inverters.
    shape = (2, ks.scenario("uneven").slots)
    case.call(
        "uneven: batteries only export, PV is not stored",
        "uneven",
        {
            "battery_discharge_limit": np.zeros(shape),
            "battery_pv_charge": np.zeros(shape),
            "battery_export": np.ones(shape),
        },
    )

    # Failures, in the order of the checks.
    many_state = _states(rng, "many", 1)[:, 0]
    case.call("many: a start behind the horizon", "many", 0, 49, many_state)
    case.call("nothing: a start behind the horizon", "nothing", None, 1)
    case.call("many: a later start without state", "many", 0, 5)
    case.call("many: the last start without state", "many", 0, 48)
    case.call("many: a state with a value less", "many", 0, 0, many_state[:4].copy())
    case.call("many: a state with a value more", "many", 0, 3, np.zeros(6))
    case.call("many: no state values", "many", 0, 3, np.zeros(0))
    case.call("pvonly: a state with two values", "pvonly", 0, 0, np.zeros(2))
    case.call("many: reference states with a slot more", "many", 0, slot_soc_wh=np.zeros((5, 49)))
    case.call(
        "many: reference states of the whole horizon for a later start",
        "many", 0, 9, many_state, slot_soc_wh=np.zeros((5, 48)),
    )  # fmt: skip
    case.call("many: reference states with a row less", "many", 0, slot_soc_wh=np.zeros((4, 48)))
    case.call("many: reference states with one dimension", "many", 0, slot_soc_wh=np.zeros(48))
    case.call(
        "many: reference states with three dimensions", "many", 0, slot_soc_wh=np.zeros((5, 48, 1))
    )
    wrong = {"battery_export": np.zeros((3, 47))}
    case.call("many: a plan of another shape", "many", wrong)
    case.call("many: a wrong state and a wrong plan", "many", wrong, 0, np.zeros(1))
    case.call(
        "many: wrong reference states and a wrong plan", "many", wrong, slot_soc_wh=np.zeros((1, 1))
    )
    case.call("many: thermal heat without a device", "many", {"thermal_heat_w": np.ones((1, 48))})
    quarter_state = _states(rng, "quarter", 1)[:, 0]
    case.call("quarter: a later start without thermal state", "quarter", 0, 12, quarter_state)
    heat = _random_plans("heated")[0].thermal_heat_w.copy()
    heat[1, 7] = 123456.789
    case.call("heated: a heat outside of the table", "heated", {"thermal_heat_w": heat})
    case.call(
        "heated: a wrong plan and a heat outside of the table",
        "heated",
        {"thermal_heat_w": heat, "vehicle_charge": np.zeros((1, 24))},
    )
    case.call("stalled: the idle plan", "stalled")
    held = {"battery_discharge_limit": np.zeros((1, 6))}
    case.call("stalled: the battery does not discharge", "stalled", held)
    case.call("tables: the idle plan", "tables")
    case.call("tables: with a given state", "tables", None, 0, np.array([4000.0]))
    case.call("stepless: the idle plan", "stepless")
    case.call("stepless: with a given state", "stepless", None, 0, np.array([4000.0]))
    case.call(
        "stepless: a given state and a wrong plan",
        "stepless", {"battery_pv_charge": np.zeros((1, 5))}, 0, np.array([4000.0]),
    )  # fmt: skip
    one = np.ones((1, 1))
    # Reads of another table or of the next storage, inside the packed arrays.
    case.call("spillpv: the charging efficiency is read behind its curve", "spillpv")
    case.call("spillpvhalf: what it reads is the first discharging efficiency", "spillpvhalf")
    case.call("spilltiny: an infinite index per Wh", "spilltiny")
    case.call("spillnegative: a negative index reads the table before, zeros", "spillnegative")
    case.call("spillnegativehalf: the table before, a flat curve", "spillnegativehalf")
    case.call("spillnext: the read lands in the first table of the vehicle", "spillnext")
    # One decision of the kernel each, which no other problem shows.
    case.call("pinned: the appliances add up in their order", "pinned")
    case.call(
        "exportnan: a NaN export ceiling takes the whole rated power",
        "exportnan",
        {"battery_export": one * NAN},
    )
    case.call("exportlimit: a feed-in of +0.0 is not above a limit of -0.0", "exportlimit")
    case.call(
        "shave: a discharge power 1e-12 below the load covers it, no import is left",
        "shave",
        {"battery_discharge_limit": one * 0.0},
    )
    case.call("vehicleonly: an idle vehicle with an efficiency of 0 does not divide", "vehicleonly")
    case.call(
        "accap: the AC limit scales the charge power, then the fraction of the plan",
        "accap",
        {"battery_grid_charge": one * 0.3},
    )
    case.call(
        "ratesempty: a grid charge of all the power takes the highest level",
        "ratesempty",
        {"battery_grid_charge": one},
    )
    case.call(
        "rateshalf: with room for half of it, the level 0.5",
        "rateshalf",
        {"battery_grid_charge": one},
    )
    # The standby of idle inverters without PV, and its part of the grid import limit.
    held = {"battery_discharge_limit": one * 0.0}
    case.call(
        "standbyshave: a discharging battery ends the standby of its inverter", "standbyshave"
    )
    case.call(
        "standbyshave: a held battery covers the part of the limit the standby takes, which "
        "ends the standby",
        "standbyshave",
        held,
    )
    case.call(
        "standbyshave: a grid charge of a full battery comes to nothing, the standby stays",
        "standbyshave",
        {**held, "battery_grid_charge": one},
    )
    case.call(
        "standbyshave: an empty held battery, the standby is import above the limit",
        "standbyshave",
        held,
        0,
        np.array([0.0]),
    )
    case.call(
        "standbypair: a held battery cannot end the standby of the other inverter",
        "standbypair",
        held,
    )
    case.call("standbypair: the standby of the inverter without battery stays", "standbypair")
    case.call(
        "standbyresidue: a standby within 1e-9 above the limit is the limit itself",
        "standbyresidue",
    )
    # PV charge ceilings: a share of the rated charge power, the rest is fed in.
    for ceiling in (0.25, 1.0 - 2.0**-53, 1.0, 1.5, 5e-324, -0.0, -1.0, NAN, INF):
        case.call(
            f"ceiling: a PV charge ceiling of {ceiling!r}",
            "ceiling",
            {"battery_pv_charge": one * ceiling},
        )
    case.call(
        "ceilingpart: the ceiling is energy of the part of slot 0 still ahead",
        "ceilingpart",
        {"battery_pv_charge": one * 0.5},
    )
    return case


def _each_case() -> Case:
    case = Case(
        "kernel/simulate/simulate_each",
        simulate_each,
        "All plans of the case plans, per valid problem: totals, final states of charge, "
        "thermal measures and last temperatures of each simulation from slot 0.",
    )
    for name in ks.VALID:
        case.call(name, name)
    return case


def _batch_cases() -> list[Case]:
    batch = Case(
        "kernel/simulate/simulate_batch",
        simulate_batch,
        "All plans of the case plans per valid problem (with thermal devices their heat "
        "differs: one simulation per plan), the same with the heat of the first plan for "
        "all (one compiled call), no plan, plans with other counts of appliance cycles, and "
        "failures: a wrong plan, a heat outside of the table on both ways, a division by "
        "zero.",
    )
    load = Case(
        "kernel/simulate/shared_thermal_load",
        shared_thermal_load,
        "The load of a batch: without thermal devices, without plans, plans with the same "
        "heat (also 0.0 and -0.0), with other heat (None), with heat of another shape "
        "(None), with a NaN (equals nothing: None), a heat outside of the table.",
    )
    for name in ks.VALID:
        batch.call(f"{name}: all plans", name)
    for name in ("quarter", "heated", "rough"):
        batch.call(f"{name}: all plans with the heat of the first", name, None, True)
        load.call(f"{name}: all plans", name)
        load.call(f"{name}: all plans with the heat of the first", name, None, True)
        load.call(f"{name}: one plan", name, [3])
        load.call(f"{name}: no plan", name, [])
    for name in ("many", "nothing"):
        load.call(f"{name}: all plans", name)
        load.call(f"{name}: no plan", name, [])
    for name in ("many", "heated", "pvonly", "nothing"):
        batch.call(f"{name}: no plan", name, [])
    batch.call("heated: one plan", "heated", [4])
    batch.call("many: the idle plan and plan 9", "many", [None, 9])

    def starts(*rows: list[int]) -> dict[str, Any]:
        return {"appliance_starts": np.array(rows, dtype=np.int64).reshape(len(rows), -1)}

    # pvonly: one appliance with three cycles.
    batch.call(
        "pvonly: plans with 1, 3, 5 and no cycles",
        "pvonly",
        [starts([4]), 1, starts([2, 9, 15, 20, -1]), starts([])],
    )
    batch.call("pvonly: plans without cycles", "pvonly", [starts([]), starts([])])
    batch.call(
        "many: plans with 1 and 4 cycles",
        "many",
        [starts([3], [30]), starts([1, 9, 20, 40], [5, 5, -1, 47])],
    )

    heated = ks.scenario("heated")
    zero = np.zeros((2, heated.slots))
    minus = -zero
    load.call(
        "heated: heat 0.0 and -0.0", "heated", [{"thermal_heat_w": zero}, {"thermal_heat_w": minus}]
    )
    batch.call(
        "heated: heat 0.0 and -0.0", "heated", [{"thermal_heat_w": zero}, {"thermal_heat_w": minus}]
    )
    nan = zero.copy()
    nan[0, 3] = NAN
    load.call("heated: one plan with a NaN", "heated", [{"thermal_heat_w": nan}])
    load.call(
        "heated: two plans with the same NaN",
        "heated",
        [{"thermal_heat_w": nan}, {"thermal_heat_w": nan.copy()}],
    )
    load.call(
        "heated: heat of another shape",
        "heated",
        [{"thermal_heat_w": zero}, {"thermal_heat_w": np.zeros((2, 23))}],
    )
    load.call(
        "heated: heat with one dimension",
        "heated",
        [{"thermal_heat_w": zero}, {"thermal_heat_w": np.zeros(24)}],
    )
    outside = _random_plans("heated")[0].thermal_heat_w.copy()
    outside[0, 11] = 98765.4321
    beyond = {"thermal_heat_w": outside}
    load.call("heated: a heat outside of the table", "heated", [beyond, _again(beyond)])
    load.call("heated: the second plan has a heat outside of the table", "heated", [0, beyond])
    load.call(
        "heated: both plans have another heat outside of the table",
        "heated",
        [beyond, {"thermal_heat_w": outside * 2.0}],
    )
    batch.call("heated: a heat outside of the table, same heat", "heated", [beyond, _again(beyond)])
    batch.call("heated: the second plan has a heat outside of the table", "heated", [0, 1, beyond])
    wrong = {"battery_grid_charge": np.zeros((2, 2))}
    batch.call("heated: the second plan is wrong", "heated", [0, wrong, beyond])
    batch.call("many: the last plan is wrong", "many", [0, 1, {"vehicle_charge": np.zeros(3)}])
    held = {"battery_discharge_limit": np.zeros((1, 6))}
    batch.call("stalled: the battery does not discharge", "stalled", [held, _again(held)])
    batch.call("stalled: the second plan divides by zero", "stalled", [held, None, _again(held)])
    batch.call("tables: a plan", "tables", [None])
    batch.call("tables: no plan", "tables", [])
    batch.call("stepless: a plan", "stepless", [None])
    return [batch, load]


def _small_cases() -> list[Case]:
    state = Case(
        "kernel/simulate/initial_state",
        initial_state,
        "The state of charge at slot 0 of every problem of kernelscenarios (moment: an "
        "initial state above the maximum), and the two whose arrays cannot be built.",
    )
    thermal = Case(
        "kernel/simulate/initial_thermal_state",
        initial_thermal_state,
        "The thermal state at slot 0 of every valid problem of kernelscenarios.",
    )
    arguments = Case(
        "kernel/simulate/kernel_arguments",
        kernel_arguments,
        "What is given to the kernel for every problem of kernelscenarios (without the load "
        "table), with the base load and with another load.",
    )
    arrays = Case(
        "kernel/simulate/plan_arrays",
        plan_arrays,
        "The arrays of a plan as the kernel takes them: plans of the case plans, a plan with "
        "another count of cycles, and plans that are not valid.",
    )
    for name in ks.names():
        state.call(name, name)
        arguments.call(name, name)
    for name in ks.VALID:
        thermal.call(name, name)
    rng = np.random.default_rng(SEED + 1)
    arguments.call("many: another load", "many", rng.uniform(0.0, 2000.0, 48))
    arguments.call("heated: another load", "heated", rng.uniform(0.0, 2000.0, 24))
    arguments.call("tables: another load", "tables", np.zeros(6))
    arrays.call("many: plan 0", "many", 0)
    arrays.call("rough: plan 9", "rough", 9)
    arrays.call("heated: plan 1", "heated", 1)
    arrays.call("nothing: the idle plan", "nothing")
    arrays.call(
        "pvonly: five cycles",
        "pvonly",
        {"appliance_starts": np.array([[3, -1, 7, 99, -5]], dtype=np.int64)},
    )
    arrays.call("many: a plan of another shape", "many", {"battery_pv_charge": np.zeros((3, 4))})
    arrays.call("heated: no thermal heat", "heated", {"thermal_heat_w": np.zeros((0, 0))})
    arrays.call("tables: the idle plan", "tables")
    return [state, thermal, arguments, arrays]


def _thermal_from_case() -> Case:
    case = Case(
        "kernel/simulate/simulate_thermal_from",
        simulate_thermal_from,
        "Start slots far behind the horizon of the problem heated (24 slots), with a start "
        "state: the results would have 24 - start slots, and numpy refuses that number "
        "before anything else is looked at. Down to -2**63 it is a negative dimension, "
        "below that it is no dimension at all. Without a start state the start itself is "
        "refused first.",
    )
    start = initial_thermal_state_of(ks.scenario("heated"))
    case.call("slot 2**63 + 24: -2**63 slots, a negative dimension", "heated", start, 63, 24)
    case.call("slot 2**63 + 25: -2**63 - 1 slots, no dimension", "heated", start, 63, 25)
    case.call("slot 2**64 - 1: no dimension", "heated", start, 64, -1)
    case.call("slot 2**64 - 1 without a start state", "heated", None, 64, -1)
    return case


def _batch_starts_case() -> Case:
    case = Case(
        "kernel/simulate/simulate_batch_starts",
        simulate_batch_starts,
        "Idle plans of the problem bare (no appliance) whose appliance starts have no row "
        "and 2**59 columns, which is an array of numpy. A batch stacks the starts of its "
        "plans: two plans times 2**59 columns of 8 bytes are more bytes than 63 bits count "
        "(ValueError of numpy), although the stack has no element either. One plan fits.",
    )
    case.call("two plans, starts of shape (0, 2**59)", "bare", 2, 59)
    case.call("one plan, starts of shape (0, 2**59)", "bare", 1, 59)
    case.call("two plans, starts of shape (0, 2**58)", "bare", 2, 58)
    return case


def _thermal_cases(rng: np.random.Generator) -> list[Case]:
    run = Case(
        "kernel/simulate/simulate_thermal",
        simulate_thermal,
        "The thermal devices of the problems quarter, heated and rough with the heat of "
        "plans of the case plans: from slot 0, from a later slot with the state of an "
        "earlier run and with a given state, a start at and behind the end of the horizon, "
        "problems without thermal devices, and heat outside of the operating table (the "
        "message rounds the heat to one decimal). Then start states and heat plans of "
        "another shape than the problem: a start state without the entry of a device or "
        "with more, heat rows of one value, too short, missing, and a plan of three "
        "dimensions with a start state that fails first.",
    )
    for name in ("quarter", "heated", "rough"):
        for position in (0, 5, PLANS - 1):
            run.call(f"{name}: plan {position}", name, position)
    for name, position, slot in (("quarter", 4, 55), ("heated", 6, 1), ("rough", 7, 35)):
        problem = ks.scenario(name)
        whole = simulate_thermal_of(problem, _random_plans(name)[position])
        run.call(
            f"{name}: plan {position} from slot {slot}", name, position, slot, whole.state_at(slot)
        )
    heated = ks.scenario("heated")
    given = ThermalStart(
        tuple(
            unit.initial_temperature_c + rng.uniform(-3.0, 3.0, unit.states)
            for unit in heated.thermal
        ),
        (float(rng.uniform(0.0, 1.0)), float(rng.uniform(0.0, 1.0))),
    )
    run.call("heated: plan 2 from a given state at slot 0", "heated", 2, 0, given)
    run.call("heated: plan 2 from a given state at slot 13", "heated", 2, 13, given)
    run.call("heated: plan 2 from the end of the horizon", "heated", 2, 24, given)
    run.call("heated: no heat", "heated", np.zeros((2, 24)))
    run.call("many: no thermal device", "many", np.zeros((0, 48)))
    run.call(
        "many: no thermal device, from slot 20", "many", np.zeros((0, 48)), 20, ThermalStart((), ())
    )
    run.call("nothing: no thermal device and no slot", "nothing", np.zeros((0, 0)))
    run.call("heated: a later start without state", "heated", 0, 3)
    run.call("many: a later start without state", "many", np.zeros((0, 48)), 1)
    run.call("heated: a start behind the horizon", "heated", 0, 25, given)
    run.call(
        "many: a start behind the horizon", "many", np.zeros((0, 48)), 50, ThermalStart((), ())
    )
    base = _random_plans("heated")[0].thermal_heat_w
    top = float(heated.thermal[1].operating_heat_w[7].max())
    for device, slot, value in (
        (0, 0, 123456.789),
        (1, 7, top + 0.05),
        (1, 7, top + 0.25),
        (1, 7, top * 1.5),
        (1, 23, 1e22),
        (1, 23, 1.5e300),
        (0, 5, 99999.95),
        (0, 5, 1e16),
        (0, 5, 2.5e15 + 0.25),
        (1, 2, INF),
        (1, 2, NAN),
        (1, 2, -INF),
        (1, 2, -250.0),
        (1, 2, -0.04),
        (0, 9, 1e-6),
        (0, 9, 2e-5),
    ):
        heat = base.copy()
        heat[device, slot] = value
        run.call(
            f"heated: device {device} with the heat {value!r} W in slot {slot}", "heated", heat
        )
    heat = base.copy()
    heat[0, 20] = 1e9
    heat[1, 4] = 2e9
    run.call("heated: both devices with a heat outside of the table", "heated", heat)
    heat = base.copy()
    heat[1, 2] = 3e9
    run.call("heated: a heat outside of the table before the start", "heated", heat, 3, given)
    run.call("heated: a heat outside of the table at the start", "heated", heat, 2, given)
    # Start states and heat plans of another shape than the problem. The plan is not
    # validated here, so numpy and Python decide: a tuple without the entry of a device, a
    # heat row of one value (numpy repeats it, and only its slots are simulated), a row
    # that is too short, a plan without the row of a device.
    two = given.temperature_c
    run.call("heated: a start state without entries", "heated", 2, 0, ThermalStart((), ()))
    run.call("heated: a start state without shares", "heated", 2, 0, ThermalStart(two, ()))
    run.call(
        "heated: a start state of one device",
        "heated",
        2,
        0,
        ThermalStart(two[:1], given.share[:1]),
    )
    run.call(
        "heated: a start state with a third share",
        "heated",
        2,
        0,
        ThermalStart(two, (*given.share, 0.5)),
    )
    run.call(
        "heated: a start state with a third device",
        "heated",
        2,
        13,
        ThermalStart((*two, np.array([20.0, 21.0])), given.share),
    )
    run.call(
        "heated: a start state with one temperature less",
        "heated",
        2,
        0,
        ThermalStart((two[0][:-1], two[1]), given.share),
    )
    run.call("heated: heat rows of one value", "heated", base[:, :1].copy())
    run.call("heated: heat rows of one value from slot 1", "heated", base[:, :1].copy(), 1, given)
    run.call("heated: one heat value per device", "heated", base[:, 0].copy())
    run.call("heated: heat rows of 23 values", "heated", base[:, :23].copy())
    run.call(
        "heated: heat rows of 23 values from slot 22", "heated", base[:, :23].copy(), 22, given
    )
    run.call(
        "heated: heat rows of 23 values from slot 23", "heated", base[:, :23].copy(), 23, given
    )
    run.call("heated: heat rows without values", "heated", np.zeros((2, 0)))
    run.call("heated: one heat row for two devices", "heated", base[:1].copy())
    run.call("heated: no heat row", "heated", np.zeros((0, 24)))
    run.call("heated: a heat plan without dimensions", "heated", np.array(0.0))
    # A plan of three dimensions fails when the compiled function is called with its row
    # (not recorded: the text of numba names files of its installation). Before that call
    # Python reads the start state of the device, so a state without it fails first.
    cube = np.zeros((2, 24, 1))
    run.call(
        "heated: a heat plan of three dimensions, a start state without entries",
        "heated",
        cube,
        0,
        ThermalStart((), ()),
    )
    run.call(
        "heated: a heat plan of three dimensions, a start state without shares",
        "heated",
        cube,
        0,
        ThermalStart(two, ()),
    )
    run.call("heated: a heat plan of three dimensions without rows", "heated", cube[:0].copy())
    run.call(
        "heated: a start behind the horizon without heat rows",
        "heated",
        np.zeros((0, 24)),
        25,
        given,
    )

    load = Case(
        "kernel/simulate/thermal_load_wh",
        thermal_load_wh,
        "The electricity of thermal results of random energies: two devices from slot 0 and "
        "from later slots, nine and no devices, no slots. Then results of another length "
        "than the rest of the horizon.",
    )
    load.call("heated: two devices", "heated", 0, rng.uniform(0.0, 3000.0, (2, 24)))
    load.call("heated: two devices from slot 7", "heated", 7, rng.uniform(0.0, 3000.0, (2, 17)))
    load.call("heated: from the end of the horizon", "heated", 24, np.zeros((2, 0)))
    load.call("quarter: two devices", "quarter", 0, rng.uniform(0.0, 900.0, (2, 96)))
    load.call("rough: nine devices from slot 3", "rough", 3, rng.uniform(-50.0, 900.0, (9, 33)))
    load.call("rough: one device", "rough", 0, rng.uniform(0.0, 900.0, (1, 36)))
    load.call("many: no device", "many", 0, np.zeros((0, 48)))
    load.call("nothing: no slot", "nothing", 0, np.zeros((3, 0)))
    # Results of another length than the rest of the horizon: numpy repeats one value.
    load.call("heated: a result of one slot", "heated", 0, np.array([[1.5], [2.25]]))
    load.call("heated: a result of one slot from slot 20", "heated", 20, np.array([[1.5], [2.25]]))
    load.call("heated: a result of five slots", "heated", 0, np.ones((2, 5)))
    load.call("heated: a result of 25 slots", "heated", 0, np.ones((2, 25)))
    load.call("heated: a result without slots from slot 0", "heated", 0, np.zeros((2, 0)))
    load.call("heated: a start behind the horizon", "heated", 30, np.zeros((2, 0)))
    load.call("heated: one slot from a start behind the horizon", "heated", 30, np.ones((2, 1)))
    load.call("heated: two slots from a start behind the horizon", "heated", 30, np.ones((2, 2)))

    switched = Case(
        "kernel/simulate/started",
        started,
        "ThermalResult.started for random run shares with zeros and values around the run "
        "tolerance of 1e-5, with every initial share; no devices; no slots; more and fewer "
        "initial shares than devices.",
    )
    share = rng.uniform(0.0, 1.0, (4, 30))
    share[rng.random((4, 30)) < 0.45] = 0.0
    edge = rng.random((4, 30)) < 0.2
    share[edge] = rng.choice(
        [1e-5, 9.999999999999999e-06, 1.0000000000000003e-05, -0.5, NAN], int(edge.sum())
    )
    switched.call("four devices", (0.0, 1.0, 1e-5, 1.0000000000000003e-05), share)
    switched.call("an initial share that is NaN", (NAN,), share[:1].copy())
    switched.call("one slot", (0.0, 0.3), np.array([[0.5], [0.5]]))
    switched.call("no device", (), np.zeros((0, 6)))
    switched.call("no slot", (0.0, 1.0), np.zeros((2, 0)))
    # simulate_thermal hands on the shares of its start state, however many they are.
    switched.call("three initial shares for two devices", (0.0, 1.0, 0.0), np.ones((2, 3)))
    switched.call("one initial share for two devices", (0.0,), np.ones((2, 3)))
    switched.call("no initial share for two devices", (), np.ones((2, 3)))
    switched.call("three initial shares, no slot", (0.0, 1.0, 0.0), np.zeros((2, 0)))
    switched.call("an initial share for no device", (0.0,), np.zeros((0, 3)))

    state = Case(
        "kernel/simulate/state_at",
        state_at,
        "ThermalResult.state_at on a result of two devices (two and three temperatures) "
        "over the slots 4 to 8: every slot from 4 to 9, and the slots outside of it; more "
        "and fewer initial shares than devices.",
    )
    temperatures = (rng.uniform(15.0, 25.0, (6, 2)), rng.uniform(15.0, 25.0, (6, 3)))
    share = rng.uniform(0.0, 1.0, (2, 5))
    initial = (float(rng.uniform(0.0, 1.0)), float(rng.uniform(0.0, 1.0)))
    for slot in (4, 5, 6, 8, 9, 10, 3, 0, 1000):
        state.call(f"slot {slot}", 4, temperatures, share, initial, slot)
    state.call("no device", 2, (), np.zeros((0, 3)), (), 4)
    state.call(
        "no slot: the start", 7, (rng.uniform(15.0, 25.0, (1, 2)),), np.zeros((1, 0)), (0.25,), 7
    )
    state.call(
        "no slot: the slot behind",
        7,
        (rng.uniform(15.0, 25.0, (1, 2)),),
        np.zeros((1, 0)),
        (0.25,),
        8,
    )
    pair = (np.zeros((4, 2)), np.zeros((4, 3)))
    spare = np.full((2, 3), 0.5)
    state.call("one initial share for two devices: the start", 4, pair, spare, (0.25,), 4)
    state.call("one initial share for two devices: a later slot", 4, pair, spare, (0.25,), 5)
    state.call("one initial share for two devices: outside", 4, pair, spare, (0.25,), 3)
    state.call(
        "three initial shares for two devices: the start", 4, pair, spare, (0.1, 0.2, 0.3), 4
    )
    return [run, load, switched, state]


def record() -> list[Case]:
    """Record the cases of ``optimization/kernel/simulate.py``."""
    rng = np.random.default_rng(SEED + 2)
    return [
        _plans_case(),
        _simulate_case(rng),
        _each_case(),
        *_batch_cases(),
        *_small_cases(),
        *_thermal_cases(rng),
        _thermal_from_case(),
        _batch_starts_case(),
    ]
