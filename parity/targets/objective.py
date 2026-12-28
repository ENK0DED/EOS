"""Golden cases of ``akkudoktoreos.optimization.objective``.

The cases of ``Objective`` name their problem and settings (``objectivescenarios``): the
problems are ``kernel/problem/scenario`` and ``objective/objective/problem``, the settings
``objective/objective/settings``, the plans ``kernel/simulate/plans`` by position.

- ``objective_state``: what the constructor prepares (battery and vehicle columns, value
  segments, reserve, terminal value curve with what the lookahead left behind, heat values,
  best uncovered prices), and the errors of the constructor.
- ``evaluate``, ``evaluate_batch``, ``evaluate_each``, ``evaluate_plans``: the parts of the
  objective of simulated plans, from slot 0 and from later slots, one by one and as a batch.
- One case per accessor, on every setup, with an index behind the devices.
- The compiled functions directly: ``stored_energy_value``, ``comfort_slot_cost``,
  ``thermal_comfort_cost``, ``heat_shortfall_eur``, ``best_uncovered_prices``,
  ``break_even_unit_cost``, ``held_full_charge_soc``, ``objective_parts``; and
  ``value_segments``, ``heat_value_per_wh`` and the dataclasses with their defaults.
- ``expected_slot_electric_w``, ``expected_electric_w``: the electricity a heat pump is expected
  to draw, for the devices of the problems and for devices that must not run.
"""

from dataclasses import replace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.models.storage import StorageParams
from akkudoktoreos.optimization import objective as ob
from akkudoktoreos.optimization.kernel.selfconsumption import load_table
from akkudoktoreos.optimization.kernel.simulate import (
    _kernel_arguments,
    _plan_arrays,
    initial_state,
    shared_thermal_load,
    simulate,
    simulate_thermal,
)
from akkudoktoreos.optimization.terminalvalue import ValueCurve
from parity.case import Case
from parity.targets import objectivescenarios as osc

SEED = 20261231
SWEEP = 400
NAN = float("nan")
INF = float("inf")


def problem(name: str) -> Any:
    """Return a problem of ``objectivescenarios`` by name."""
    return osc.problem(name)


def settings(name: str, problem_name: str) -> Any:
    """Return settings of ``objectivescenarios`` by name for a problem."""
    return osc.settings(name, problem_name)


def curve_fields(curve: ValueCurve) -> dict[str, Any]:
    """Return a value curve as a dict; of its trace all but the load table.

    The load table of the trace is that of the kernel (``kernel/selfconsumption/load_table``);
    ``load_table`` says whether the trace holds those very arrays.
    """
    trace = curve.trace
    fields: dict[str, Any] = {
        "energy_wh": curve.energy_wh,
        "value_eur": curve.value_eur,
        "operating_eur": curve.operating_eur,
        "continuation_eur": curve.continuation_eur,
        "clamp_at_zero": curve.clamp_at_zero,
        "residual_energy_wh": curve.residual_energy_wh,
        "empty": curve.empty,
        "trace": None,
    }
    if trace is not None:
        fields["trace"] = {
            "arrays": list(trace.arrays),
            "states": trace.states,
            "value_table": trace.value_table,
            "actions": trace.actions,
            "constants": trace.constants,
            "kernel_args": list(trace.kernel_args[3:]),
            "load_table": all(a is b for a, b in zip(trace.kernel_args[:3], load_table())),
            "capacity_wh": trace.capacity_wh,
            "min_soc_wh": trace.min_soc_wh,
            "conversion": trace.conversion,
            "slot_duration_h": trace.slot_duration_h,
            "import_excess_eur_per_wh": trace.import_excess_eur_per_wh,
        }
    return fields


def objective_state(problem: str, settings: str) -> dict[str, Any]:
    """Build an ``Objective`` and return what its constructor prepared."""
    built = ob.Objective(osc.problem(problem), osc.settings(settings, problem))
    return {
        "battery_columns": built._battery_columns,
        "has_full_charge": built._has_full_charge,
        "reserve_pct": built._reserve_pct,
        "vehicle_columns": built._vehicle_columns,
        "vehicle_segments": list(built._vehicle_segments),
        "vehicle_values": built._vehicle_values,
        "curve": curve_fields(built.curve),
        "heat_value": list(built._heat_value),
        "break_even_best": built._break_even_best,
    }


def _reshaped(result: Any, reshape: str) -> Any:
    """Return a simulation result with a state of charge of another shape."""
    vehicles = result.vehicle_soc_pct
    changed = {
        "soc of one value": {"soc_pct": np.zeros(1)},
        "soc of no dimension": {"soc_pct": np.zeros(())},
        "soc with a leading axis": {"soc_pct": result.soc_pct[None]},
        "vehicle soc of one dimension": {
            "vehicle_soc_pct": vehicles[0].copy()
            if len(vehicles)
            else np.full(vehicles.shape[1], 50.0)
        },
        "vehicle soc with a leading axis of 2": {"vehicle_soc_pct": np.stack([vehicles, vehicles])},
        "vehicle soc of no dimension": {"vehicle_soc_pct": np.full((), 40.0)},
    }[reshape]
    return replace(result, **changed)


def evaluate(
    problem: str,
    settings: str,
    plan: Optional[int],
    start_slot: int = 0,
    history: bool = True,
    reshape: str = "",
) -> ob.ObjectiveBreakdown:
    """Simulate a plan and call ``Objective.evaluate`` on the result.

    A later ``start_slot`` simulates from there with the state of charge (and thermal state)
    a run from slot 0 reached there; ``history`` passes that run's state of charge of the
    slots before as ``earlier_soc_pct``. ``reshape`` (from slot 0) replaces the state of
    charge of the result by one of another shape (see ``_reshaped``).
    """
    task = osc.problem(problem)
    objective = osc.objective(problem, settings)
    chosen = osc.plan(problem, plan)
    if start_slot == 0:
        result = simulate(task, chosen)
        return objective.evaluate(chosen, _reshaped(result, reshape) if reshape else result)
    full = simulate(task, chosen)
    soc = full.final_soc_wh if start_slot == task.slots else full.soc_wh[:, start_slot]
    thermal = None if full.thermal is None else full.thermal.state_at(start_slot)
    result = simulate(task, chosen, start_slot, soc.copy(), thermal)
    earlier = full.soc_pct[:, :start_slot].copy() if history else None
    return objective.evaluate(chosen, result, earlier)


def _plans(problem: str, plans: list[Optional[int]], shared_heat: bool) -> list[Any]:
    chosen = [osc.plan(problem, choice).copy() for choice in plans]
    if shared_heat:
        for one in chosen[1:]:
            one.thermal_heat_w = chosen[0].thermal_heat_w.copy()
    return chosen


def evaluate_batch(
    problem: str, settings: str, plans: list[Optional[int]], shared_heat: bool = False
) -> ob.ObjectiveBatch:
    """Call ``Objective.evaluate_batch`` on plans by position.

    With ``shared_heat`` all plans take the heat plan of the first.
    """
    return osc.objective(problem, settings).evaluate_batch(_plans(problem, plans, shared_heat))


def evaluate_each(
    problem: str, settings: str, plans: list[Optional[int]], shared_heat: bool = False
) -> ob.ObjectiveBatch:
    """Call ``Objective._evaluate_each`` on plans by position."""
    return osc.objective(problem, settings)._evaluate_each(_plans(problem, plans, shared_heat))


def evaluate_plans(
    problem: str, settings: str, plans: list[Optional[int]], variant: str = "plain"
) -> np.ndarray:
    """Call ``evaluate_plans`` with the arguments ``Objective.evaluate_batch`` builds.

    The plans share the heat plan of the first. The parts array starts as 0.25 everywhere,
    which the function overwrites; it is returned. ``variant`` changes one argument:
    ``"flat s_tables"`` passes storage tables of one dimension, ``"scalar s_fields"``
    storage scalars of none, ``"pv trailing"`` PV charge permissions with a fourth dimension
    of length 1, ``"pv of two dimensions"`` PV charge permissions of shape (1, 1),
    ``"parts width 2"`` and ``"parts width 0"`` a parts array with a third dimension of that
    length.
    """
    task = osc.problem(problem)
    objective = osc.objective(problem, settings)
    chosen = _plans(problem, plans, True)
    arrays = [_plan_arrays(task, one) for one in chosen]
    count = len(chosen)
    cycles = max((a[5].shape[1] for a in arrays), default=1)

    def stack(position: int, rows: int) -> np.ndarray:
        if count == 0:
            return np.zeros((0, rows, task.slots))
        return np.ascontiguousarray(np.stack([a[position] for a in arrays]))

    starts = np.full((count, len(task.appliances), max(cycles, 1)), -1, dtype=np.int64)
    for position, plan_arrays in enumerate(arrays):
        starts[position, :, : plan_arrays[5].shape[1]] = plan_arrays[5]
    width = {"parts width 2": (2,), "parts width 0": (0,)}.get(variant, ())
    parts = np.full((count, ob.N_PARTS, *width), 0.25)
    load = shared_thermal_load(task, chosen)
    battery_columns, vehicle_columns, best, curve_x, curve_y, clamp, *rest = (
        objective._parts_arguments()
    )
    batteries = len(task.batteries)
    kernel = list(_kernel_arguments(task, load))
    if variant == "flat s_tables":
        kernel[9] = np.zeros(1)
    elif variant == "scalar s_fields":
        kernel[8] = np.zeros(())
    pv_charge = stack(2, batteries)
    if variant == "pv trailing":
        pv_charge = pv_charge[..., None]
    elif variant == "pv of two dimensions":
        pv_charge = np.zeros((1, 1))
    call: tuple[Any, ...] = (
        initial_state(task), *kernel, stack(0, batteries),
        stack(1, batteries),
        pv_charge,
        stack(3, batteries),
        stack(4, len(task.vehicles)), starts, battery_columns, vehicle_columns, best, curve_x,
        curve_y, clamp, *rest, parts,
    )  # fmt: skip
    ob.evaluate_plans(*call)
    return parts


def terminal_energy_wh(problem: str, settings: str, final_soc_wh: np.ndarray) -> float:
    """Call ``Objective.terminal_energy_wh``."""
    return osc.objective(problem, settings).terminal_energy_wh(final_soc_wh)


def terminal_credit(problem: str, settings: str, final_soc_wh: np.ndarray) -> float:
    """Call ``Objective.terminal_credit``."""
    return osc.objective(problem, settings).terminal_credit(final_soc_wh)


def terminal_credit_many(problem: str, settings: str, final_soc_wh: np.ndarray) -> np.ndarray:
    """Call ``Objective.terminal_credit_many``."""
    return osc.objective(problem, settings).terminal_credit_many(final_soc_wh)


def heat_value_per_wh_of_device(problem: str, settings: str, device: int) -> float:
    """Call the method ``Objective.heat_value_per_wh``."""
    return osc.objective(problem, settings).heat_value_per_wh(device)


def thermal_terminal_eur(
    problem: str, settings: str, device: int, final_temperature_c: np.ndarray
) -> float:
    """Call ``Objective.thermal_terminal_eur``."""
    return osc.objective(problem, settings).thermal_terminal_eur(device, final_temperature_c)


def thermal_prices(problem: str, settings: str) -> tuple[float, float]:
    """Call ``Objective.thermal_prices``."""
    return osc.objective(problem, settings).thermal_prices()


def thermal_penalties(problem: str, settings: str, plan: Optional[int]) -> tuple:
    """Call ``Objective.thermal_penalties`` on the thermal simulation of a plan."""
    task = osc.problem(problem)
    thermal = simulate_thermal(task, osc.plan(problem, plan))
    return osc.objective(problem, settings).thermal_penalties(thermal)


def break_even_cost_per_level(problem: str, settings: str, battery: int) -> np.ndarray:
    """Call ``Objective.break_even_cost_per_level``."""
    return osc.objective(problem, settings).break_even_cost_per_level(battery)


def full_charge_target(problem: str, settings: str, battery: int) -> Any:
    """Call ``Objective.full_charge_target``."""
    return osc.objective(problem, settings).full_charge_target(battery)


def has_reserve(problem: str, settings: str) -> bool:
    """Read ``Objective.has_reserve``."""
    return osc.objective(problem, settings).has_reserve


def reserve_wh(problem: str, settings: str, battery: int) -> np.ndarray:
    """Call ``Objective.reserve_wh``."""
    return osc.objective(problem, settings).reserve_wh(battery)


def reserve_miss_per_wh(problem: str, settings: str, battery: int) -> float:
    """Call ``Objective.reserve_miss_per_wh``."""
    return osc.objective(problem, settings).reserve_miss_per_wh(battery)


def full_charge_window(problem: str, settings: str, battery: int) -> int:
    """Call ``Objective.full_charge_window``."""
    return osc.objective(problem, settings).full_charge_window(battery)


def vehicle_target(problem: str, settings: str, vehicle: int) -> Any:
    """Call ``Objective.vehicle_target``."""
    return osc.objective(problem, settings).vehicle_target(vehicle)


def vehicle_value(problem: str, settings: str, vehicle: int) -> np.ndarray:
    """Call ``Objective.vehicle_value``."""
    return osc.objective(problem, settings).vehicle_value(vehicle)


def vehicle_deadline(problem: str, settings: str, vehicle: int) -> Optional[int]:
    """Call ``Objective.vehicle_deadline``."""
    return osc.objective(problem, settings).vehicle_deadline(vehicle)


def large_deadlines(problem: str, deadline: int) -> dict[str, Any]:
    """Read the int accessors of ``Objective`` for targets of one deadline on every device.

    Every battery has a full charge target of 100 % with ``deadline`` as deadline and hold,
    every vehicle a target of 110 % by ``deadline``; the accessors read them back for device
    0 from float columns. The ints are written as their decimal text: from 2^63 on the codec
    cannot write them.
    """
    task = osc.problem(problem)
    built = ob.Objective(
        task,
        ob.ObjectiveSettings(
            full_charge_targets=(ob.FullChargeTarget(100.0, deadline, deadline),)
            * len(task.batteries),
            vehicle_targets=(ob.VehicleTarget(110.0, deadline),) * len(task.vehicles),
        ),
    )

    def text(value: Optional[int]) -> Optional[str]:
        return None if value is None else str(value)

    full = built.full_charge_target(0)
    vehicle = built.vehicle_target(0)
    return {
        "full_charge_target": None if full is None else [full[0], text(full[1])],
        "full_charge_window": text(built.full_charge_window(0)),
        "vehicle_target": None if vehicle is None else [vehicle[0], text(vehicle[1])],
        "vehicle_deadline": text(built.vehicle_deadline(0)),
    }


def large_index(problem: str, settings: str, accessor: str, index: str) -> Any:
    """Call an accessor of ``Objective`` with the int of the decimal text ``index``.

    The codec writes ints of 64 bits only; the index is passed as its text.
    ``thermal_terminal_eur`` gets final temperatures of 20 °C.
    """
    built = osc.objective(problem, settings)
    if accessor == "thermal_terminal_eur":
        return built.thermal_terminal_eur(int(index), np.full(2, 20.0))
    return getattr(built, accessor)(int(index))


def curve(problem: str, settings: str) -> dict[str, Any]:
    """Read ``Objective.curve``."""
    return curve_fields(osc.objective(problem, settings).curve)


def heat_value_per_wh(
    problem: str, device: int, scale: float, slot_duration_h: Optional[float] = None
) -> float:
    """Call the module function ``heat_value_per_wh`` on a thermal device of a problem.

    ``slot_duration_h`` replaces the slot duration of the problem (the thermal device keeps
    its own).
    """
    task = osc.problem(problem)
    if slot_duration_h is not None:
        task = replace(task, slot_duration_h=slot_duration_h)
    return ob.heat_value_per_wh(task.thermal[device], task, scale)


def expected_slot_electric_w(
    problem: str, device: int, heat_w: Optional[np.ndarray] = None
) -> np.ndarray:
    """Call ``expected_slot_electric_w`` on a thermal device of a problem.

    Without ``heat_w`` with the heat the constructor of ``Objective`` takes: the heat expected
    per slot of the device or, if it has none, the heat expected after the horizon in every
    slot.
    """
    unit = osc.problem(problem).thermal[device]
    if heat_w is None:
        heat_w = unit.expected_slot_heat_w
        if heat_w is None:
            heat_w = np.full(unit.slots, unit.expected_heat_w)
    return ob.expected_slot_electric_w(unit, heat_w)


def expected_electric_w(problem: str, device: int) -> float:
    """Call ``expected_electric_w`` on a thermal device of a problem."""
    return ob.expected_electric_w(osc.problem(problem).thermal[device])


def _barred(first: int) -> Any:
    """Return the first device of ``slotheat`` (30 hours), barred from a slot on."""
    unit = osc.problem("slotheat").thermal[0]
    blocked = np.arange(unit.slots) >= first
    return replace(unit, blocked=blocked)


def expected_electric_w_barred(first: int) -> float:
    """Call ``expected_electric_w`` on a device that must not run from a slot on."""
    return ob.expected_electric_w(_barred(first))


def barred_device(first: int) -> Any:
    """Return the device of ``expected_electric_w_barred``."""
    return _barred(first)


def stored_energy_value_each(segments: np.ndarray, energy_wh: np.ndarray) -> np.ndarray:
    """Call ``stored_energy_value`` once per energy."""
    return np.array([ob.stored_energy_value(segments, float(e)) for e in energy_wh])


def comfort_slot_cost_each(
    room: np.ndarray,
    low: np.ndarray,
    high: np.ndarray,
    protection: np.ndarray,
    hours: np.ndarray,
    comfort_price: np.ndarray,
    protection_price: np.ndarray,
) -> np.ndarray:
    """Call ``comfort_slot_cost`` once per element."""
    return np.array(
        [
            ob.comfort_slot_cost(*(float(v) for v in values))
            for values in zip(room, low, high, protection, hours, comfort_price, protection_price)
        ]
    )


def break_even_unit_cost_each(
    battery_columns: np.ndarray,
    battery: np.ndarray,
    charge_price: np.ndarray,
    best_uncovered: np.ndarray,
    slot_hours: np.ndarray,
    break_even_factor: float,
) -> np.ndarray:
    """Call ``break_even_unit_cost`` once per element."""
    return np.array(
        [
            ob.break_even_unit_cost(
                battery_columns, int(b), float(p), float(u), float(h), break_even_factor
            )
            for b, p, u, h in zip(battery, charge_price, best_uncovered, slot_hours)
        ]
    )


def _setups_cases() -> list[Case]:
    problems = Case(
        "objective/objective/problem",
        problem,
        "The problems with a tail of objectivescenarios: a problem of kernelscenarios with 24 "
        "slots of random tail forecasts, one of them with a first tail load of -0.0 (the "
        "others are kernel/problem/scenario).",
    )
    for name in (*osc.tailed(), *osc.SIGNED):
        problems.call(name, name)
    chosen = Case(
        "objective/objective/settings",
        settings,
        "The settings of objectivescenarios for each setup of the objective cases, and the "
        "ones the constructor refuses.",
    )
    for problem_name, settings_name in (*osc.SETUPS, *osc.CONSTRUCTED, *osc.REFUSED):
        chosen.call(f"{problem_name}: {settings_name}", settings_name, problem_name)
    return [problems, chosen]


def _state_case() -> Case:
    case = Case(
        "objective/objective/objective_state",
        objective_state,
        "What Objective.__init__ prepares for every setup, and its errors (one target too many).",
    )
    for problem_name, settings_name in (*osc.SETUPS, *osc.CONSTRUCTED, *osc.REFUSED):
        case.call(f"{problem_name}: {settings_name}", problem_name, settings_name)
    return case


def _evaluate_cases() -> list[Case]:
    single = Case(
        "objective/objective/evaluate",
        evaluate,
        "Objective.evaluate on the result of simulate: the idle plan and random plans of every "
        "setup from slot 0, and from later slots with and without the earlier states (not "
        "from the last slot where a vehicle is judged before it: reads_an_empty_run).",
    )
    batch = Case(
        "objective/objective/evaluate_batch",
        evaluate_batch,
        "Objective.evaluate_batch: all ten plans (the plans with different heat plans take "
        "the path of _evaluate_each), the same with one shared heat plan, no plan, one plan.",
    )
    each = Case(
        "objective/objective/evaluate_each",
        evaluate_each,
        "Objective._evaluate_each on all ten plans of every setup.",
    )
    plans = Case(
        "objective/objective/evaluate_plans",
        evaluate_plans,
        "evaluate_plans with the arguments of evaluate_batch (one shared heat plan), parts "
        "filled with 0.25 before.",
    )
    every: list[Optional[int]] = list(range(10))
    for problem_name, settings_name in osc.SETUPS:
        label = f"{problem_name}: {settings_name}"
        slots = osc.problem(problem_name).slots
        for plan in (None, 0, 3, 8, 9):
            single.call(f"{label}, plan {plan}", problem_name, settings_name, plan)
        for start in sorted({1, slots // 2, slots} - {0}):
            if start > slots or reads_an_empty_run(problem_name, settings_name, start):
                continue
            single.call(f"{label}, plan 2 from {start}", problem_name, settings_name, 2, start)
            single.call(
                f"{label}, plan 9 from {start}, no history",
                problem_name,
                settings_name,
                9,
                start,
                False,
            )
        if (problem_name, settings_name) in (("house", "fixed"), ("many", "targets")):
            # numpy's assignment of the states into the stacked array: a missing axis
            # broadcasts, leading axes of length 1 are dropped; shape[1] of fewer axes fails.
            for reshape in (
                "soc of one value",
                "soc of no dimension",
                "soc with a leading axis",
                "vehicle soc of one dimension",
                "vehicle soc with a leading axis of 2",
                "vehicle soc of no dimension",
            ):
                single.call(
                    f"{label}, plan 0, {reshape}", problem_name, settings_name, 0, 0, True, reshape
                )
        batch.call(f"{label}, all plans", problem_name, settings_name, every)
        batch.call(f"{label}, shared heat", problem_name, settings_name, every, True)
        batch.call(f"{label}, no plan", problem_name, settings_name, [])
        batch.call(f"{label}, idle plan", problem_name, settings_name, [None])
        each.call(f"{label}, all plans", problem_name, settings_name, every)
        plans.call(f"{label}, all plans", problem_name, settings_name, every)
    plans.call("house: fixed, no plan", "house", "fixed", [])
    # numba compiles the nested kernel before the function runs: also without plans.
    for variant in ("flat s_tables", "scalar s_fields"):
        plans.call(f"house: fixed, no plan, {variant}", "house", "fixed", [], variant)
        plans.call(f"house: fixed, plan 0, {variant}", "house", "fixed", [0], variant)
    # A plan array of two dimensions, checked before the loop over no plan.
    plans.call(
        "house: fixed, no plan, pv of two dimensions", "house", "fixed", [], "pv of two dimensions"
    )
    # More dimensions than the callers of EOS pass: numba takes a permission of one element
    # as that element and writes each part to every element of its part of the row.
    for variant in ("pv trailing", "parts width 2", "parts width 0"):
        for problem_name, settings_name in (("house", "fixed"), ("many", "targets")):
            plans.call(
                f"{problem_name}: {settings_name}, plans 0 and 3, {variant}",
                problem_name,
                settings_name,
                [0, 3],
                variant,
            )
    return [single, batch, each, plans]


def reads_an_empty_run(problem_name: str, settings_name: str, start_slot: int) -> bool:
    """Whether ``evaluate`` from ``start_slot`` reads outside the state of charge of the run.

    From the last slot the run has no slot. A vehicle whose deadline lies before it (active,
    or valued by value segments) makes the compiled ``objective_parts`` read
    ``soc_pct[storage, 0]`` of the empty array: what it finds there is not defined, and the
    port reports it (``rust/crates/eos-objective/tests/undefined.rs``).
    """
    task = osc.problem(problem_name)
    if start_slot < task.slots:
        return False
    objective = osc.objective(problem_name, settings_name)
    columns = objective._vehicle_columns
    valued = objective._vehicle_values.shape[1] > 0
    return any(
        (valued or columns[vehicle, ob.V_ACTIVE] != 0.0)
        and 0 <= int(columns[vehicle, ob.V_DEADLINE]) < task.slots
        for vehicle in range(columns.shape[0])
    )


# The setups whose curve the case ``curve`` records (``objective_state`` holds all).
_CURVES = (("house", "none"), ("house", "auto"), ("house+tail", "lookahead"), ("flat", "default"))


def _accessor_cases(rng: np.random.Generator) -> list[Case]:
    cases = []

    def case(function: Any, description: str) -> Case:
        made = Case(f"objective/objective/{function.__name__}", function, description)
        cases.append(made)
        return made

    energy = case(terminal_energy_wh, "Objective.terminal_energy_wh of random final states.")
    credit = case(terminal_credit, "Objective.terminal_credit of random final states.")
    many = case(
        terminal_credit_many,
        "Objective.terminal_credit_many of random final states of one, two and three "
        "dimensions, with fewer columns than batteries (numpy broadcasts one column, and to "
        "one battery any number).",
    )
    heat = case(heat_value_per_wh_of_device, "The method Objective.heat_value_per_wh.")
    shortfall = case(
        thermal_terminal_eur, "Objective.thermal_terminal_eur of random final temperatures."
    )
    prices = case(thermal_prices, "Objective.thermal_prices.")
    penalties = case(thermal_penalties, "Objective.thermal_penalties of thermal simulations.")
    break_even = case(break_even_cost_per_level, "Objective.break_even_cost_per_level.")
    full = case(full_charge_target, "Objective.full_charge_target.")
    reserve = case(has_reserve, "Objective.has_reserve.")
    reserve_energy = case(reserve_wh, "Objective.reserve_wh.")
    reserve_miss = case(reserve_miss_per_wh, "Objective.reserve_miss_per_wh.")
    window = case(full_charge_window, "Objective.full_charge_window.")
    target = case(vehicle_target, "Objective.vehicle_target.")
    value = case(vehicle_value, "Objective.vehicle_value.")
    deadline = case(vehicle_deadline, "Objective.vehicle_deadline.")
    curves = case(curve, f"Objective.curve of the setups {_CURVES}.")
    large = case(
        large_deadlines,
        "The int accessors of Objective for deadlines and holds at the ends of 64 bits and "
        "beyond 2^53, which the float columns round (2^63 - 1 reads back as 2^63).",
    )
    for given in (2**63 - 1, -(2**63), 2**53 + 1, 2**62 + 2**9 + 1):
        large.call(f"many+tail, {given}", "many+tail", given)
    indices = case(
        large_index,
        "Accessors of Objective that index a tuple, with indices at and beyond 2^63 - 1: "
        "a Python index beyond 64 bits has its own IndexError.",
    )
    for accessor in (
        "vehicle_value",
        "heat_value_per_wh",
        "thermal_terminal_eur",
        "reserve_wh",
        "reserve_miss_per_wh",
    ):
        for index in (2**63 - 1, 2**63, 2**64 - 1):
            indices.call(
                f"heated: thermal, {accessor}, {index}", "heated", "thermal", accessor, str(index)
            )
            indices.call(
                f"many: targets, {accessor}, {index}", "many", "targets", accessor, str(index)
            )
    for problem_name, settings_name in osc.SETUPS:
        label = f"{problem_name}: {settings_name}"
        task = osc.problem(problem_name)
        storages = len(task.batteries) + len(task.vehicles)
        capacity = np.array([s.capacity_wh for s in task.batteries + task.vehicles])
        final = rng.uniform(-0.1, 1.1, storages) * capacity
        energy.call(label, problem_name, settings_name, final)
        credit.call(label, problem_name, settings_name, final)
        many.call(f"{label}, one", problem_name, settings_name, final.copy())
        many.call(
            f"{label}, two",
            problem_name,
            settings_name,
            rng.uniform(-0.1, 1.1, (7, storages)) * capacity,
        )
        many.call(
            f"{label}, three",
            problem_name,
            settings_name,
            rng.uniform(-0.1, 1.1, (2, 3, storages)) * capacity,
        )
        many.call(
            f"{label}, one column", problem_name, settings_name, rng.uniform(0.0, 9000.0, (4, 1))
        )
        # A last axis of no or two values: of one battery it broadcasts (no value sums to
        # 0), of more the error of numpy.
        many.call(f"{label}, no column", problem_name, settings_name, np.zeros((2, 0)))
        many.call(f"{label}, two columns", problem_name, settings_name, np.full((2, 2), 1500.0))
        prices.call(label, problem_name, settings_name)
        reserve.call(label, problem_name, settings_name)
        if (problem_name, settings_name) in _CURVES:
            curves.call(label, problem_name, settings_name)
        for device in range(len(task.thermal) + 1):
            heat.call(f"{label}, device {device}", problem_name, settings_name, device)
            states = task.thermal[device].states if device < len(task.thermal) else 2
            reference = (
                task.thermal[device].reference_temperature_c
                if device < len(task.thermal)
                else np.full(2, 20.0)
            )
            temperatures = reference + rng.uniform(-3.0, 1.0, states)
            shortfall.call(
                f"{label}, device {device}", problem_name, settings_name, device, temperatures
            )
        if task.thermal:
            for plan in (None, 1, 9):
                penalties.call(f"{label}, plan {plan}", problem_name, settings_name, plan)
        for battery in range(len(task.batteries) + 1):
            text = f"{label}, battery {battery}"
            if battery < len(task.batteries):
                break_even.call(text, problem_name, settings_name, battery)
            full.call(text, problem_name, settings_name, battery)
            reserve_energy.call(text, problem_name, settings_name, battery)
            reserve_miss.call(text, problem_name, settings_name, battery)
            window.call(text, problem_name, settings_name, battery)
        for vehicle in range(len(task.vehicles) + 1):
            text = f"{label}, vehicle {vehicle}"
            target.call(text, problem_name, settings_name, vehicle)
            value.call(text, problem_name, settings_name, vehicle)
            deadline.call(text, problem_name, settings_name, vehicle)
    return cases


_CLASSES = {
    "TerminalValueSettings": ob.TerminalValueSettings,
    "ThermalObjectiveSettings": ob.ThermalObjectiveSettings,
    "VehicleTarget": ob.VehicleTarget,
    "FullChargeTarget": ob.FullChargeTarget,
    "ObjectiveSettings": ob.ObjectiveSettings,
    "ObjectiveBreakdown": ob.ObjectiveBreakdown,
    "ObjectiveBatch": ob.ObjectiveBatch,
    "ValueCurve": ValueCurve,
}


def defaults(name: str, args: tuple) -> Any:
    """Build the dataclass of the given name from the given (required) arguments."""
    return _CLASSES[name](*args)


def settings_equal(changes: dict[str, Any], in_objective: bool) -> bool:
    """Compare ``TerminalValueSettings()`` with the default settings plus ``changes``.

    ``in_objective`` compares the ``ObjectiveSettings`` that hold them instead.
    """
    changed = ob.TerminalValueSettings(**changes)
    if in_objective:
        return ob.ObjectiveSettings() == ob.ObjectiveSettings(terminal_value=changed)
    return ob.TerminalValueSettings() == changed


def _dataclass_cases() -> list[Case]:
    case = Case(
        "objective/objective/defaults",
        defaults,
        "The dataclasses of objective.py (and ValueCurve) built from their required arguments "
        "only: their defaults.",
    )
    for name, args in (
        ("TerminalValueSettings", ()),
        ("ThermalObjectiveSettings", ()),
        ("VehicleTarget", (55.5,)),
        ("FullChargeTarget", (97.5, 12)),
        ("ObjectiveSettings", ()),
        ("ObjectiveBreakdown", (1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5)),
        ("ObjectiveBatch", tuple(np.full(2, 0.5 + v) for v in range(7))),
        ("ValueCurve", ()),
    ):
        case.call(name, name, args)
    equal = Case(
        "objective/objective/settings_equal",
        settings_equal,
        "== of TerminalValueSettings and of the ObjectiveSettings holding them: the two "
        "appliance estimates do not take part (compare=False).",
    )
    for label, changes in (
        ("an estimate of the tail", {"appliance_estimate_tail_wh": np.array([1.0])}),
        ("an estimate of the window", {"appliance_estimate_window_wh": np.array([2.0, 3.0])}),
        (
            "both estimates",
            {
                "appliance_estimate_window_wh": np.array([2.0]),
                "appliance_estimate_tail_wh": np.array([1.0]),
            },
        ),
        ("another window", {"window_slots": 95}),
        (
            "another window and an estimate",
            {"window_slots": 95, "appliance_estimate_tail_wh": np.array([1.0])},
        ),
        ("no change", {}),
        # Each other field takes part.
        ("mode AUTO", {"mode": "AUTO"}),
        ("another fixed price", {"fixed_price_per_wh": 2e-4}),
        ("lookahead", {"lookahead": True}),
        ("other charge rates", {"tail_charge_rates": (0.5,)}),
        ("other export rates", {"tail_export_rates": (0.5,)}),
        ("PV charge not switchable", {"tail_pv_charge_switchable": False}),
    ):
        for in_objective in (False, True):
            where = ", in ObjectiveSettings" if in_objective else ""
            equal.call(f"{label}{where}", changes, in_objective)
    return [case, equal]


def _segments(rng: np.random.Generator, rows: int) -> np.ndarray:
    lower = np.sort(rng.uniform(0.0, 40000.0, rows))
    upper = lower + rng.uniform(-500.0, 9000.0, rows)
    return np.column_stack((lower, upper, rng.uniform(-1e-4, 4e-4, rows)))


def _module_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    stored = Case(
        "objective/objective/stored_energy_value_each",
        stored_energy_value_each,
        f"stored_energy_value over {SWEEP} random energies per table of segments (some empty, "
        "upper below lower, negative values), NaN and infinite energies.",
    )
    for rows in (0, 1, 3, 6):
        energies = rng.uniform(-1000.0, 50000.0, SWEEP)
        energies[:4] = [NAN, INF, -INF, -0.0]
        stored.sweep(f"{rows} segments", ("energy_wh",), _segments(rng, rows), energies)
    stored.sweep(
        "rows of zeros",
        ("energy_wh",),
        np.zeros((2, ob.N_VALUE_COLUMNS)),
        rng.uniform(-10.0, 10.0, 20),
    )
    cases.append(stored)

    segments = Case(
        "objective/objective/value_segments",
        ob.value_segments,
        "value_segments: no target, steps below, at and above the target and the maximum "
        "state of charge, zero and negative values, steps that end at or below the floor, "
        "random steps.",
    )
    vehicle = StorageParams(
        capacity_wh=float(rng.uniform(30000.0, 80000.0)),
        initial_soc_pct=float(rng.uniform(20.0, 40.0)),
        max_soc_pct=float(rng.uniform(85.0, 95.0)),
        is_vehicle=True,
    )
    segments.call("no target", None, vehicle)
    segments.call("no steps", ob.VehicleTarget(60.0), vehicle)
    segments.call(
        "three steps",
        ob.VehicleTarget(60.0, 5, ((70.0, 0.3), (80.0, 0.2), (100.0, 0.1))),
        vehicle,
    )
    segments.call(
        "steps below the target and with no value",
        ob.VehicleTarget(60.0, None, ((50.0, 0.3), (65.0, 0.0), (75.0, -0.1), (90.0, 0.2))),
        vehicle,
    )
    segments.call(
        "the last step ends at the floor",
        ob.VehicleTarget(10.0, None, ((vehicle.initial_soc_pct, 0.3),)),
        vehicle,
    )
    segments.call(
        "a target below the initial state",
        ob.VehicleTarget(10.0, None, ((30.0, 0.3), (60.0, 0.1))),
        vehicle,
    )
    segments.call("a NaN step", ob.VehicleTarget(60.0, None, ((NAN, 0.3), (80.0, NAN))), vehicle)
    for index in range(12):
        target = float(rng.uniform(0.0, 100.0))
        value_steps = tuple(
            (float(rng.uniform(0.0, 110.0)), float(rng.uniform(-0.1, 0.5)))
            for _ in range(int(rng.integers(1, 5)))
        )
        segments.call(f"random {index}", ob.VehicleTarget(target, None, value_steps), vehicle)
    cases.append(segments)

    comfort = Case(
        "objective/objective/comfort_slot_cost_each",
        comfort_slot_cost_each,
        f"comfort_slot_cost over {SWEEP} random rooms and bands, and NaN rooms.",
    )
    room = rng.uniform(5.0, 30.0, SWEEP)
    room[:3] = [NAN, INF, -INF]
    low = rng.uniform(15.0, 21.0, SWEEP)
    comfort.sweep(
        "random",
        ("room", "low", "high", "protection", "hours", "comfort_price", "protection_price"),
        room,
        low,
        low + rng.uniform(-1.0, 6.0, SWEEP),
        rng.uniform(5.0, 16.0, SWEEP),
        rng.uniform(0.0, 1.5, SWEEP),
        rng.uniform(10.0, 200.0, SWEEP),
        rng.uniform(100.0, 2000.0, SWEEP),
    )
    cases.append(comfort)

    trajectory = Case(
        "objective/objective/thermal_comfort_cost",
        ob.thermal_comfort_cost,
        "thermal_comfort_cost of random trajectories from several start slots, behind the "
        "bands (the last band counts), one temperature, sums of very different sizes.",
    )
    for slots, steps, start in ((8, 9, 0), (8, 5, 3), (8, 5, 6), (4, 1, 0), (12, 13, 0)):
        temperatures = rng.uniform(5.0, 28.0, (steps, 3))
        low = rng.uniform(19.0, 21.0, slots)
        trajectory.call(
            f"{slots} slots, {steps} temperatures from slot {start}",
            temperatures,
            start,
            low,
            low + rng.uniform(1.0, 3.0, slots),
            rng.uniform(8.0, 15.0, slots),
            rng.uniform(0.2, 1.0, slots + 2),
            float(rng.uniform(50.0, 150.0)),
            float(rng.uniform(500.0, 1500.0)),
        )
    temperatures = np.array([[20.0], [1e-3], [19.0], [-1e16], [19.0]])
    trajectory.call(
        "sums of very different sizes",
        temperatures,
        0,
        np.full(4, 20.0),
        np.full(4, 22.0),
        np.full(4, 5.0),
        np.array([1.0, 1e-17, 1.0, 1.0]),
        1.0,
        1.0,
    )
    cases.append(trajectory)

    shortfall = Case(
        "objective/objective/heat_shortfall_eur",
        ob.heat_shortfall_eur,
        "heat_shortfall_eur: states below, at and above the reference, NaN, sums of very "
        "different sizes, random states.",
    )
    shortfall.call(
        "below, at, above, NaN",
        np.array([18.0, 20.0, 22.0, NAN]),
        np.array([20.0, 20.0, 20.0, 20.0]),
        np.array([1500.0, 800.0, 900.0, 1000.0]),
        0.0001,
    )
    shortfall.call(
        "sizes", np.array([0.0, 0.0, 0.0]), np.array([1e16, 1.0, -1e16]), np.ones(3), 1.0
    )
    shortfall.call("no states", np.zeros(0), np.zeros(0), np.zeros(0), 0.5)
    for index in range(5):
        shortfall.call(
            f"random {index}",
            rng.uniform(15.0, 25.0, 6),
            rng.uniform(15.0, 25.0, 6),
            rng.uniform(100.0, 5000.0, 6),
            float(rng.uniform(0.0, 3e-4)),
        )
    cases.append(shortfall)

    heat = Case(
        "objective/objective/heat_value_per_wh",
        heat_value_per_wh,
        "The module function heat_value_per_wh for every thermal device of the problems with "
        "thermal devices, scale 0, 1 and random, with and without a tail.",
    )
    for problem_name in ("quarter", "heated", "heated+tail", "rough", "rough+tail"):
        for device in range(len(osc.problem(problem_name).thermal)):
            for scale in (0.0, 1.0, float(rng.uniform(0.1, 3.0)), -1.0):
                heat.call(
                    f"{problem_name}, device {device}, scale {scale}", problem_name, device, scale
                )
    # round(24 / slot_duration_h) is a Python int: beyond 64 bits the window starts at slot
    # 0; of an infinite quotient OverflowError.
    for duration in (1e-20, 1e-300, 5e-324, 2.6e-18, 2.7e-18):
        heat.call(
            f"heated, device 0, scale 1.0, slots of {duration!r} h", "heated", 0, 1.0, duration
        )
    cases.append(heat)

    best = Case(
        "objective/objective/best_uncovered_prices",
        ob.best_uncovered_prices,
        "best_uncovered_prices: random prices and loads with stored energy from none to all, "
        "equal prices (the stable order decides), a load equal to the stored energy, NaN prices "
        "and loads, no slot, one slot.",
    )
    for slots, free in ((24, 0.0), (24, 2500.0), (24, 1e9), (12, 900.0), (1, 5.0), (0, 1.0)):
        best.call(
            f"{slots} slots, {free} Wh free",
            rng.uniform(-0.05e-3, 0.5e-3, slots),
            rng.uniform(100.0, 900.0, slots),
            free,
        )
    best.call(
        "equal prices",
        np.array([0.3, 0.2, 0.2, 0.2, 0.1, 0.2]),
        np.array([1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
        4.5,
    )
    best.call(
        "NaN prices and loads",
        np.array([0.3, NAN, 0.2, 0.25, NAN, 0.1]),
        np.array([1.0, 2.0, NAN, 4.0, 5.0, 6.0]),
        2.5,
    )
    best.call(
        "a load equal to the stored energy",
        np.array([0.3, 0.2, 0.1, 0.25]),
        np.array([1.0, 2.0, 3.0, 4.0]),
        4.0,
    )
    best.call(
        "zeros of both signs",
        np.array([0.3, -0.0, 0.0, -0.0, 0.1]),
        np.array([1.0, 2.0, 3.0, 4.0, 5.0]),
        2.0,
    )
    cases.append(best)

    unit = Case(
        "objective/objective/break_even_unit_cost_each",
        break_even_unit_cost_each,
        f"break_even_unit_cost over {SWEEP} random prices per table of battery columns: "
        "inactive, a round trip of 0 and below, best price above the break-even, a reference "
        "efficiency of 0 behind an infinite factor (division by zero).",
    )
    columns = np.zeros((4, ob.N_BATTERY_COLUMNS))
    columns[:, ob.B_DISCHARGING_EFFICIENCY] = rng.uniform(0.85, 0.98, 4)
    columns[:, ob.B_REFERENCE_EFFICIENCY] = rng.uniform(0.85, 0.98, 4)
    columns[:, ob.B_AC_TO_DC] = rng.uniform(0.85, 0.98, 4)
    columns[:, ob.B_CHARGING_EFFICIENCY] = rng.uniform(0.85, 0.98, 4)
    columns[:, ob.B_MAX_CHARGE_W] = rng.uniform(1000.0, 9000.0, 4)
    columns[:, ob.B_LCOS_PER_WH] = rng.uniform(0.0, 1e-4, 4)
    columns[:, ob.B_BREAK_EVEN_ACTIVE] = [1.0, 1.0, 0.0, 1.0]
    columns[3, ob.B_AC_TO_DC] = 0.0
    battery = rng.integers(0, 4, SWEEP)
    price = rng.uniform(-0.05e-3, 0.5e-3, SWEEP)
    unit.sweep(
        "random",
        ("battery", "charge_price", "best_uncovered", "slot_hours"),
        columns,
        battery,
        price,
        price * rng.uniform(0.5, 2.0, SWEEP),
        rng.uniform(0.1, 1.0, SWEEP),
        float(rng.uniform(0.5, 2.0)),
    )
    cases.append(unit)
    single = Case(
        "objective/objective/break_even_unit_cost",
        ob.break_even_unit_cost,
        "break_even_unit_cost: a reference efficiency of 0 behind an infinite charging "
        "efficiency (the round trip is NaN, the storage cost is divided by 0), a NaN price.",
    )
    odd = columns.copy()
    odd[0, ob.B_REFERENCE_EFFICIENCY] = 0.0
    odd[0, ob.B_CHARGING_EFFICIENCY] = INF
    single.call("division by zero", odd, 0, 0.3, 0.1, 1.0, 1.0)
    single.call("NaN price", columns, 1, NAN, 0.1, 1.0, 1.0)
    single.call("NaN best price", columns, 1, 0.3, NAN, 1.0, 1.0)
    cases.append(single)

    held = Case(
        "objective/objective/held_full_charge_soc",
        ob.held_full_charge_soc,
        "held_full_charge_soc: no values, history only, with a final value, windows of 0, 1, "
        "2 and beyond the values, equal values, NaN, a negative count.",
    )
    earlier = rng.uniform(60.0, 100.0, 3)
    current = rng.uniform(60.0, 100.0, 7)
    held.call("no values", np.zeros(0), np.zeros(0), 0, NAN, 0)
    held.call("no values, a window", np.zeros(0), current, 0, NAN, 2)
    held.call("history only", earlier, current, 0, NAN, 0)
    for window in (0, 1, 2, 4, 11, 12, -1):
        held.call(f"window {window}", earlier, current, 5, 97.5, window)
        held.call(f"window {window}, no final", np.zeros(0), current, 7, NAN, window)
    held.call(
        "zeros and equal values",
        np.array([-0.0, 0.0]),
        np.array([0.0, -0.0, 0.0]),
        3,
        -0.0,
        1,
    )
    held.call("NaN", np.array([80.0, NAN]), np.array([90.0, 95.0]), 2, NAN, 0)
    held.call("NaN in a window", np.array([80.0, NAN]), np.array([90.0, 95.0]), 2, 91.0, 1)
    held.call("a negative count", np.zeros(0), current, -2, NAN, 0)
    cases.append(held)
    cases.append(_parts_case(rng))
    cases.extend(_expected_cases())
    return cases


def _expected_cases() -> list[Case]:
    """Return the cases of the electricity a heat pump is expected to draw."""
    rng = np.random.default_rng(SEED + 3)
    problems = ("quarter", "heated", "slotheat")
    slot = Case(
        "objective/objective/expected_slot_electric_w",
        expected_slot_electric_w,
        "expected_slot_electric_w for every thermal device of the problems with thermal "
        "devices: with the heat the constructor of Objective takes (the heat per slot or the "
        "one expected after the horizon), with random heat from below 0 to above the highest "
        "heat of a slot, with NaN, and with fewer values than slots.",
    )
    after = Case(
        "objective/objective/expected_electric_w",
        expected_electric_w,
        "expected_electric_w for every thermal device of the problems with thermal devices: "
        "horizons of 24 hours and of 30 (the efficiency of the last 24 hours counts).",
    )
    for name in problems:
        for device, unit in enumerate(osc.problem(name).thermal):
            label = f"{name}, device {device}"
            slot.call(f"{label}, its own heat", name, device)
            heat = rng.uniform(-500.0, 2.0 * float(unit.heat_limit_w.max()), unit.slots)
            slot.call(f"{label}, random heat", name, device, heat)
            after.call(label, name, device)
    unit = osc.problem("slotheat").thermal[1]
    limit = unit.heat_limit_w
    edges = np.where(np.arange(unit.slots) % 2 == 0, limit, np.nextafter(limit, np.inf))
    slot.call("slotheat, device 1, heat at and just above the limit", "slotheat", 1, edges)
    signed = np.where(np.arange(unit.slots) % 2 == 0, -0.0, 5e-324)
    slot.call("slotheat, device 1, heat of -0.0 and of the smallest float", "slotheat", 1, signed)
    slot.call("slotheat, device 1, NaN", "slotheat", 1, np.full(unit.slots, NAN))
    slot.call("slotheat, device 1, fewer values than slots", "slotheat", 1, np.full(3, 500.0))
    slot.call("slotheat, device 1, no value", "slotheat", 1, np.zeros(0))
    device = Case(
        "objective/objective/barred_device",
        barred_device,
        "The first device of the problem slotheat (30 hours), barred from a slot on: the "
        "devices of expected_electric_w_barred.",
    )
    barred = Case(
        "objective/objective/expected_electric_w_barred",
        expected_electric_w_barred,
        "expected_electric_w of a device barred from a slot on: in all of the last 24 hours "
        "(the mean of the power it draws at all times), in a part of them, and never.",
    )
    for first in (0, 6, 7, 18, 30):
        device.call(f"barred from slot {first}", first)
        barred.call(f"barred from slot {first}", first)
    return [slot, after, device, barred]


def _parts_arguments(
    rng: np.random.Generator,
    batteries: int,
    vehicles: int,
    slots: int,
    start_slot: int,
    history: int,
    segments: int,
    reserve: bool,
) -> dict[str, Any]:
    """Return random arguments of ``objective_parts``."""
    storages = batteries + vehicles
    length = slots - start_slot
    columns = np.zeros((batteries, ob.N_BATTERY_COLUMNS))
    columns[:, ob.B_MIN_SOC_WH] = rng.uniform(0.0, 1500.0, batteries)
    columns[:, ob.B_DISCHARGING_EFFICIENCY] = rng.uniform(0.85, 0.98, batteries)
    columns[:, ob.B_REFERENCE_EFFICIENCY] = rng.uniform(0.85, 0.98, batteries)
    columns[:, ob.B_AC_TO_DC] = rng.uniform(0.85, 0.98, batteries)
    columns[:, ob.B_CHARGING_EFFICIENCY] = rng.uniform(0.85, 0.98, batteries)
    columns[:, ob.B_MAX_CHARGE_W] = rng.uniform(1000.0, 9000.0, batteries)
    columns[:, ob.B_LCOS_PER_WH] = rng.uniform(0.0, 1e-4, batteries)
    columns[:, ob.B_BREAK_EVEN_ACTIVE] = rng.choice([0.0, 1.0, 1.0], batteries)
    columns[:, ob.B_FULL_TARGET] = rng.choice([NAN, 95.0, 100.0], batteries)
    columns[:, ob.B_FULL_DEADLINE] = rng.integers(0, slots + 3, batteries)
    columns[:, ob.B_CAPACITY_WH] = rng.choice([0.0, 10000.0, 12345.678], batteries)
    columns[:, ob.B_FULL_WINDOW] = rng.integers(0, 3, batteries)
    vehicle_columns = np.zeros((vehicles, ob.N_VEHICLE_COLUMNS))
    vehicle_columns[:, ob.V_ACTIVE] = rng.choice([0.0, 1.0], vehicles)
    vehicle_columns[:, ob.V_TARGET] = rng.uniform(40.0, 95.0, vehicles)
    vehicle_columns[:, ob.V_DEADLINE] = rng.integers(-1, slots + 2, vehicles)
    vehicle_columns[:, ob.V_CAPACITY_WH] = rng.choice([0.0, 50000.0, 61234.5], vehicles)
    values = np.zeros((vehicles, segments, ob.N_VALUE_COLUMNS))
    for vehicle in range(vehicles):
        values[vehicle] = _segments(rng, segments)
    capacity = np.concatenate([columns[:, ob.B_CAPACITY_WH], vehicle_columns[:, ob.V_CAPACITY_WH]])
    return {
        "start_slot": start_slot,
        "slots": slots,
        "slot_h": float(rng.uniform(0.2, 1.0)),
        "first_slot_fraction": float(rng.uniform(0.2, 1.0)),
        "balance": float(rng.uniform(-3.0, 9.0)),
        "import_excess_wh": float(rng.uniform(0.0, 900.0)),
        "soc_pct": rng.uniform(0.0, 100.0, (storages, length)),
        "earlier_soc_pct": rng.uniform(0.0, 100.0, (batteries, history)),
        "final_soc_wh": rng.uniform(0.0, 1.0, storages) * np.maximum(capacity, 1000.0),
        "plan_grid_charge": rng.uniform(-0.3, 1.0, (batteries, slots)),
        "batteries": batteries,
        "battery_columns": columns,
        "vehicle_columns": vehicle_columns,
        "prices": rng.uniform(-0.05e-3, 0.5e-3, slots),
        "best_prices": rng.uniform(0.0, 0.5e-3, slots),
        "curve_x": np.zeros(0),
        "curve_y": np.zeros(0),
        "curve_clamp": True,
        "fixed_price_per_wh": float(rng.uniform(0.0, 3e-4)),
        "break_even_factor": float(rng.uniform(0.5, 2.0)),
        "vehicle_miss": float(rng.uniform(1.0, 20.0)),
        "full_charge_miss": float(rng.uniform(1.0, 20.0)),
        "import_limit_eur_per_kwh": float(rng.uniform(5.0, 15.0)),
        "vehicle_values": values,
        "reserve_pct": (
            rng.uniform(-10.0, 80.0, (batteries, slots + 1))
            if reserve
            else np.zeros((batteries, 0))
        ),
        "reserve_miss": float(rng.uniform(1.0, 20.0)),
        "parts": np.full(ob.N_PARTS, 0.25),
    }


def _parts_case(rng: np.random.Generator) -> Case:
    case = Case(
        "objective/objective/objective_parts",
        ob.objective_parts,
        "objective_parts directly on random arguments: batteries and vehicles with and "
        "without targets, value segments, reserve, partial runs with and without history, "
        "a terminal curve with and without clamp, a reserve exactly at its tolerance, "
        "a break-even factor of 0, sums of very different sizes. The parts start as 0.25.",
    )
    shapes = (
        (2, 2, 8, 0, 0, 2, True),
        (3, 1, 12, 5, 5, 3, True),
        (1, 2, 6, 2, 0, 0, False),
        (0, 2, 5, 0, 0, 1, False),
        (2, 0, 7, 7, 7, 0, True),
        (1, 0, 4, 0, 0, 0, False),
        (0, 0, 0, 0, 0, 0, False),
    )
    for index, shape in enumerate(shapes):
        for repeat in range(3):
            arguments = _parts_arguments(rng, *shape)
            if repeat == 1:
                arguments["curve_x"] = np.sort(rng.uniform(-500.0, 9000.0, 5))
                arguments["curve_y"] = np.sort(rng.uniform(-0.5, 2.0, 5))
                arguments["curve_clamp"] = bool(index % 2)
            if repeat == 2:
                arguments["break_even_factor"] = 0.0
            case.call(f"shape {index}, variant {repeat}", **arguments)
    arguments = _parts_arguments(rng, 2, 2, 6, 0, 0, 1, True)
    arguments["reserve_pct"][:] = 50.0
    arguments["soc_pct"][:2] = 50.0 - 1e-9
    arguments["soc_pct"][0, 3] = 50.0 - 2e-9
    arguments["final_soc_wh"][0] = 0.5 * arguments["battery_columns"][0, ob.B_CAPACITY_WH]
    case.call("a reserve at its tolerance", **arguments)
    arguments = _parts_arguments(rng, 3, 2, 4, 0, 0, 1, True)
    arguments["final_soc_wh"][:3] = [1e16, 1.0, -1e16]
    arguments["battery_columns"][:, ob.B_MIN_SOC_WH] = 0.0
    arguments["battery_columns"][:, ob.B_DISCHARGING_EFFICIENCY] = 1.0
    arguments["battery_columns"][:, ob.B_REFERENCE_EFFICIENCY] = 1.0
    arguments["vehicle_columns"][:, ob.V_ACTIVE] = 1.0
    arguments["vehicle_columns"][:, ob.V_TARGET] = [1e17, 1.0]
    arguments["vehicle_columns"][:, ob.V_DEADLINE] = -1
    case.call("sums of very different sizes", **arguments)
    arguments = _parts_arguments(rng, 2, 1, 6, 4, 4, 1, True)
    arguments["vehicle_columns"][0, ob.V_DEADLINE] = 1
    arguments["vehicle_columns"][0, ob.V_ACTIVE] = 1.0
    arguments["battery_columns"][:, ob.B_FULL_TARGET] = 99.0
    arguments["battery_columns"][:, ob.B_FULL_DEADLINE] = [1, 9]
    case.call("deadlines before the start and behind the horizon", **arguments)
    return case


def record() -> list[Case]:
    """Record the cases of the objective."""
    rng = np.random.default_rng(SEED)
    return [
        *_setups_cases(),
        _state_case(),
        *_evaluate_cases(),
        *_accessor_cases(rng),
        *_dataclass_cases(),
        *_module_cases(rng),
    ]
