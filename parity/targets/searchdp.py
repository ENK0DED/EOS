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
- ``solve_single_shapes``, ``solve_pair_shapes``, ``thermal_cost_curve_shapes``: the first
  call of a move with arrays of other shapes, as a direct caller can pass them: outputs
  with further axes (compiled code writes each value along them) and more columns,
  validities with a further axis (the truth value of a part), house arrays with more
  columns, zero slots, label arrays for a smaller corridor, a count of heat levels above
  the width, more batteries than storages, and arrays of other dimensions (numba refuses
  them, ``TypingError``). Also corridors whose square of the width wraps to a negative
  label count (``solve_pair_shapes``) and a storage index beyond the storages that wraps
  onto one of them (many: targets, storage 3 plus 2**61). Only calls whose every access stays inside the
  memory of its array: of the others compiled code reads or writes what the memory holds.
- ``usable``, ``make_one_slot_arrays``: the helpers on their own.
"""

import copy
import inspect
from itertools import combinations
from typing import Any, Callable

import numpy as np

from akkudoktoreos.optimization.kernel.simulate import simulate
from akkudoktoreos.optimization.search import dpkernel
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
    ("small~curtail", "fixed", "limit"),
    ("small~curtailhold", "fixed", "limit"),
    ("small~curtailfull", "fixed", "limit"),
    ("small~curtail", "fixed", "limitrest"),
    ("house~curtail", "none", "limit"),
    ("many~curtail", "targets", "limitfewer"),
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
    plan = ss.move_plan(problem, settings)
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


class _First:
    """Keeps the arguments of the first call of a planner (of a label) and runs the planner."""

    def __init__(self, function: Callable[..., Any], label: str | None = None) -> None:
        self.function = function
        self.label = label
        self.args: dict[str, Any] = {}

    def call(self, label: str, *args: Any) -> Any:
        """Run the planner; keep a copy of the arguments of the first call by name."""
        if not self.args and self.label in (None, label):
            bound = inspect.signature(self.function).bind(*args)
            self.args = copy.deepcopy(dict(bound.arguments))
            if self.label is not None:
                raise _Kept
        return self.function(*args)


class _Kept(Exception):
    """Ends the moves once a spy has kept the call of its label."""


def _first_call(
    function: Callable[..., Any], problem: str, objective: str, label: str | None = None
) -> dict[str, Any]:
    """Return the arguments of the first call (of a label) of a planner by the moves."""
    spies = {
        planner: _First(planner, label if planner is function else None)
        for planner in (solve_single, solve_pair, thermal_cost_curve)
    }
    try:
        _record_moves(
            spies[solve_single],  # type: ignore[arg-type]
            spies[solve_pair],  # type: ignore[arg-type]
            spies[thermal_cost_curve],  # type: ignore[arg-type]
            problem,
            objective,
            "fewer",
        )
    except _Kept:
        pass
    return spies[function].args


def _varied(base: dict[str, Any], **changes: Any) -> dict[str, Any]:
    """Return a copy of the arguments of a call with some of them replaced."""
    args = copy.deepcopy(base)
    args.update(changes)
    return args


def _wider(array: np.ndarray, columns: int, value: float) -> np.ndarray:
    """Return an array of two dimensions with ``columns`` more columns of ``value``."""
    extra = np.full((array.shape[0], columns), value, dtype=array.dtype)
    return np.ascontiguousarray(np.concatenate([array, extra], axis=1))


def _axis(array: np.ndarray, length: int) -> np.ndarray:
    """Return an array with a further axis of ``length``, each element repeated along it."""
    return np.ascontiguousarray(np.repeat(array[..., None], length, axis=-1))


_HOUSE = ("available", "soc_path", "plan_grid", "plan_discharge", "plan_pv", "plan_export")


def _single_shape_cases(rng: np.random.Generator) -> Case:
    case = Case(
        "search/dpkernel/solve_single_shapes",
        solve_single,
        "dpkernel.solve_single for small: fixed, fewer, storage 0 (the first call of the "
        "moves) with arrays of other shapes.",
    )
    base = _first_call(solve_single, "small", "fixed")
    slots = base["pv"].shape[0]
    actions = base["values"].shape[1]
    valid = base["valid"]
    calls: dict[str, dict[str, Any]] = {
        "as the move calls it": _varied(base),
        "chosen of five columns": _varied(base, chosen=np.full((slots, 5), -1.0)),
        "chosen with an axis of one": _varied(base, chosen=np.full((slots, 4, 1), -1.0)),
        "chosen with an axis of two": _varied(base, chosen=np.full((slots, 4, 2), -1.0)),
        "valid with an axis of one": _varied(base, valid=_axis(valid, 1)),
        "valid with an axis of two": _varied(base, valid=_axis(valid, 2)),
        "valid with an axis of none": _varied(
            base, valid=np.zeros((*valid.shape, 0), dtype=valid.dtype)
        ),
        "values of five columns": _varied(
            base,
            values=np.ascontiguousarray(
                np.concatenate([base["values"], rng.normal(size=(slots, actions, 1))], axis=2)
            ),
        ),
        "house arrays of two more columns": _varied(
            base, **{name: _wider(base[name], 2, 1234.5) for name in (*_HOUSE, "plan_vehicle")}
        ),
        "load, price and tariff of two more entries": _varied(
            base,
            **{
                name: np.concatenate([base[name], [7.0, -7.0]])
                for name in ("load", "price", "tariff")
            },
        ),
        "zero slots": _varied(
            base,
            pv=np.zeros(0),
            load=np.zeros(0),
            price=np.zeros(0),
            tariff=np.zeros(0),
            **{name: base[name][:, :0].copy() for name in (*_HOUSE, "plan_vehicle")},
            values=base["values"][:0].copy(),
            valid=valid[:0].copy(),
            extra=base["extra"][:0].copy(),
            chosen=np.zeros((0, 4)),
        ),
        "more batteries than storages": _varied(base, batteries=base["soc_path"].shape[0] + 1),
        "soc_path of one dimension": _varied(base, soc_path=base["soc_path"].ravel()),
        "soc_path of none": _varied(base, soc_path=np.zeros(())),
        "available of three dimensions": _varied(base, available=base["available"][..., None]),
        "plan_grid of three dimensions": _varied(base, plan_grid=base["plan_grid"][..., None]),
        "values of two dimensions": _varied(base, values=base["values"].reshape(slots, -1)),
        "extra of three dimensions": _varied(base, extra=base["extra"][..., None]),
        "vehicle_value of one dimension": _varied(
            base, vehicle_value=base["vehicle_value"].ravel()
        ),
        "chosen of one dimension": _varied(base, chosen=np.zeros(4 * slots)),
    }
    # A slot without an admissible action gives inf; a mandatory action is taken also where
    # it changes nothing; another entry than 0 and MANDATORY is an action as 1 is.
    none = valid.copy()
    none[slots // 2] = 0
    calls["no action in a slot"] = _varied(base, valid=none)
    calls["no action in slot 0"] = _varied(base, valid=np.zeros_like(valid))
    calls["every action mandatory"] = _varied(base, valid=valid * dpkernel.MANDATORY)
    charge = int(np.argmax(base["values"][0, :, 0]))
    forced = np.zeros_like(valid)
    forced[:, charge] = dpkernel.MANDATORY
    full = base["nodes"][-1]
    calls["grid charging mandatory, from a full battery"] = _varied(
        base, valid=forced, soc_start=float(full)
    )
    optional = np.zeros_like(valid)
    optional[:, charge] = 1
    calls["grid charging only, from a full battery"] = _varied(
        base, valid=optional, soc_start=float(full)
    )
    calls["entries of 3"] = _varied(base, valid=valid * 3)
    # A storage index beyond the storages: compiled code reaches storage 3 again at the
    # wrapped address (2**61 elements of 8 bytes are 2**64 bytes).
    storage_3 = _first_call(solve_single, "many", "targets", "many: targets, fewer, storage 3")
    calls["many: targets, fewer, storage 3 plus 2**61"] = _varied(
        storage_3, storage=storage_3["storage"] + 2**61
    )
    for label, args in calls.items():
        case.call(label, **args)
    return case


def _pair_shape_cases() -> Case:
    case = Case(
        "search/dpkernel/solve_pair_shapes",
        solve_pair,
        "dpkernel.solve_pair for many: targets, fewer, storages 0 and 1 (the first call of the "
        "moves) with arrays of other shapes.",
    )
    base = _first_call(solve_pair, "many", "targets")
    labels = ("label_cost", "label_a", "label_b", "back_label", "back_action_a", "back_action_b")
    geometry = base["geometry"]
    zero_width = geometry.copy()
    zero_width[0, 1] = 0.0
    calls: dict[str, dict[str, Any]] = {
        "as the move calls it": _varied(base),
        "geometry of seven columns": _varied(base, geometry=_wider(geometry, 1, 1.0)),
        "back_label with an axis of one": _varied(base, back_label=_axis(base["back_label"], 1)),
        "back actions with an axis of two": _varied(
            base,
            back_action_a=_axis(base["back_action_a"], 2),
            back_action_b=_axis(base["back_action_b"], 2),
        ),
        "label arrays of three more columns": _varied(
            base, **{name: _wider(base[name], 3, 5.0) for name in labels}
        ),
        "corridor 1 in the label arrays of the move": _varied(base, corridor=1),
        "valid_a with an axis of one": _varied(base, valid_a=_axis(base["valid_a"], 1)),
        "valid_b with an axis of two": _varied(base, valid_b=_axis(base["valid_b"], 2)),
        "valid_a with an axis of none": _varied(
            base, valid_a=np.zeros((*base["valid_a"].shape, 0), dtype=base["valid_a"].dtype)
        ),
        "house arrays of two more columns": _varied(
            base, **{name: _wider(base[name], 2, 1234.5) for name in (*_HOUSE, "plan_vehicle")}
        ),
        "a cell width of 0": _varied(base, geometry=zero_width),
        "more batteries than storages": _varied(base, batteries=base["soc_path"].shape[0] + 1),
        "geometry of one dimension": _varied(base, geometry=geometry.ravel()),
        "label_cost of three dimensions": _varied(base, label_cost=base["label_cost"][..., None]),
        "label_a of one dimension": _varied(base, label_a=base["label_a"].ravel()),
        "vehicle_values of two dimensions": _varied(
            base, vehicle_values=base["vehicle_values"].reshape(2, -1)
        ),
        "reserve_wh of one dimension": _varied(base, reserve_wh=base["reserve_wh"].ravel()),
        "values_b of two dimensions": _varied(
            base, values_b=base["values_b"].reshape(base["values_b"].shape[0], -1)
        ),
    }
    # Corridors whose int64 square of the width wraps to a negative label count: numba runs
    # the first label of both label loops.
    storages_0_3 = _first_call(
        solve_pair, "many", "targets", "many: targets, fewer, storages 0 and 3"
    )
    calls["many: targets, fewer, storages 0 and 3 plus 2**61"] = _varied(
        storages_0_3, storage_b=storages_0_3["storage_b"] + 2**61
    )
    for corridor in (2**61, 3 * 2**60):
        calls[f"corridor {corridor}, no valid action, label costs of 7"] = _varied(
            base,
            corridor=corridor,
            label_cost=np.full_like(base["label_cost"], 7.0),
            valid_a=np.zeros_like(base["valid_a"]),
        )
    calls["corridor 2305843009213693952, a cell width of 0, label costs of 7"] = _varied(
        base,
        corridor=2**61,
        label_cost=np.full_like(base["label_cost"], 7.0),
        geometry=zero_width.copy(),
    )
    for label, args in calls.items():
        case.call(label, **args)
    return case


def _curve_shape_cases() -> Case:
    case = Case(
        "search/dpkernel/thermal_cost_curve_shapes",
        thermal_cost_curve,
        "dpkernel.thermal_cost_curve for heated: thermal, fewer, device 0 (the first call of "
        "the moves) with arrays of other shapes.",
    )
    base = _first_call(thermal_cost_curve, "heated", "thermal")
    levels = base["levels"]
    final_soc = base["final_soc"]
    above = base["counts"].copy()
    above[0] = levels.shape[1] + 1
    negative = base["counts"].copy()
    negative[0] = -3
    calls: dict[str, dict[str, Any]] = {
        "as the move calls it": _varied(base),
        "final_soc with an axis of one": _varied(base, final_soc=final_soc[..., None].copy()),
        "final_soc with two axes of one": _varied(
            base, final_soc=final_soc[..., None, None].copy()
        ),
        "final_soc with an axis of two": _varied(base, final_soc=_axis(final_soc, 2)),
        "final_soc of one more storage": _varied(
            base,
            final_soc=np.full((*final_soc.shape[:3], final_soc.shape[3] + 1), -1.0),
        ),
        "levels of two more columns": _varied(base, levels=_wider(levels, 2, 0.0)),
        "a count above the width in slot 0": _varied(base, counts=above),
        "a negative count in slot 0": _varied(base, counts=negative),
        "house arrays of two more columns": _varied(
            base, **{name: _wider(base[name], 2, 1234.5) for name in (*_HOUSE, "plan_vehicle")}
        ),
        "more batteries than storages": _varied(base, batteries=base["soc_path"].shape[0] + 1),
        "levels of one dimension": _varied(base, levels=levels.ravel()),
        "final_soc of three dimensions": _varied(base, final_soc=final_soc[..., 0].copy()),
        "soc_path of one dimension": _varied(base, soc_path=base["soc_path"].ravel()),
        "plan_vehicle of three dimensions": _varied(
            base, plan_vehicle=base["plan_vehicle"][..., None]
        ),
    }
    for label, args in calls.items():
        case.call(label, **args)
    return case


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
        "discharge under a PV ceiling": (0.0, 0.5, 0.4, 0.0),
        "feed all PV in": (0.0, 1.0, 0.0, 0.0),
        "export under a PV ceiling": (0.0, 1.0, 0.5, 0.5),
        "a PV ceiling": (0.0, 0.0, 0.5, 0.0),
        "discharge with a PV ceiling of NaN": (0.0, 0.5, NAN, 0.0),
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
    return [
        *_move_cases(),
        _single_shape_cases(rng),
        _pair_shape_cases(),
        _curve_shape_cases(),
        *_helper_cases(rng),
    ]
