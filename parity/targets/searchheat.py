"""Golden cases of the heat plan of a thermal device, ``akkudoktoreos.optimization.search.heatplan``.

The calls of ``plan_heat`` are those ``moves.MoveContext.plan_thermal`` makes for every thermal
device of the setups, from a repaired random plan: while the move runs, the target puts a
recorder in place of ``plan_heat``. A call names its problem and device instead of the
``ThermalParams``; everything else is passed as the move passes it. The recorder also records
what ``linprog`` returned (status and message) or raised, so a replay proves the status of
every call, not only the ``None`` the reference returns for all of them.

- ``heat_levels``: every thermal device of the setups, also one that may never run.
- ``lower_hull``, ``hull_segments``: points in and out of order, ties in x within 1e-12, three
  points on a line, NaN, infinities, -0.0, too few points; equal x of a segment
  (``ZeroDivisionError``).
- ``heat_levels``: also a device whose first two operating heats sum to infinity
  (``heated~huge``: the midpoint of 1e308 and 1.1e308 is 1.05e308 only if the sum is halved
  last).
- ``plan_heat``: the calls of the moves without a time limit and with one that is not hit
  (600 s, the same result), the time limit of 1 ms that is hit (status 1) and the clamp of
  smaller limits to it, an infeasible program (status 2, ``heated~fixed``), unbounded
  programs (a negative comfort price, a slot without levels), a curve where heat earns (the
  room above the comfort maximum), non-finite input, a device that
  may never run, a NaN time limit, and the ``IndexError`` of too few counts.
"""

from typing import Any, Optional

import numpy as np

from akkudoktoreos.optimization.kernel.simulate import simulate
from akkudoktoreos.optimization.search import checks, heatplan
from akkudoktoreos.optimization.search.moves import MoveContext
from parity.case import Case
from parity.targets import searchscenarios as ss

NAN = float("nan")
INF = float("inf")

_PLAN_HEAT = heatplan.plan_heat
_LINPROG = heatplan.linprog

# The setups the moves run on: (problem, objective settings, search settings).
SETUPS = (
    ("quarter", "thermal", "fewer"),
    ("heated", "thermal", "default"),
    ("heated~fixed", "thermal", "default"),
    ("heated~blocked", "thermal", "default"),
    ("rough", "targets", "fewer"),
)


def heat_levels(problem: str, device: int) -> tuple[np.ndarray, np.ndarray]:
    """Call ``heatplan.heat_levels`` with a thermal device of a problem."""
    return heatplan.heat_levels(ss.problem(problem).thermal[device])


def lower_hull(x: np.ndarray, y: np.ndarray) -> list[tuple[float, float]]:
    """Call ``heatplan.lower_hull``."""
    return heatplan.lower_hull(x, y)


def hull_segments(hull: list[tuple[float, float]]) -> list[tuple[float, float]]:
    """Call ``heatplan.hull_segments`` with the vertices as pairs."""
    return heatplan.hull_segments([(float(x), float(y)) for x, y in hull])


def plan_heat(
    problem: str,
    device: int,
    levels: np.ndarray,
    counts: np.ndarray,
    curve: np.ndarray,
    comfort_price: float,
    protection_price: float,
    heat_value_per_wh: float,
    time_limit_s: Optional[float],
) -> dict[str, Any]:
    """Call ``heatplan.plan_heat`` with a thermal device of a problem.

    Returns:
        ``plan``: what ``plan_heat`` returned; ``solver``: None if ``linprog`` was not called,
        else its ``status`` and ``message`` or the ``error`` class and ``message`` it raised.
    """
    solver: dict[str, Any] = {}

    def spy(*args: Any, **kwargs: Any) -> Any:
        try:
            result = _LINPROG(*args, **kwargs)
        except Exception as exc:
            solver.update(error=type(exc).__name__, message=str(exc))
            raise
        solver.update(status=int(result.status), message=str(result.message))
        return result

    heatplan.linprog = spy
    try:
        found = _PLAN_HEAT(
            ss.problem(problem).thermal[device],
            levels,
            counts,
            curve,
            comfort_price=comfort_price,
            protection_price=protection_price,
            heat_value_per_wh=heat_value_per_wh,
            time_limit_s=time_limit_s,
        )
    finally:
        heatplan.linprog = _LINPROG
    return {"plan": found, "solver": solver or None}


def _spy(
    case: Case, calls: dict[str, tuple[Any, ...]], problem: str, device: int, label: str
) -> Any:
    """Return a recorder of the ``plan_heat`` call of a move for one device."""
    task = ss.problem(problem)

    def spy(unit: Any, levels: Any, counts: Any, curve: Any, **kwargs: Any) -> Any:
        if unit is not task.thermal[device]:
            raise ValueError("the move passed another device than the target rebuilds")
        args = (
            problem,
            device,
            levels,
            counts,
            curve,
            kwargs["comfort_price"],
            kwargs["protection_price"],
            kwargs["heat_value_per_wh"],
            kwargs["time_limit_s"],
        )
        calls[label] = args
        return case.call(label, *args)["plan"]

    return spy


def _record_moves(case: Case, calls: dict[str, tuple[Any, ...]]) -> None:
    """Record the calls of ``plan_heat`` the moves make, keyed by their labels in ``calls``."""
    for problem, objective, settings in SETUPS:
        task = ss.problem(problem)
        ctx = MoveContext(task, ss.objective(problem, objective), ss.settings(settings))
        plan = checks.repair_plan(task, ss.plan(problem, 3))
        sim = simulate(task, plan)
        for device in range(len(task.thermal)):
            label = f"{problem}: {objective}, {settings}, device {device}"
            heatplan.plan_heat = _spy(case, calls, problem, device, label)
            try:
                ctx.plan_thermal(plan, sim, device)
            finally:
                heatplan.plan_heat = _PLAN_HEAT


def _changed(args: tuple[Any, ...], **changes: Any) -> tuple[Any, ...]:
    """Return the arguments of a ``plan_heat`` call with some replaced by name."""
    names = (
        "problem",
        "device",
        "levels",
        "counts",
        "curve",
        "comfort_price",
        "protection_price",
        "heat_value_per_wh",
        "time_limit_s",
    )
    return tuple(changes.get(name, value) for name, value in zip(names, args))


def _plan_heat_case() -> Case:
    case = Case(
        "search/heatplan/plan_heat",
        plan_heat,
        "heatplan.plan_heat as MoveContext.plan_thermal calls it for every thermal device of the "
        "setups, then the same inputs with time limits, other prices and broken input.",
    )
    calls: dict[str, tuple[Any, ...]] = {}
    _record_moves(case, calls)
    for label, args in list(calls.items()):
        case.call(f"{label}, time limit 600 s (not hit)", *_changed(args, time_limit_s=600.0))
    quarter = [args for label, args in calls.items() if label.startswith("quarter:")]
    heated = calls["heated: thermal, default, device 0"]
    office = calls["heated: thermal, default, device 1"]
    for limit in (1e-3, 1e-9, 0.0, -5.0):
        for args in quarter:
            case.call(
                f"quarter, device {args[1]}, time limit {limit!r} s (hit)",
                *_changed(args, time_limit_s=limit),
            )
    for args in quarter:  # the room above the comfort maximum: its price per slot hour shows
        curve = np.array(args[4])
        curve[:, :, 0] = -1e-4 * args[2]
        curve[:, :, 1] = curve[:, :, 0] + 0.01
        for price in (0.01, 0.3, 3.0):
            case.call(
                f"quarter, device {args[1]}, heat earns, comfort price {price}",
                *_changed(args, curve=curve, comfort_price=price),
            )
    case.call("heated, time limit NaN", *_changed(heated, time_limit_s=NAN))
    case.call("heated, negative comfort price", *_changed(heated, comfort_price=-0.5))
    case.call("office, negative comfort price", *_changed(office, comfort_price=-0.5))
    counts = np.array(heated[3])
    counts[2] = 0
    case.call("heated, a slot without levels", *_changed(heated, counts=counts))
    counts = np.array(heated[3])
    counts[5] = 100
    case.call("heated, counts beyond the levels", *_changed(heated, counts=counts))
    counts = np.array(heated[3])
    counts[5] = -2
    case.call("heated, negative count", *_changed(heated, counts=counts))
    case.call("heated, infinite comfort price", *_changed(heated, comfort_price=INF))
    case.call("heated, NaN heat value", *_changed(heated, heat_value_per_wh=NAN))
    case.call("heated, negative heat value", *_changed(heated, heat_value_per_wh=-0.25))
    case.call("heated, -0.0 heat value", *_changed(heated, heat_value_per_wh=-0.0))
    case.call("heated, zero prices", *_changed(heated, comfort_price=0.0, protection_price=0.0))
    curve = np.array(heated[4])
    curve[4, 2, 0] = NAN
    case.call("heated, NaN in the curve", *_changed(heated, curve=curve))
    curve = np.array(heated[4])
    curve[6, -1, 1] = NAN
    case.call("heated, NaN start price", *_changed(heated, curve=curve))
    curve = np.array(office[4])
    curve[:, :, 1] = curve[:, :, 0] - 1.0
    case.call("office, start cheaper than none", *_changed(office, curve=curve))
    case.call("heated, too few counts", *_changed(heated, counts=np.array(heated[3])[:3]))
    return case


def _hull_cases() -> list[Case]:
    hull = Case(
        "search/heatplan/lower_hull",
        lower_hull,
        "heatplan.lower_hull: points in and out of order, ties, lines, NaN, infinities, -0.0.",
    )
    rng = np.random.default_rng(20261216)
    points = {
        "empty": ([], []),
        "one point": ([2.0], [3.0]),
        "two points": ([0.0, 1.0], [1.0, 0.0]),
        "convex, ascending": ([0.0, 1.0, 2.0, 3.0], [4.0, 1.0, 0.5, 2.0]),
        "convex, shuffled": ([2.0, 0.0, 3.0, 1.0], [0.5, 4.0, 2.0, 1.0]),
        "concave": ([0.0, 1.0, 2.0, 3.0], [0.0, 2.0, 3.0, 3.5]),
        "on a line": ([0.0, 1.0, 2.0, 3.0], [0.0, 1.0, 2.0, 3.0]),
        "equal x, lower later": ([0.0, 1.0, 1.0, 2.0], [0.0, 2.0, 1.0, 3.0]),
        "equal x, higher later": ([0.0, 1.0, 1.0, 2.0], [0.0, 1.0, 2.0, 3.0]),
        "x within 1e-12": ([0.0, 1.0, 1.0 + 5e-13, 2.0], [0.0, 2.0, 1.0, 3.0]),
        "x just beyond 1e-12": ([0.0, 1.0, 1.0 + 2e-12, 2.0], [0.0, 2.0, 1.0, 3.0]),
        "-0.0 and 0.0": ([0.0, -0.0, 1.0], [1.0, 0.5, 2.0]),
        "NaN in x": ([0.0, NAN, 1.0, 2.0], [1.0, 0.0, 0.5, 2.0]),
        "NaN in y": ([0.0, 1.0, 2.0, 3.0], [1.0, NAN, 0.5, 2.0]),
        "infinite x": ([0.0, 1.0, INF], [1.0, 0.0, 2.0]),
        "infinite y": ([0.0, 1.0, 2.0], [1.0, INF, 2.0]),
        "y longer": ([0.0, 1.0], [1.0, 0.0, 5.0]),
        "y shorter": ([0.0, 1.0, 2.0], [1.0, 0.0]),
        "random 40": (rng.uniform(0.0, 5000.0, 40), rng.normal(0.0, 1.0, 40)),
        "random 40 on a grid": (np.round(rng.uniform(0.0, 10.0, 40)), rng.normal(0.0, 1.0, 40)),
    }
    for label, (x, y) in points.items():
        hull.call(label, np.array(x, dtype=float), np.array(y, dtype=float))
    segments = Case(
        "search/heatplan/hull_segments",
        hull_segments,
        "heatplan.hull_segments of hulls of lower_hull and of vertices with equal x.",
    )
    for label, (x, y) in points.items():
        if label != "y shorter":
            vertices = heatplan.lower_hull(np.array(x, dtype=float), np.array(y, dtype=float))
            segments.call(label, [list(vertex) for vertex in vertices])
    segments.call("equal x", [[1.0, 0.0], [1.0, 2.0]])
    segments.call("0.0 and -0.0", [[0.0, 0.0], [-0.0, 2.0]])
    segments.call("descending x", [[2.0, 0.0], [1.0, 2.0], [0.0, 3.0]])
    return [hull, segments]


def _levels_case() -> Case:
    case = Case(
        "search/heatplan/heat_levels",
        heat_levels,
        "heatplan.heat_levels for every thermal device of the setups and a device whose first two "
        "operating heats sum to infinity.",
    )
    for problem, _, _ in SETUPS:
        for device in range(len(ss.problem(problem).thermal)):
            case.call(f"{problem}, device {device}", problem, device)
    case.call("heated~huge, device 0", "heated~huge", 0)
    return case


def record() -> list[Case]:
    """Return the cases of the heat plan."""
    return [_levels_case(), *_hull_cases(), _plan_heat_case()]
