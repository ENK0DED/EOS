"""Golden cases of the compiled planners of the search, ``akkudoktoreos.optimization.search.dpkernel``.

The calls are those the moves make (``moves.MoveContext.plan_single``, ``plan_pair`` and
``plan_thermal``) on setups of ``searchscenarios`` with repaired random plans: while a move
runs, the target puts a recorder in place of the compiled function. A call names its problem
instead of the ``kern`` tuple (``MoveContext.kern`` of the problem, which the recorder checks)
and of the arrays of a thermal device (``ThermalParams.arrays()``); everything else is passed
as the move passes it.

- ``solve_single``: every storage of the setups with full charge targets, reserves, vehicle
  deadlines and values, held full charges, import limits; ``chosen`` is changed.
- ``solve_pair``: every pair of storages of the setups with two or more, with the default
  cells and corridor and with few cells; the label arrays are changed.
- ``thermal_cost_curve``: every thermal device of the setups with one; ``final_soc`` is
  changed.
- ``usable``, ``make_one_slot_arrays``: the helpers on their own.
"""

from itertools import combinations
from typing import Any

import numpy as np

from akkudoktoreos.optimization.kernel.simulate import simulate
from akkudoktoreos.optimization.search import checks, dpkernel
from akkudoktoreos.optimization.search.moves import MoveContext
from parity.case import Case
from parity.targets import searchscenarios as ss

SEED = 20261214
NAN = float("nan")

_SOLVE_SINGLE = dpkernel.solve_single
_SOLVE_PAIR = dpkernel.solve_pair
_THERMAL_COST_CURVE = dpkernel.thermal_cost_curve


def kern(problem: str) -> tuple[Any, ...]:
    """Return the ``kern`` tuple of a problem as ``MoveContext`` builds it."""
    data = ss.problem(problem).kernel_arrays()
    rest = np.array(data["constants"], dtype=float)
    rest[1] = 1.0
    return (
        data["constants"],
        rest,
        data["load_axis"],
        data["load_levels"],
        data["load_values"],
        data["storage_fields"],
        data["storage_tables"],
        data["storage_rates"],
        data["inverter_fields"],
        data["curve_x"],
        data["curve_y"],
        data["storage_floor"],
    )


def solve_single(
    problem: str,
    storage: int,
    batteries: int,
    pv: np.ndarray,
    load: np.ndarray,
    price: np.ndarray,
    tariff: np.ndarray,
    available: np.ndarray,
    soc_path: np.ndarray,
    plan_grid: np.ndarray,
    plan_discharge: np.ndarray,
    plan_pv: np.ndarray,
    plan_export: np.ndarray,
    plan_vehicle: np.ndarray,
    nodes: np.ndarray,
    value_end: np.ndarray,
    values: np.ndarray,
    valid: np.ndarray,
    extra: np.ndarray,
    low_wh: float,
    high_wh: float,
    deadline: int,
    penalty_target_wh: float,
    penalty_per_wh: float,
    vehicle_value: np.ndarray,
    import_penalty_per_wh: float,
    soc_start: float,
    flag_target_wh: float,
    flag_last: int,
    reserve_wh: np.ndarray,
    reserve_per_wh: float,
    chosen: np.ndarray,
) -> float:
    """Call ``dpkernel.solve_single`` with the ``kern`` tuple of the problem."""
    return _SOLVE_SINGLE(
        kern(problem), storage, batteries, pv, load, price, tariff, available, soc_path,
        plan_grid, plan_discharge, plan_pv, plan_export, plan_vehicle, nodes, value_end, values,
        valid, extra, low_wh, high_wh, deadline, penalty_target_wh, penalty_per_wh,
        vehicle_value, import_penalty_per_wh, soc_start, flag_target_wh, flag_last, reserve_wh,
        reserve_per_wh, chosen,
    )  # fmt: skip


def solve_pair(
    problem: str,
    storage_a: int,
    storage_b: int,
    batteries: int,
    pv: np.ndarray,
    load: np.ndarray,
    price: np.ndarray,
    tariff: np.ndarray,
    available: np.ndarray,
    soc_path: np.ndarray,
    soc_final: np.ndarray,
    plan_grid: np.ndarray,
    plan_discharge: np.ndarray,
    plan_pv: np.ndarray,
    plan_export: np.ndarray,
    plan_vehicle: np.ndarray,
    values_a: np.ndarray,
    valid_a: np.ndarray,
    extra_a: np.ndarray,
    values_b: np.ndarray,
    valid_b: np.ndarray,
    extra_b: np.ndarray,
    geometry: np.ndarray,
    corridor: int,
    deadlines: np.ndarray,
    vehicle_values: np.ndarray,
    import_penalty_per_wh: float,
    reserve_wh: np.ndarray,
    reserve_per_wh: np.ndarray,
    label_cost: np.ndarray,
    label_a: np.ndarray,
    label_b: np.ndarray,
    back_label: np.ndarray,
    back_action_a: np.ndarray,
    back_action_b: np.ndarray,
) -> None:
    """Call ``dpkernel.solve_pair`` with the ``kern`` tuple of the problem."""
    _SOLVE_PAIR(
        kern(problem), storage_a, storage_b, batteries, pv, load, price, tariff, available,
        soc_path, soc_final, plan_grid, plan_discharge, plan_pv, plan_export, plan_vehicle,
        values_a, valid_a, extra_a, values_b, valid_b, extra_b, geometry, corridor, deadlines,
        vehicle_values, import_penalty_per_wh, reserve_wh, reserve_per_wh, label_cost, label_a,
        label_b, back_label, back_action_a, back_action_b,
    )  # fmt: skip


def thermal_cost_curve(
    problem: str,
    device: int,
    batteries: int,
    pv: np.ndarray,
    load: np.ndarray,
    price: np.ndarray,
    tariff: np.ndarray,
    available: np.ndarray,
    soc_path: np.ndarray,
    plan_grid: np.ndarray,
    plan_discharge: np.ndarray,
    plan_pv: np.ndarray,
    plan_export: np.ndarray,
    plan_vehicle: np.ndarray,
    levels: np.ndarray,
    counts: np.ndarray,
    import_penalty_per_wh: float,
    current_wh: np.ndarray,
    final_soc: np.ndarray,
) -> np.ndarray:
    """Call ``dpkernel.thermal_cost_curve`` with the ``kern`` tuple and the device arrays."""
    data = ss.problem(problem).thermal[device].arrays()
    return _THERMAL_COST_CURVE(
        kern(problem), batteries, pv, load, price, tariff, available, soc_path, plan_grid,
        plan_discharge, plan_pv, plan_export, plan_vehicle, data, levels, counts,
        import_penalty_per_wh, current_wh, final_soc,
    )  # fmt: skip


def usable(
    action: np.ndarray, state: float, low_wh: float, high_wh: float, is_vehicle: bool
) -> bool:
    """Call ``dpkernel._usable``."""
    return dpkernel._usable(action, state, low_wh, high_wh, is_vehicle)


def make_one_slot_arrays(storages: int, batteries: int) -> tuple[Any, ...]:
    """Call ``dpkernel.make_one_slot_arrays``."""
    return dpkernel.make_one_slot_arrays(storages, batteries)


def _same_tuple(left: tuple[Any, ...], right: tuple[Any, ...]) -> bool:
    return len(left) == len(right) and all(
        np.array_equal(a, b, equal_nan=True) for a, b in zip(left, right)
    )


# The setups the moves run on, with the search settings of their context.
SETUPS = (
    ("small", "fixed", "default"),
    ("small~hold", "fixed", "default"),
    ("small~limit", "fixed", "default"),
    ("house", "none", "default"),
    ("many", "targets", "default"),
    ("many", "targets", "fewer"),
    ("many~hold", "targets", "own"),
    ("quarter", "thermal", "fewer"),
    ("quarter~hold", "targets", "fewer"),
    ("heated", "thermal", "default"),
    ("rough", "targets", "fewer"),
    ("uneven", "auto", "default"),
    ("hollow", "targets", "fewer"),
    ("moment", "targets", "default"),
    ("flat", "default", "default"),
    ("pvonly", "targets", "default"),
)


def _check(condition: bool, what: str) -> None:
    if not condition:
        raise ValueError(f"the move passed another {what} than the target rebuilds")


def _record_moves(
    single: Case, pair: Case, curve: Case, problem: str, objective: str, settings: str
) -> None:
    """Run the moves of a setup with recorders in place of the compiled planners."""
    task = ss.problem(problem)
    ctx = MoveContext(task, ss.objective(problem, objective), ss.settings(settings))
    plan = checks.repair_plan(task, ss.plan(problem, 3))
    sim = simulate(task, plan)
    tag = f"{problem}: {objective}, {settings}"
    state: dict[str, Any] = {}

    def spy_single(given: tuple[Any, ...], *args: Any) -> float:
        _check(_same_tuple(given, kern(problem)), "kern")
        return single.call(f"{tag}, storage {args[0]}", problem, *args)

    def spy_pair(given: tuple[Any, ...], *args: Any) -> None:
        _check(_same_tuple(given, kern(problem)), "kern")
        pair.call(f"{tag}, storages {args[0]} and {args[1]}", problem, *args)

    def spy_curve(given: tuple[Any, ...], *args: Any) -> np.ndarray:
        _check(_same_tuple(given, kern(problem)), "kern")
        device = state["device"]
        _check(_same_tuple(args[12], task.thermal[device].arrays()), "device arrays")
        rest = args[:12] + args[13:]
        return curve.call(f"{tag}, device {device}", problem, device, *rest)

    dpkernel.solve_single = spy_single  # type: ignore[assignment]
    dpkernel.solve_pair = spy_pair  # type: ignore[assignment]
    dpkernel.thermal_cost_curve = spy_curve  # type: ignore[assignment]
    try:
        storages = len(task.batteries) + len(task.vehicles)
        for storage in range(storages):
            ctx.plan_single(plan, sim, storage)
        if settings != "own":
            for first, second in combinations(range(storages), 2):
                ctx.plan_pair(plan, sim, first, second)
        for device in range(len(task.thermal)):
            state["device"] = device
            ctx.plan_thermal(plan, sim, device)
    finally:
        dpkernel.solve_single = _SOLVE_SINGLE
        dpkernel.solve_pair = _SOLVE_PAIR
        dpkernel.thermal_cost_curve = _THERMAL_COST_CURVE


def _move_cases() -> list[Case]:
    single = Case(
        "search/dpkernel/solve_single",
        solve_single,
        "dpkernel.solve_single as MoveContext.plan_single calls it for every storage of the "
        "setups, from a repaired random plan.",
    )
    pair = Case(
        "search/dpkernel/solve_pair",
        solve_pair,
        "dpkernel.solve_pair as MoveContext.plan_pair calls it for every pair of storages of "
        "the setups with two or more.",
    )
    curve = Case(
        "search/dpkernel/thermal_cost_curve",
        thermal_cost_curve,
        "dpkernel.thermal_cost_curve as MoveContext.plan_thermal calls it for every thermal "
        "device of the setups.",
    )
    for problem, objective, settings in SETUPS:
        _record_moves(single, pair, curve, problem, objective, settings)
    return [single, pair, curve]


def _helper_cases(rng: np.random.Generator) -> list[Case]:
    usable_case = Case(
        "search/dpkernel/usable",
        usable,
        "dpkernel._usable: batteries and vehicles at, below and above the bounds within "
        "1e-6, every kind of action, NaN states.",
    )
    actions = {
        "idle": (0.0, 0.0, 1.0, 0.0),
        "charge": (0.5, 0.0, 1.0, 0.0),
        "discharge": (0.0, 0.5, 1.0, 0.0),
        "export": (0.0, 1.0, 0.0, 0.5),
        "pv off": (0.0, 0.0, 0.0, 0.0),
    }
    low, high = 1000.0, 9000.0
    for name, action in actions.items():
        for state in (
            low - 1.0,
            low,
            low + 1e-6,
            low + 2e-6,
            5000.0,
            high - 1e-6,
            high - 2e-6,
            high,
            NAN,
        ):
            for vehicle in (False, True):
                usable_case.call(
                    f"{name}, {state!r}, {vehicle}",
                    np.asarray(action),
                    state,
                    low,
                    high,
                    vehicle,
                )
    slot_arrays = Case(
        "search/dpkernel/make_one_slot_arrays",
        make_one_slot_arrays,
        "dpkernel.make_one_slot_arrays for some numbers of storages and batteries, and more "
        "batteries than storages.",
    )
    for storages, batteries in ((1, 1), (3, 1), (5, 3), (2, 0), (1, 3)):
        slot_arrays.call(f"{storages}, {batteries}", storages, batteries)
    return [usable_case, slot_arrays]


def record() -> list[Case]:
    """Record the cases of the compiled planners."""
    rng = np.random.default_rng(SEED)
    return [*_move_cases(), *_helper_cases(rng)]
