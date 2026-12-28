"""Golden cases of the heat plan of a thermal device, ``akkudoktoreos.optimization.search.heatplan``.

The calls of ``plan_heat`` are those ``moves.MoveContext.plan_thermal`` makes for every thermal
device of the setups, from a repaired random plan: while the move runs, the target puts a
recorder in place of ``plan_heat``. A call names its problem and device instead of the
``ThermalParams``; everything else is passed as the move passes it. The recorder also records
what ``linprog`` returned (status and message) or raised, so a replay proves the status of
every call, not only the ``None`` the reference returns for all of them, and the time limit
it was given.

- ``heat_levels``: every thermal device of the setups, also one that may never run.
- ``lower_hull``, ``hull_segments``: points in and out of order, ties in x within 1e-12, three
  points on a line, NaN, infinities, -0.0, too few points; equal x of a segment
  (``ZeroDivisionError``).
- ``heat_levels``: also a device whose first two operating heats sum to infinity
  (``heated~huge``: the reference adds 1e308 and 1.1e308 first, so the midpoint is
  infinite; halving each operand first would give 1.05e308).
- ``plan_heat``: the calls of the moves without a time limit and with one that is not hit
  (600 s, the same result), an infeasible program (status 2, ``heated~fixed``), unbounded
  programs (a negative comfort price, a slot without levels), a curve where heat earns (the
  room above the comfort maximum), a curve whose optimum depends on the order of the comfort
  rows (``swap``), non-finite input, a device that may never run, a NaN time limit, and the
  errors of inputs of other lengths and dimensions in the order the reference meets them.
- ``plan_heat_timed_out``: the quarter inputs with time limits of 1 ms and below, solved by a
  stand-in for ``linprog`` that answers status 1 (the time limit) with the message of HiGHS:
  whether HiGHS itself reaches a limit of 1 ms depends on the speed of the machine, so no case
  solves with a limit it may reach. The stand-in records the limit it got (smaller limits are
  clamped to 1 ms).
- ``plan_heat_answered``: the ``swap`` inputs of ``heated`` device 0, solved by a stand-in
  for ``linprog`` that answers a given status, message and solution: solutions of other
  lengths than the slots, which ``np.clip`` broadcasts with the heat limits or refuses, a
  status other than 0 with a solution, and status 0 without one.
"""

from typing import Any, Optional

import numpy as np

from scipy.optimize import OptimizeResult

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
    ("heated~zero", "thermal", "default"),
)


def heat_levels(problem: str, device: int) -> tuple[np.ndarray, np.ndarray]:
    """Call ``heatplan.heat_levels`` with a thermal device of a problem."""
    return heatplan.heat_levels(ss.problem(problem).thermal[device])


def first_heat_w(problem: str, device: int) -> np.ndarray:
    """Call ``heatplan.first_heat_w`` with a thermal device of a problem."""
    return heatplan.first_heat_w(ss.problem(problem).thermal[device])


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
        else its ``status`` and ``message`` or the ``error`` class and ``message`` it raised,
        and the ``time_limit`` option it got (None for none).
    """
    solver: dict[str, Any] = {}

    def spy(*args: Any, **kwargs: Any) -> Any:
        limit = kwargs["options"].get("time_limit")
        try:
            result = _LINPROG(*args, **kwargs)
        except Exception as exc:
            solver.update(error=type(exc).__name__, message=str(exc), time_limit=limit)
            raise
        solver.update(status=int(result.status), message=str(result.message), time_limit=limit)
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


# What HiGHS answers to a solve that reaches its time limit (a solve of the quarter inputs with
# 1 ms on the recording machine).
TIMED_OUT = (
    "Time limit reached. (HiGHS Status 13: model_status is Time limit reached; "
    "primal_status is None)"
)


def plan_heat_timed_out(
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
    """Call ``heatplan.plan_heat`` with a stand-in for ``linprog`` that reaches the time limit.

    Returns:
        ``plan``: what ``plan_heat`` returned; ``time_limit``: the ``time_limit`` option the
        stand-in got (None for none). The stand-in returns status 1, ``TIMED_OUT`` and no
        solution, as HiGHS does when it reaches the limit.
    """
    got: dict[str, Any] = {}

    def stand_in(*args: Any, **kwargs: Any) -> OptimizeResult:
        got["time_limit"] = kwargs["options"].get("time_limit")
        result: OptimizeResult = OptimizeResult()
        result.update(x=None, status=1, message=TIMED_OUT, success=False)
        return result

    heatplan.linprog = stand_in  # type: ignore[assignment]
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
    return {"plan": found, "time_limit": got.get("time_limit")}


def plan_heat_answered(
    problem: str,
    device: int,
    levels: np.ndarray,
    counts: np.ndarray,
    curve: np.ndarray,
    comfort_price: float,
    protection_price: float,
    heat_value_per_wh: float,
    time_limit_s: Optional[float],
    status: int,
    message: str,
    x: Optional[np.ndarray],
) -> Any:
    """Call ``heatplan.plan_heat`` with a stand-in for ``linprog`` that answers as given.

    The stand-in returns ``status``, ``message`` and the solution ``x`` (a copy of it, or
    None).

    Returns:
        What ``plan_heat`` returned.
    """

    def stand_in(*args: Any, **kwargs: Any) -> OptimizeResult:
        result: OptimizeResult = OptimizeResult()
        solution = None if x is None else np.array(x, dtype=float)
        result.update(x=solution, status=status, message=message, success=status == 0)
        return result

    heatplan.linprog = stand_in  # type: ignore[assignment]
    try:
        return _PLAN_HEAT(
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


# The factors of the curve of ``heated`` device 0 whose optimum depends on the order of the
# comfort rows (iteration 468 of a search for such a curve): the curve is ``slope`` times the
# levels times 1e-4 without a start, plus ``start`` with one.
SWAP_SLOPE: tuple[float, ...] = (-1.0, -1.0, 0.0, 0.0, 1.0, 1.0, -1.0, -1.0, 1.0, 0.0, -1.0, 0.0)
SWAP_SLOPE += (0.0, -1.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0, 1.0, -1.0, -1.0, 0.0)
SWAP_START: tuple[float, ...] = (1.0, 0.01, 1.0, 0.01, 0.0, 1.0, 1.0, 0.01, 0.0, 0.0, 0.01, 0.0)
SWAP_START += (1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.01)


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


def _plan_heat_case(calls: dict[str, tuple[Any, ...]]) -> Case:
    case = Case(
        "search/heatplan/plan_heat",
        plan_heat,
        "heatplan.plan_heat as MoveContext.plan_thermal calls it for every thermal device of the "
        "setups, then the same inputs with a time limit that is not hit, other prices and broken "
        "input.",
    )
    _record_moves(case, calls)
    for label, args in list(calls.items()):
        case.call(f"{label}, time limit 600 s (not hit)", *_changed(args, time_limit_s=600.0))
    quarter = [args for label, args in calls.items() if label.startswith("quarter:")]
    heated = calls["heated: thermal, default, device 0"]
    office = calls["heated: thermal, default, device 1"]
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
    _input_calls(case, heated)
    return case


def _swap(heated: tuple[Any, ...]) -> tuple[Any, ...]:
    """Return the call of ``heated`` device 0 with the ``swap`` curve (see ``SWAP_SLOPE``).

    The call has the levels and counts of ``heat_levels``, a comfort price of 1 and no other
    price.
    """
    levels, counts = heatplan.heat_levels(ss.problem("heated").thermal[0])
    curve = np.zeros((*levels.shape, 2))
    curve[:, :, 0] = np.asarray(SWAP_SLOPE)[:, None] * levels * 1e-4
    curve[:, :, 1] = curve[:, :, 0] + np.asarray(SWAP_START)[:, None]
    swap = _changed(
        heated, levels=levels, counts=counts, curve=curve, comfort_price=1.0, protection_price=0.0
    )
    return _changed(swap, heat_value_per_wh=0.0, time_limit_s=None)


def _input_calls(case: Case, heated: tuple[Any, ...]) -> None:
    """Record ``plan_heat`` of ``heated`` device 0 with inputs of other dimensions and lengths.

    The levels and counts of ``heat_levels`` and the ``swap`` curve (see ``SWAP_SLOPE``),
    solved with a comfort price of 1 and no other price.
    """
    swap = _swap(heated)
    levels, counts, curve = swap[2], swap[3], swap[4]
    zero = np.zeros_like(counts)
    inputs: dict[str, dict[str, Any]] = {
        "swap": {},
        "levels of one dimension": {"levels": levels.ravel()},
        "levels of no dimension": {"levels": np.array(1.0)},
        "curve of two dimensions": {"curve": curve[:, :, 0].copy()},
        "curve of one dimension": {"curve": curve.ravel()},
        "curve of no dimension": {"curve": np.array(1.0)},
        "no counts, levels of one dimension": {"levels": levels.ravel(), "counts": counts[:0]},
        "counts of -2**63": {"counts": np.full_like(counts, -(2**63))},
        "counts of 2**62": {"counts": np.full_like(counts, 2**62)},
        "no curve parts": {"curve": curve[:, :, 0:0].copy()},
        "curve without levels": {"curve": curve[:, :0].copy()},
        "one curve part, no counts": {"curve": curve[:, :, :1].copy(), "counts": zero},
        "levels of three dimensions": {"levels": levels[:, :, None]},
        "levels of three dimensions, no counts": {"levels": levels[:, :, None], "counts": zero},
        "levels of three dimensions, none in the last": {"levels": np.zeros((24, 5, 0))},
        "levels of three dimensions, more in the last": {
            "levels": np.repeat(levels[:, :, None], 7, axis=2)
        },
        "levels of four dimensions": {"levels": levels[:, :, None, None]},
        "levels of four dimensions, none in the third": {"levels": np.zeros((24, 5, 0, 3))},
        "curve of four dimensions": {"curve": curve[:, :, :, None]},
        "curve of four dimensions, short": {"curve": curve[:, :3, :, None].copy()},
        "curve of four dimensions, no counts": {"curve": curve[:, :, :, None], "counts": zero},
        "curve of four dimensions, two in the last, no counts": {
            "curve": np.repeat(curve[:, :, :, None], 2, axis=3),
            "counts": zero,
        },
        "curve of four dimensions, none in the last, no counts": {
            "curve": np.zeros((24, 5, 2, 0)),
            "counts": zero,
        },
        "curve of five dimensions, no counts": {
            "curve": curve[:, :, :, None, None],
            "counts": zero,
        },
        "levels of three, curve of four dimensions": {
            "levels": levels[:, :, None],
            "curve": curve[:, :, :, None],
        },
    }
    starts = curve[:, :, :, None].copy()
    starts[:, :, 1] = starts[:, :, 0] - 1.0
    inputs["curve of four dimensions, start cheaper, no counts"] = {"curve": starts, "counts": zero}
    for label, changes in inputs.items():
        case.call(f"heated, {label}", *_changed(swap, **changes))


def _timed_out_case(calls: dict[str, tuple[Any, ...]]) -> Case:
    case = Case(
        "search/heatplan/plan_heat_timed_out",
        plan_heat_timed_out,
        "heatplan.plan_heat of the quarter inputs with time limits of 1 ms and below, solved by "
        "a stand-in for linprog that reaches the time limit (status 1).",
    )
    quarter = [args for label, args in calls.items() if label.startswith("quarter:")]
    for limit in (1e-3, 1e-9, 0.0, -5.0):
        for args in quarter:
            case.call(
                f"quarter, device {args[1]}, time limit {limit!r} s",
                *_changed(args, time_limit_s=limit),
            )
    return case


def _answered_case(calls: dict[str, tuple[Any, ...]]) -> Case:
    case = Case(
        "search/heatplan/plan_heat_answered",
        plan_heat_answered,
        "heatplan.plan_heat of the swap inputs of heated device 0, solved by a stand-in for "
        "linprog that answers a given status, message and solution.",
    )
    swap = _swap(calls["heated: thermal, default, device 0"])
    slots = len(swap[3])
    answers: dict[str, tuple[int, str, Optional[np.ndarray]]] = {
        f"status 0, {slots} zeros": (0, "OK", np.zeros(slots)),
        "status 0, one value of 1e9": (0, "OK", np.array([1e9])),
        f"status 0, {slots + 1} values of 500": (0, "OK", np.full(slots + 1, 500.0)),
        f"status 0, {slots - 1} zeros": (0, "OK", np.zeros(slots - 1)),
        "status 0, no value": (0, "OK", np.zeros(0)),
        # A status other than 0 keeps the plan also where a solution is present.
        f"status 1, {slots} zeros": (1, TIMED_OUT, np.zeros(slots)),
        f"status 2, {slots} values of 500": (
            2,
            "The problem is infeasible.",
            np.full(slots, 500.0),
        ),
        "status 0, no solution": (0, "OK", None),
    }
    for label, answer in answers.items():
        case.call(f"heated, swap, {label}", *swap, *answer)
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


def _first_heat_case() -> Case:
    case = Case(
        "search/heatplan/first_heat_w",
        first_heat_w,
        "heatplan.first_heat_w for every thermal device of the setups: tables that start with "
        "heat and tables that start at 0 W, and a device that may never run.",
    )
    for problem, _, _ in SETUPS:
        for device in range(len(ss.problem(problem).thermal)):
            case.call(f"{problem}, device {device}", problem, device)
    case.call("heated~huge, device 0", "heated~huge", 0)
    return case


def record() -> list[Case]:
    """Return the cases of the heat plan."""
    calls: dict[str, tuple[Any, ...]] = {}
    plan_heat_case = _plan_heat_case(calls)
    return [
        _levels_case(),
        _first_heat_case(),
        *_hull_cases(),
        plan_heat_case,
        _timed_out_case(calls),
        _answered_case(calls),
    ]
