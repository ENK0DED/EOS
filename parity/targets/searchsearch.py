"""Golden cases of the search itself, ``akkudoktoreos.optimization.search.search``.

Calls name their problem, objective settings and search settings (``searchscenarios``); a
call changes named settings with ``changes`` (``dataclasses.replace``).

The search reads ``time.perf_counter()`` and runs its starts in threads. A call with a
``clock`` ``[start, step]`` replaces both for the call: the clock reads ``start + step * n``
at its n-th reading (from 0), and the starts run one after the other in their order (a
synchronous executor: ``submit`` runs the search at once). That makes a run with a time
budget and the seconds of the statistics reproducible; ``clock_calls`` records the number of
readings, and the call appends it to ``clock`` (recorded as the argument after the call), so
that it is recorded also where the search raises. A call without a clock keeps both, and its seconds are recorded by phase only
(``None`` for the values): without a time budget the rest of the result does not depend on
the clock or the threads. With a clock and a time budget, every heat plan gets at least one
second of the budget (the recorder checks it), as the solver of the heat plan measures its
time limit on the real clock.

- ``defaults``: ``SearchStats()``, the stop reasons, a ``DeviceRef`` and ``__all__``.
- ``device_search``: the space and settings of every setup with and without settings of its
  own; an objective of another problem, of an equal copy, a space of the wrong length.
- ``first_changed_slot``: a random plan against copies changed in one array at one slot,
  in appliance starts (also from and to -1 and between negative values), with NaN; the idle
  plan of ``house`` against its copy; arrays of other shapes (numpy broadcasts or raises),
  also empty appliance starts whose broadcast shape numpy's iterator or output refuses.
- ``cheapest_valid``: totals with ties, NaN, ``-0.0`` and ``0.0``, descending runs with equal
  stretches, up to 400 candidates with NaN (where Python's ``sorted`` keeps an order of its
  own: binary insertion below 64, the merges of timsort with galloping from 64 on) and
  without; ``checked`` lists the candidates in the order they were checked.
- ``cheapest_valid_runs``: two ascending runs with a descent between them whose merge
  gallops (long streaks of one run), also with NaN.
- ``order`` and ``pairs``: the devices of every setup in both orders and every thermal order,
  and every pair move.
- ``solve``: every setup from scratch, also the variants ``heated~fixed``, ``heated~blocked``
  and ``many~away``; ``solve_long``: the larger ``~long`` problems; ``solve_real``: runs on
  the real clock and threads.
- ``solve_settings``, ``solve_warm``, ``solve_events``: on ``LIGHT`` (fewer starts than the
  defaults) settings of their own; warm starts from a repaired random plan and from the
  shifted result of a search, with and without the comparison and with margins; events, also
  of a device the problem does not have and of a kind the search does not know.
- ``solve_budget``: time budgets from 0 to beyond the run (each a point of the run of the same
  setup without a budget), negative, NaN and infinite.
"""

import math
from contextlib import contextmanager
from dataclasses import replace
from types import SimpleNamespace
from typing import Any, Callable, Iterator, Optional

import numpy as np

from akkudoktoreos.optimization import search as package
from akkudoktoreos.optimization.kernel import Plan, PlanningProblem
from akkudoktoreos.optimization.objective import (
    Objective,
    ObjectiveSettings,
)
from akkudoktoreos.optimization.search import actions as actions_module
from akkudoktoreos.optimization.search import search as search_module
from akkudoktoreos.optimization.search.moves import MoveContext
from akkudoktoreos.optimization.search.search import (
    STOP_CONVERGED,
    STOP_MAX_PASSES,
    STOP_TIME,
    DeviceRef,
    DeviceSearch,
    SearchStats,
    _first_changed_slot,
    _Outcome,
)
from akkudoktoreos.optimization.search.settings import SearchSettings
from akkudoktoreos.optimization.search.warmstart import empty_plan, shift_plan
from parity.case import Case
from parity.targets import searchscenarios as ss
from parity.targets.searchbasics import _space

SEED = 20261224
NAN = float("nan")
Schedules = Optional[list[tuple[list[np.ndarray], int]]]


class _StepClock:
    """A clock that reads ``start + step * n`` at its n-th reading."""

    def __init__(self, start: float, step: float) -> None:
        self.start = start
        self.step = step
        self.calls = 0

    def perf_counter(self) -> float:
        value = self.start + self.step * self.calls
        self.calls += 1
        return value


class _Done:
    """The result of a call run at once."""

    def __init__(self, function: Callable[..., Any], arguments: tuple[Any, ...]) -> None:
        self._error: Optional[BaseException] = None
        self._value: Any = None
        try:
            self._value = function(*arguments)
        except BaseException as error:  # noqa: BLE001 - raised again by result()
            self._error = error

    def result(self) -> Any:
        if self._error is not None:
            raise self._error
        return self._value


class _Sequential:
    """An executor that runs every submitted call at once, in order."""

    def __init__(self, max_workers: Optional[int] = None) -> None:
        del max_workers

    def __enter__(self) -> "_Sequential":
        return self

    def __exit__(self, *exception: object) -> None:
        return None

    def submit(self, function: Callable[..., Any], *arguments: Any) -> _Done:
        return _Done(function, arguments)


@contextmanager
def _scripted(clock: Optional[_StepClock], limits: list[Optional[float]]) -> Iterator[None]:
    """Give the search the clock and a synchronous executor; collect the heat time limits."""
    saved = (search_module.time, search_module.ThreadPoolExecutor, MoveContext.plan_thermal)
    saved_actions_time = actions_module.time
    original = MoveContext.plan_thermal

    def plan_thermal(
        self: MoveContext, plan: Plan, sim: Any, device: int, time_limit_s: Optional[float] = None
    ) -> Optional[Plan]:
        limits.append(time_limit_s)
        return original(self, plan, sim, device, time_limit_s=time_limit_s)

    if clock is not None:
        search_module.time = SimpleNamespace(perf_counter=clock.perf_counter)  # type: ignore[assignment]
        # release_pv_limit reads the same clock for its deadline.
        actions_module.time = search_module.time
        search_module.ThreadPoolExecutor = _Sequential  # type: ignore[assignment,misc]
    MoveContext.plan_thermal = plan_thermal  # type: ignore[method-assign]
    try:
        yield
    finally:
        search_module.time, search_module.ThreadPoolExecutor, MoveContext.plan_thermal = saved  # type: ignore[misc,method-assign]
        actions_module.time = saved_actions_time


def _tally(table: dict[str, Any], values: bool = True) -> list[list[Any]]:
    return [[key, value if values else None] for key, value in table.items()]


def _stats(stats: SearchStats, seconds: bool = True) -> dict[str, Any]:
    """Return the statistics; the dicts as ``[key, value]`` pairs in their order."""
    return {
        "passes": stats.passes,
        "accepted": _tally(stats.accepted),
        "rejected": _tally(stats.rejected),
        "unchanged": _tally(stats.unchanged),
        "pruned": _tally(stats.pruned),
        "excess_eur": _tally(stats.excess_eur),
        "excess_max_eur": _tally(stats.excess_max_eur),
        "clipped_slots": stats.clipped_slots,
        "seconds": _tally(stats.seconds, seconds),
        "full_simulations": stats.full_simulations,
        "partial_simulations": stats.partial_simulations,
        "stop": stats.stop,
        "starts": stats.starts,
        "winner": stats.winner,
        "failed_heat_sources": sorted(stats.failed_heat_sources),
    }


def _settings(name: Optional[str], changes: dict[str, Any]) -> Optional[SearchSettings]:
    if name is None:
        return None
    return replace(ss.settings(name), **changes)


def defaults() -> dict[str, Any]:
    """Return ``SearchStats()``, the stop reasons, a ``DeviceRef`` and the exports."""
    reference = DeviceRef("battery", 0)
    return {
        "stats": _stats(SearchStats()),
        "stops": [STOP_CONVERGED, STOP_MAX_PASSES, STOP_TIME],
        "device_ref": {"kind": reference.kind, "index": reference.index},
        "exports": list(package.__all__),
    }


def device_search(
    problem: str,
    objective: str,
    objective_problem: str,
    copy: bool,
    schedules: Schedules,
    settings: Optional[str],
) -> dict[str, Any]:
    """Build ``DeviceSearch``; ``copy`` gives it an equal copy of the problem."""
    task = ss.problem(problem)
    if copy:
        task = replace(task)
    search = DeviceSearch(
        task, ss.objective(objective_problem, objective), _space(schedules), _settings(settings, {})
    )
    return {"space": search.space, "settings": search.settings}


def first_changed_slot(old: Plan, new: Plan) -> Optional[int]:
    """Call ``search._first_changed_slot``."""
    return _first_changed_slot(old, new)


def cheapest_valid(totals: list[float], valid: list[bool]) -> dict[str, Any]:
    """Call ``DeviceSearch._cheapest_valid`` on outcomes of the given totals and validity.

    The outcomes share a plan of ``small`` that passes the check or one that does not; the
    candidates are numbered by position, ``checked`` lists them as they were checked.
    """
    problem = ss.problem("small")
    search = DeviceSearch(problem, ss.objective("small", "fixed"))
    good = empty_plan(problem)
    bad = good.copy()
    bad.battery_grid_charge[0, 0] = 0.123
    sim = search_module.simulate(problem, good)
    breakdown = search.objective.evaluate(good, sim)
    outcomes = [
        _Outcome(
            good if ok else bad,
            sim,
            replace(breakdown, total_eur=total),
            breakdown,
            [],
            SearchStats(),
        )
        for total, ok in zip(totals, valid, strict=True)
    ]
    checked: list[int] = []
    passes = search._passes_check

    def spy(outcome: _Outcome) -> bool:
        checked.append(next(i for i, o in enumerate(outcomes) if o is outcome))
        return passes(outcome)

    search._passes_check = spy  # type: ignore[method-assign]
    best, flag = search._cheapest_valid(outcomes)
    chosen = next(i for i, o in enumerate(outcomes) if o is best)
    return {"checked": checked, "chosen": chosen, "valid": flag}


def order(
    problem: str, objective: str, settings: str, changes: dict[str, Any], name: str
) -> list[list[Any]]:
    """Return ``DeviceSearch._order`` for the order ``name``."""
    search = DeviceSearch(
        ss.problem(problem), ss.objective(problem, objective), None, _settings(settings, changes)
    )
    search._order_name = name
    return [[device.kind, device.index] for device in search._order()]


def pairs(problem: str, objective: str, settings: str, changes: dict[str, Any]) -> list[list[Any]]:
    """Return ``DeviceSearch._pairs`` of the pair moves of the settings."""
    chosen = replace(ss.settings(settings), **changes)
    search = DeviceSearch(ss.problem(problem), ss.objective(problem, objective), None, chosen)
    return [
        [kind, [first.kind, first.index], [second.kind, second.index]]
        for kind, first, second in search._pairs(chosen.pair_moves)
    ]


def _run(
    problem: str,
    objective: str,
    settings: Optional[str],
    changes: dict[str, Any],
    start: Optional[Plan],
    affected: list[list[Any]],
    clock: Optional[list[float]],
) -> tuple[Any, Optional[int], list[Optional[float]]]:
    search = DeviceSearch(
        ss.problem(problem), ss.objective(problem, objective), None, _settings(settings, changes)
    )
    stepper = _stepper(clock)
    result, limits = _solve_on(search, start, affected, stepper)
    return result, None if stepper is None else stepper.calls, limits


def _stepper(clock: Optional[list[float]]) -> Optional[_StepClock]:
    """Return the scripted clock of ``[start, step]``, None for the real clock."""
    return None if clock is None else _StepClock(clock[0], clock[1])


def _solve_on(
    search: DeviceSearch,
    start: Optional[Plan],
    affected: list[list[Any]],
    stepper: Optional[_StepClock],
) -> tuple[Any, list[Optional[float]]]:
    limits: list[Optional[float]] = []
    with _scripted(stepper, limits):
        result = search.solve(start, affected=[DeviceRef(kind, index) for kind, index in affected])
    return result, limits


def _solve_counted(
    search: DeviceSearch,
    start: Optional[Plan],
    affected: list[list[Any]],
    clock: Optional[list[float]],
) -> tuple[Any, Optional[int]]:
    """Run ``solve``; on a scripted clock append the number of readings to ``clock``.

    The count is appended also when the search raises, so that it is recorded with the
    exception (the argument after the call).
    """
    stepper = _stepper(clock)
    try:
        result, _ = _solve_on(search, start, affected, stepper)
    finally:
        if clock is not None and stepper is not None:
            clock.append(stepper.calls)
    return result, None if stepper is None else stepper.calls


def _result(result: Any, calls: Optional[int], seconds: bool) -> dict[str, Any]:
    return {
        "plan": result.plan,
        "objective": result.objective,
        "start_objective": result.start_objective,
        "stats": _stats(result.stats, seconds),
        "trace": result.trace,
        "violations": result.violations,
        "clock_calls": calls,
    }


def solve(
    problem: str,
    objective: str,
    settings: Optional[str],
    changes: dict[str, Any],
    start: Optional[Plan],
    affected: list[list[Any]],
    clock: Optional[list[float]],
) -> dict[str, Any]:
    """Call ``DeviceSearch.solve``; see the module for ``clock``."""
    search = DeviceSearch(
        ss.problem(problem), ss.objective(problem, objective), None, _settings(settings, changes)
    )
    result, calls = _solve_counted(search, start, affected, clock)
    return _result(result, calls, clock is not None)


def solve_large_event(
    problem: str, objective: str, kind: str, excess: int, clock: list[float]
) -> dict[str, Any]:
    """Call ``solve`` with the default settings and the event device ``kind`` ``2**63 + excess``.

    The index is given as its excess over 2**63: an int of the golden files has 64 bits.
    """
    return solve(problem, objective, "default", {}, None, [[kind, 2**63 + excess]], clock)


def solve_given(
    problem: PlanningProblem,
    objective: ObjectiveSettings,
    settings: SearchSettings,
    start: Optional[Plan],
    affected: list[list[Any]],
    clock: Optional[list[float]],
) -> dict[str, Any]:
    """Call ``DeviceSearch.solve`` on a problem, objective settings and settings given whole."""
    search = DeviceSearch(problem, Objective(problem, objective), None, settings)
    result, calls = _solve_counted(search, start, affected, clock)
    return _result(result, calls, clock is not None)


def _structure_cases() -> list[Case]:
    rng = np.random.default_rng(SEED)
    cases = []
    defaults_case = Case(
        "search/search/defaults", defaults, "SearchStats(), the stops, DeviceRef, __all__."
    )
    defaults_case.call("defaults")
    cases.append(defaults_case)

    construct = Case(
        "search/search/device_search",
        device_search,
        "DeviceSearch.__init__: space, settings, errors.",
    )
    for problem, objective in ss.SETUPS:
        construct.call(f"{problem}: {objective}", problem, objective, problem, False, None, None)
    construct.call("many: fewer", "many", "targets", "many", False, None, "fewer")
    construct.call("objective of another problem", "many", "none", "house", False, None, None)
    construct.call("objective of an equal copy", "many", "targets", "many", True, None, None)
    construct.call("space without schedules", "many", "targets", "many", False, [], None)
    construct.call(
        "space for an appliance too many",
        "house",
        "none",
        "house",
        False,
        [([np.arange(48), np.arange(48)], 0), ([np.arange(4)], 1)],
        None,
    )
    cases.append(construct)

    changed = Case(
        "search/search/first_changed_slot", first_changed_slot, "search._first_changed_slot."
    )
    for problem in ("many", "quarter", "heated", "small", "moment"):
        old = ss.plan(problem, 0)
        changed.call(f"{problem}, equal", old, old.copy())
        for field in (
            "battery_grid_charge",
            "battery_discharge_limit",
            "battery_pv_charge",
            "battery_export",
            "vehicle_charge",
            "thermal_heat_w",
        ):
            values = getattr(old, field)
            if not values.size:
                continue
            for slot in sorted({0, values.shape[1] // 2, values.shape[1] - 1}):
                new = old.copy()
                getattr(new, field)[-1, slot] += 0.25
                changed.call(f"{problem}, {field} at {slot}", old, new)
            nan_old, nan_new = old.copy(), old.copy()
            getattr(nan_old, field)[0, -1] = NAN
            getattr(nan_new, field)[0, -1] = NAN
            changed.call(f"{problem}, NaN in {field}", nan_old, nan_new)
        starts = old.appliance_starts
        if starts.size:
            for before, after in ((3, 7), (7, 3), (-1, 5), (5, -1), (-1, -2), (0, -1)):
                a, b = old.copy(), old.copy()
                a.appliance_starts[-1, -1] = before
                b.appliance_starts[-1, -1] = after
                changed.call(f"{problem}, appliance start {before} to {after}", a, b)
            a, b = old.copy(), old.copy()
            a.appliance_starts[-1, -1], b.appliance_starts[-1, -1] = -1, -3
            if b.battery_grid_charge.size:
                b.battery_grid_charge[0, -1] += 0.5
            changed.call(f"{problem}, negative starts and a late change", a, b)
    house = Plan.idle(ss.problem("house"))
    changed.call("house: the idle plan against its copy", house, house.copy())
    # Arrays of other shapes, as a direct caller can pass them: numpy broadcasts them or
    # raises, also where the flags of the width take the result in place.
    small = Plan.idle(ss.problem("small"))
    late = small.copy()
    late.battery_grid_charge[0, 4] = 0.5
    shaped: list[tuple[str, Plan, Plan]] = [
        (
            "an empty heat array of 7 columns",
            replace(small, thermal_heat_w=np.zeros((0, 7))),
            small,
        ),
        ("an empty heat array of 0 columns", replace(small, thermal_heat_w=np.zeros((0, 0))), late),
        (
            "a battery array of one column in the new plan",
            late,
            replace(small, battery_grid_charge=np.full((1, 1), 0.5)),
        ),
        (
            "a battery array of two rows in the new plan",
            small,
            replace(late, battery_grid_charge=np.vstack([late.battery_grid_charge] * 2)),
        ),
        (
            "a battery array of five columns in the new plan",
            small,
            replace(small, battery_grid_charge=np.zeros((1, 5))),
        ),
        (
            "battery arrays of one dimension",
            replace(small, battery_grid_charge=small.battery_grid_charge[0].copy()),
            replace(late, battery_grid_charge=late.battery_grid_charge[0].copy()),
        ),
        (
            "battery arrays of three dimensions",
            replace(small, battery_grid_charge=small.battery_grid_charge[..., None].copy()),
            replace(late, battery_grid_charge=late.battery_grid_charge[..., None].copy()),
        ),
        (
            "no array of two dimensions",
            replace(
                small,
                vehicle_charge=np.zeros(0),
                thermal_heat_w=np.zeros(0),
                **{
                    name: getattr(small, name)[0].copy()
                    for name in (
                        "battery_grid_charge",
                        "battery_discharge_limit",
                        "battery_pv_charge",
                        "battery_export",
                    )
                },
            ),
            small,
        ),
    ]
    many = Plan.idle(ss.problem("many"))
    starts = many.appliance_starts
    moved = starts.copy()
    moved[:, -1] = 3
    shaped += [
        (
            "appliance starts of one column in the new plan",
            replace(many, appliance_starts=moved),
            replace(many, appliance_starts=moved[:, :1].copy()),
        ),
        (
            "appliance starts of one more column in the new plan",
            many,
            replace(many, appliance_starts=np.hstack([starts, starts[:, :1]])),
        ),
        (
            "appliance starts of one dimension in the old plan",
            replace(many, appliance_starts=starts[0].copy()),
            replace(many, appliance_starts=moved),
        ),
    ]
    # Empty appliance starts whose broadcast shape numpy's iterator or output refuses: the
    # lengths are multiplied in the order of the axes (a later 0 does not help), then the
    # output of booleans takes the lengths other than 0.
    for old_shape, new_shape in (
        ((2**30, 1, 0), (1, 2**30, 0)),
        ((2**32, 1, 0), (1, 2**32, 0)),
        ((2**31, 1, 0), (1, 2**32, 0)),
        ((0, 2**32, 1), (0, 1, 2**32)),
    ):
        shaped.append(
            (
                f"empty appliance starts of shapes {old_shape} and {new_shape}",
                replace(many, appliance_starts=np.empty(old_shape, dtype=np.int64)),
                replace(many, appliance_starts=np.empty(new_shape, dtype=np.int64)),
            )
        )
    for label, old_plan, new_plan in shaped:
        changed.call(f"small and many: {label}", old_plan, new_plan)
    cases.append(changed)

    cheapest = Case(
        "search/search/cheapest_valid",
        cheapest_valid,
        "DeviceSearch._cheapest_valid: sorted by total.",
    )
    lists: list[tuple[str, list[float]]] = [
        ("one", [1.0]),
        ("ties", [2.0, 1.0, 2.0, 1.0, 1.0]),
        ("signed zeros", [0.0, -0.0, 0.0, -1.0, -0.0]),
        ("NaN first", [NAN, 3.0, 1.0, 2.0]),
        ("NaN last", [3.0, 1.0, 2.0, NAN]),
        ("NaN inside", [3.0, NAN, 1.0, NAN, 2.0, 0.5]),
        ("all NaN", [NAN, NAN, NAN]),
        ("descending with equal stretches", [5.0, 5.0, 4.0, 3.0, 3.0, 3.0, 1.0, 2.0, 0.0]),
        ("equal then smaller", [2.0, 2.0, 2.0, 1.0, 1.0, 3.0]),
        ("ascending then smaller", [1.0, 2.0, 3.0, 0.5, 2.5]),
    ]
    for size in (20, 63):
        values = rng.integers(0, 6, size).astype(float)
        values[rng.random(size) < 0.2] = NAN
        lists.append((f"{size} with NaN", [float(value) for value in values]))
    for size in (64, 150):
        lists.append((f"{size} without NaN", [float(value) for value in rng.integers(0, 20, size)]))
    for tag, totals in lists:
        cheapest.call(f"{tag}, none valid", totals, [False] * len(totals))
        valid = [bool(flag) for flag in rng.random(len(totals)) < 0.3]
        cheapest.call(f"{tag}, some valid", totals, valid)
    # 64 candidates and more with NaN: the merges of CPython's timsort decide the order. A
    # generator of their own keeps the draws of the lists above.
    long_rng = np.random.default_rng(SEED + 64)
    long_lists: list[tuple[str, list[float]]] = []
    for size in (64, 65, 150, 400):
        values = long_rng.integers(0, 6, size).astype(float)
        values[long_rng.random(size) < 0.2] = NAN
        long_lists.append((f"{size} with NaN", [float(value) for value in values]))
    # An ascending list around a NaN: no comparison with the NaN is a descent, so CPython's
    # sort finds one run of 201 elements in 200 comparisons and merges nothing.
    runs = [float(value) for value in range(100)] + [NAN] + [float(v) for v in range(50, 150)]
    long_lists.append(("two ascending runs around NaN", runs))
    long_lists.append(("a descending run of 80 then NaN", [*map(float, range(80, 0, -1)), NAN]))
    for tag, totals in long_lists:
        cheapest.call(f"{tag}, none valid", totals, [False] * len(totals))
        valid = [bool(flag) for flag in long_rng.random(len(totals)) < 0.3]
        cheapest.call(f"{tag}, some valid", totals, valid)
    cases.append(cheapest)

    # Two runs with a real descent between them, whose merge has long streaks of one run:
    # CPython's sort gallops there (from 7 wins in a row on).
    runs_case = Case(
        "search/search/cheapest_valid_runs",
        cheapest_valid,
        "DeviceSearch._cheapest_valid of two ascending runs that merge with galloping.",
    )
    above = [float(value) for value in range(100, 200)]
    below = [float(value) for value in range(100)]
    with_nan = [*above, *below]
    with_nan[50] = with_nan[150] = NAN
    streaks = [
        *(float(value) for value in range(0, 400, 2)),
        *(float(value) for value in range(1, 41, 2)),
        *(float(value) for value in range(1000, 1100)),
    ]
    for tag, totals in (
        ("the second run of 100 below the first", [*above, *below]),
        ("the second run below the first, a NaN in each", with_nan),
        ("200 even, then 20 odd among them and 100 above all", streaks),
    ):
        runs_case.call(f"{tag}, none valid", totals, [False] * len(totals))
        valid = [position % 7 == 3 for position in range(len(totals))]
        runs_case.call(f"{tag}, every seventh valid", totals, valid)
    cases.append(runs_case)

    order_case = Case(
        "search/search/order", order, "DeviceSearch._order of both orders and the thermal orders."
    )
    pairs_case = Case("search/search/pairs", pairs, "DeviceSearch._pairs of the pair moves.")
    for problem, objective in ss.SETUPS:
        for name in ("batteries_first", "vehicles_first", "other"):
            order_case.call(f"{problem}: {name}", problem, objective, "default", {}, name)
        for position in ("first", "last"):
            order_case.call(
                f"{problem}: thermal {position}",
                problem,
                objective,
                "default",
                {"thermal_order": position},
                "batteries_first",
            )
        pairs_case.call(f"{problem}: eb", problem, objective, "default", {})
        pairs_case.call(
            f"{problem}: all", problem, objective, "default", {"pair_moves": ("bb", "ee", "eb")}
        )
    cases += [order_case, pairs_case]
    return cases


CLOCK = [1000.0, 0.001]
# Variants outside ``SETUPS``: an infeasible and a blocked heat plan, a vehicle never plugged in.
VARIANTS = (("heated~fixed", "thermal"), ("heated~blocked", "thermal"), ("many~away", "targets"))
LONG = (
    ("many~long", "targets"),
    ("many~long", "deadline"),
    ("quarter~long", "thermal"),
    ("quarter~long", "targets"),
    ("rough~long", "targets"),
)


def _tuned(problem: str, objective: str, budget: float, start: Optional[Plan] = None) -> float:
    """Return the budget, moved on by seconds until every heat plan gets one second (step 1 s)."""
    while True:
        changes = {"time_budget_s": budget}
        _, _, limits = _run(problem, objective, "default", changes, start, [], [0.0, 1.0])
        if all(limit is None or limit >= 1.0 for limit in limits):
            return budget
        budget += 1.0


def _budgets(problem: str, objective: str) -> list[float]:
    """Return time budgets at points of the run without a budget (clock step 1 s)."""
    _, calls, _ = _run(problem, objective, "default", {}, None, [], [0.0, 1.0])
    if calls is None:
        raise RuntimeError("a scripted clock counts its readings")
    budgets: list[float] = []
    for point in (0, 3, 25, calls // 4, calls // 2, calls - 3, calls + 10):
        budget = _tuned(problem, objective, float(point))
        if budget not in budgets:
            budgets.append(budget)
    return budgets


# The settings of the variants of settings, warm starts and events: fewer starts than the
# defaults (one order, one jittered start), each change applied on top.
LIGHT: dict[str, Any] = {
    "start_orders": ("batteries_first",),
    "random_starts": 1,
    "refine_factor": 2,
}


def _case(name: str, description: str) -> Case:
    return Case(f"search/search/{name}", solve, description)


def _scratch_cases() -> list[Case]:
    scratch = _case("solve", "DeviceSearch.solve from scratch, scripted clock, default settings.")
    for problem, objective in (*ss.SETUPS, *ss.EXTRA_OBJECTIVES, *VARIANTS):
        scratch.call(f"{problem}: {objective}", problem, objective, None, {}, None, [], list(CLOCK))
    long = _case("solve_long", "DeviceSearch.solve from scratch on the ~long problems.")
    for problem, objective in LONG:
        long.call(f"{problem}: {objective}", problem, objective, None, {}, None, [], list(CLOCK))
    real = _case("solve_real", "DeviceSearch.solve on the real clock and threads, no budget.")
    for problem, objective in (("many", "targets"), ("heated", "thermal"), ("house", "none")):
        real.call(
            f"{problem}: {objective}, real clock", problem, objective, None, {}, None, [], None
        )
    return [scratch, long, real]


def _settings_cases() -> list[Case]:
    case = _case("solve_settings", "DeviceSearch.solve with settings of its own (on LIGHT).")
    own: list[tuple[str, dict[str, Any]]] = [
        ("fewer", {}),
        ("coarse", LIGHT),
        ("own", LIGHT),
        ("default", {}),
        ("default", {**LIGHT, "rule_starts": False}),
        ("default", {**LIGHT, "secure_targets": False}),
        ("default", {**LIGHT, "refine_factor": 1}),
        ("default", {**LIGHT, "vehicle_frozen_view": False}),
        ("default", {**LIGHT, "thermal_order": "first"}),
        ("default", {**LIGHT, "thermal_order": "last"}),
        ("default", {**LIGHT, "max_passes": 0}),
        ("default", {**LIGHT, "max_passes": 1}),
        ("default", {**LIGHT, "appliance_joint_limit": 0}),
        ("default", {**LIGHT, "min_improvement_eur": 0.5}),
        ("default", {**LIGHT, "random_starts": 0}),
        ("default", {**LIGHT, "start_orders": ("vehicles_first", "batteries_first")}),
        ("default", {**LIGHT, "pair_moves": ("ee", "eb", "bb")}),
        ("default", {**LIGHT, "random_starts": 3, "random_start_noise": 0.0}),
    ]
    for problem, objective in (("many", "targets"), ("quarter", "thermal"), ("rough", "targets")):
        for name, changes in own:
            tag = ", ".join(
                f"{key}={value}"
                for key, value in changes.items()
                if key not in LIGHT or changes[key] != LIGHT[key]
            )
            tag = tag or ("light" if changes else name)
            case.call(
                f"{problem}: {objective}, {name}, {tag}",
                problem,
                objective,
                name,
                changes,
                None,
                [],
                list(CLOCK),
            )
    return [case]


def _warm_cases() -> list[Case]:
    case = _case("solve_warm", "DeviceSearch.solve from a given plan (on LIGHT).")
    warm_changes: list[dict[str, Any]] = [
        {},
        {"warm_start_compare": False},
        {"warm_start_keep_margin_eur": 1000.0},
        {"warm_start_keep_margin_eur": 0.0},
        {"warm_start_compare": False, "secure_targets": False},
    ]
    for problem, objective in (
        ("many", "targets"),
        ("quarter", "thermal"),
        ("rough", "targets"),
        ("small", "fixed"),
    ):
        task = ss.problem(problem)
        previous, _, _ = _run(problem, objective, "default", LIGHT, None, [], list(CLOCK))
        shifted = shift_plan(task, previous.plan, 1)
        for tag, start in (("random plan", ss.plan(problem, 0)), ("shifted result", shifted)):
            for changes in warm_changes:
                label = ", ".join(f"{key}={value}" for key, value in changes.items()) or "light"
                case.call(
                    f"{problem}: {objective}, warm from the {tag}, {label}",
                    problem,
                    objective,
                    "default",
                    {**LIGHT, **changes},
                    start,
                    [],
                    list(CLOCK),
                )
    return [case]


def _event_cases() -> list[Case]:
    case = _case("solve_events", "DeviceSearch.solve with the devices of an event (on LIGHT).")
    events: list[tuple[str, str, list[list[Any]]]] = [
        ("many", "targets", [["vehicle", 0]]),
        ("many", "targets", [["battery", 1], ["vehicle", 0]]),
        ("many", "targets", [["appliance", 1]]),
        ("many", "targets", [["heater", 0]]),
        ("many", "targets", [["vehicle", 5]]),
        ("quarter", "thermal", [["thermal", 0], ["vehicle", 0]]),
    ]
    for problem, objective, affected in events:
        tag = " ".join(f"{kind} {index}" for kind, index in affected)
        for where, start in (("", None), (" from a plan", ss.plan(problem, 1))):
            case.call(
                f"{problem}: {objective}, event {tag}{where}",
                problem,
                objective,
                "default",
                LIGHT,
                start,
                affected,
                list(CLOCK),
            )
    # An event of a vehicle the problem does not have: every start runs and reads the clock
    # before the first error is raised.
    case.call(
        "small: fixed, event vehicle 2, default settings",
        "small",
        "fixed",
        "default",
        {},
        None,
        [["vehicle", 2]],
        [0.0, 1.0],
    )
    large = Case(
        "search/search/solve_large_event",
        solve_large_event,
        "DeviceSearch.solve with an event device of an index from 2**63 on (2**63 + excess).",
    )
    for kind in ("vehicle", "battery", "appliance", "thermal"):
        for excess in (0, 2**63 - 1):
            large.call(
                f"small: fixed, event {kind} 2**63 + {excess}",
                "small",
                "fixed",
                kind,
                excess,
                [0.0, 1.0],
            )
    return [case, large]


def _budget_cases() -> list[Case]:
    case = _case("solve_budget", "DeviceSearch.solve with time budgets, clock step 1 s.")
    for problem, objective in (
        ("many", "targets"),
        ("quarter", "thermal"),
        ("heated", "thermal"),
        ("rough", "targets"),
        ("quarter~long", "thermal"),
    ):
        for budget in _budgets(problem, objective):
            case.call(
                f"{problem}: {objective}, budget {budget:g} s",
                problem,
                objective,
                "default",
                {"time_budget_s": budget},
                None,
                [],
                [0.0, 1.0],
            )
    for budget in (-1.0, NAN, math.inf):
        case.call(
            f"heated: thermal, budget {budget} s",
            "heated",
            "thermal",
            "default",
            {"time_budget_s": budget},
            None,
            [],
            [0.0, 1.0],
        )
    warm_start = ss.plan("heated", 0)
    budget = _tuned("heated", "thermal", 3.5, warm_start)
    case.call(
        f"heated: thermal, budget {budget:g} s, warm",
        "heated",
        "thermal",
        "default",
        {"time_budget_s": budget},
        warm_start,
        [],
        [0.0, 1.0],
    )
    return [case]


def _limit_budgets(problem: str, objective: str, settings: str) -> list[float]:
    """Return time budgets at points of the run with PV charge ceilings (clock step 1 s)."""
    _, calls, _ = _run(problem, objective, settings, LIGHT, None, [], [0.0, 1.0])
    if calls is None:
        raise RuntimeError("a scripted clock counts its readings")
    budgets: list[float] = []
    for point in (0, 3, calls // 2, calls - 12, calls - 6, calls - 3, calls - 2, calls - 1, calls):
        budget = float(max(point, 0))
        while True:
            changes = {**LIGHT, "time_budget_s": budget}
            _, _, limits = _run(problem, objective, settings, changes, None, [], [0.0, 1.0])
            if all(limit is None or limit >= 1.0 for limit in limits):
                break
            budget += 1.0
        if budget not in budgets:
            budgets.append(budget)
    return budgets


def _limit_cases() -> list[Case]:
    """Record the search with PV charge ceilings on the setups with a feed-in limit."""
    case = _case(
        "solve_limit",
        "DeviceSearch.solve with batteries that limit their PV charge power, on the setups "
        "with a feed-in limit: from scratch, from a plan (also with warm_start_compare off), "
        "with time budgets that end while the ceilings are released (clock step 1 s).",
    )
    chosen = (
        ("small~curtail", "fixed", "limit", {}),
        ("small~curtail", "fixed", "limitrest", {}),
        ("small~curtailhold", "fixed", "limit", {}),
        ("small~curtailfull", "fixed", "limit", {}),
        ("house~curtail", "none", "limit", {}),
        ("house~curtail", "none", "limitsome", LIGHT),
        ("house~curtail", "none", "limitfewer", {}),
        ("many~curtail", "targets", "limit", LIGHT),
        ("many~curtail", "targets", "limitsome", LIGHT),
        ("many~curtail", "targets", "default", LIGHT),
    )
    for problem, objective, name, changes in chosen:
        tag = "light" if changes else "all starts"
        case.call(
            f"{problem}: {objective}, {name}, {tag}",
            problem,
            objective,
            name,
            changes,
            None,
            [],
            list(CLOCK),
        )
    for problem, objective in (
        ("small~curtail", "fixed"),
        ("house~curtail", "none"),
        ("many~curtail", "targets"),
    ):
        task = ss.problem(problem)
        previous, _, _ = _run(problem, objective, "limit", LIGHT, None, [], list(CLOCK))
        starts = (
            ("random plan", ss.plan(problem, 0)),
            ("plan with ceilings", ss.move_plan(problem, "limit")),
            ("shifted result", shift_plan(task, previous.plan, 1)),
        )
        for tag, start in starts:
            for changes in ({}, {"warm_start_compare": False}):
                label = ", ".join(f"{key}={value}" for key, value in changes.items()) or "light"
                case.call(
                    f"{problem}: {objective}, limit, warm from the {tag}, {label}",
                    problem,
                    objective,
                    "limit",
                    {**LIGHT, **changes},
                    start,
                    [],
                    list(CLOCK),
                )
    for problem, objective in (("small~curtail", "fixed"), ("house~curtail", "none")):
        for budget in _limit_budgets(problem, objective, "limit"):
            case.call(
                f"{problem}: {objective}, limit, budget {budget:g} s",
                problem,
                objective,
                "limit",
                {**LIGHT, "time_budget_s": budget},
                None,
                [],
                [0.0, 1.0],
            )
    return [case]


def record() -> list[Case]:
    """Return the cases of the search."""
    return [
        *_structure_cases(),
        *_scratch_cases(),
        *_settings_cases(),
        *_warm_cases(),
        *_event_cases(),
        *_budget_cases(),
        *_limit_cases(),
    ]
