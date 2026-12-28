"""Golden cases of the moves of the search, ``akkudoktoreos.optimization.search.moves``.

Every call names its problem, objective settings and search settings (``searchscenarios``)
and builds the ``MoveContext`` of them; a call that needs a simulation takes the plan and
simulates it (``simulate(problem, plan)``), as the search passes the simulation of its
current plan. The setups are those of ``searchdp`` and ``many: deadline`` (a vehicle target
with a deadline and no value) with a repaired random plan, the helpers and the pair moves
also with the idle plan.

- ``move_context``: the constants of the context of every setup.
- ``storage_range``, ``target_penalty``, ``reserve``, ``vehicle_value``, ``actions``: every
  storage of the setups, the action tables thinned and not; one storage too many.
- ``terminal_energy``: replaced states in order, a storage twice (the later wins).
- ``load``: with and without each thermal device; ``load_from``: simulations from a later
  slot, whose series numpy broadcasts or refuses.
- ``add_end_value``: random curves with infinite entries; the curve is changed. Also masks
  that do not fit the states, and empty masks on axes of other lengths.
- ``plan_single``, ``plan_pair``, ``plan_thermal``: every storage, every pair (also a storage
  paired with itself) and every thermal device of the setups.
- ``plan_pair_settings``: corridors whose number of labels numpy refuses (too many bytes, a
  dimension beyond 64 bits); ``plan_single_settings``: numbers of nodes numpy's
  ``linspace`` refuses.
"""

from dataclasses import replace
from itertools import combinations
from typing import Any, Optional

import numpy as np

from akkudoktoreos.optimization.kernel import Plan
from akkudoktoreos.optimization.kernel.simulate import simulate
from akkudoktoreos.optimization.search.actions import ActionTable
from akkudoktoreos.optimization.search.moves import MoveContext
from parity.case import Case
from parity.targets import searchscenarios as ss
from parity.targets.searchdp import SETUPS

SEED = 20261218


def _context(problem: str, objective: str, settings: str) -> MoveContext:
    return MoveContext(ss.problem(problem), ss.objective(problem, objective), ss.settings(settings))


def move_context(problem: str, objective: str, settings: str) -> dict[str, Any]:
    """Return the constants of ``MoveContext``: availability, batteries, prices."""
    ctx = _context(problem, objective, settings)
    return {
        "available": ctx.available,
        "batteries": ctx.batteries,
        "import_penalty_per_wh": ctx.import_penalty_per_wh,
        "clipped_slots": ctx.clipped_slots,
    }


def storage_range(
    problem: str, objective: str, settings: str, plan: Plan, storage: int
) -> Optional[tuple[float, float]]:
    """Call ``MoveContext.storage_range`` with the simulation of ``plan``."""
    ctx = _context(problem, objective, settings)
    return ctx.storage_range(storage, simulate(ctx.problem, plan))


def full_wh(problem: str, objective: str, storage: int) -> float:
    """Call ``MoveContext.full_wh``."""
    return _context(problem, objective, "default").full_wh(storage)


def target_penalty(problem: str, objective: str, storage: int) -> tuple[int, float, float]:
    """Call ``MoveContext.target_penalty``."""
    return _context(problem, objective, "default").target_penalty(storage)


def reserve(problem: str, objective: str, storage: int) -> tuple[np.ndarray, float]:
    """Call ``MoveContext.reserve``."""
    return _context(problem, objective, "default").reserve(storage)


def vehicle_value(problem: str, objective: str, storage: int) -> np.ndarray:
    """Call ``MoveContext.vehicle_value``."""
    return _context(problem, objective, "default").vehicle_value(storage)


def actions(
    problem: str, objective: str, settings: str, plan: Plan, storage: int, thinned: bool
) -> ActionTable:
    """Call ``MoveContext.actions``."""
    return _context(problem, objective, settings).actions(plan, storage, thinned)


def terminal_energy(
    problem: str, objective: str, final_soc_wh: np.ndarray, states: list[tuple[int, float]]
) -> float:
    """Call ``MoveContext.terminal_energy`` with the states as a dict built in their order."""
    replaced = {int(storage): float(value) for storage, value in states}
    return _context(problem, objective, "default").terminal_energy(final_soc_wh, replaced)


def load(problem: str, objective: str, plan: Plan, without_thermal: Optional[int]) -> np.ndarray:
    """Call ``MoveContext._load`` with the simulation of ``plan``."""
    ctx = _context(problem, objective, "default")
    return ctx._load(simulate(ctx.problem, plan), without_thermal)


def load_from(
    problem: str,
    objective: str,
    plan: Plan,
    start_slot: int,
    initial_soc_wh: list[float],
    without_thermal: Optional[int],
) -> np.ndarray:
    """Call ``MoveContext._load`` with a simulation of ``plan`` from a later slot."""
    ctx = _context(problem, objective, "default")
    sim = simulate(ctx.problem, plan, start_slot, np.asarray(initial_soc_wh))
    return ctx._load(sim, without_thermal)


def add_end_value(problem: str, objective: str, curve: np.ndarray, final_soc: np.ndarray) -> None:
    """Call ``MoveContext._add_end_value``; ``curve`` is changed."""
    _context(problem, objective, "default")._add_end_value(curve, final_soc)


def plan_single(
    problem: str, objective: str, settings: str, plan: Plan, storage: int
) -> Optional[Plan]:
    """Call ``MoveContext.plan_single`` with the simulation of ``plan``."""
    ctx = _context(problem, objective, settings)
    return ctx.plan_single(plan, simulate(ctx.problem, plan), storage)


def plan_single_settings(
    problem: str,
    objective: str,
    settings: str,
    changes: dict[str, Any],
    plan: Plan,
    storage: int,
) -> Optional[Plan]:
    """Call ``MoveContext.plan_single`` with the settings ``settings`` changed by ``changes``."""
    ctx = MoveContext(
        ss.problem(problem),
        ss.objective(problem, objective),
        replace(ss.settings(settings), **changes),
    )
    return ctx.plan_single(plan, simulate(ctx.problem, plan), storage)


def plan_pair(
    problem: str, objective: str, settings: str, plan: Plan, first: int, second: int
) -> Optional[Plan]:
    """Call ``MoveContext.plan_pair`` with the simulation of ``plan``."""
    ctx = _context(problem, objective, settings)
    return ctx.plan_pair(plan, simulate(ctx.problem, plan), first, second)


def plan_pair_settings(
    problem: str,
    objective: str,
    settings: str,
    changes: dict[str, Any],
    plan: Plan,
    first: int,
    second: int,
) -> Optional[Plan]:
    """Call ``MoveContext.plan_pair`` with the settings ``settings`` changed by ``changes``."""
    ctx = MoveContext(
        ss.problem(problem),
        ss.objective(problem, objective),
        replace(ss.settings(settings), **changes),
    )
    return ctx.plan_pair(plan, simulate(ctx.problem, plan), first, second)


def plan_thermal(
    problem: str,
    objective: str,
    settings: str,
    plan: Plan,
    device: int,
    time_limit_s: Optional[float],
) -> dict[str, Any]:
    """Call ``MoveContext.plan_thermal``; also return ``clipped_slots`` after the call."""
    ctx = _context(problem, objective, settings)
    found = ctx.plan_thermal(plan, simulate(ctx.problem, plan), device, time_limit_s)
    return {"plan": found, "clipped_slots": ctx.clipped_slots}


def _cases() -> list[Case]:
    cases = {
        name: Case(f"search/moves/{name}", function, description)
        for name, function, description in (
            ("move_context", move_context, "The constants of MoveContext of every setup."),
            ("storage_range", storage_range, "MoveContext.storage_range of every storage."),
            ("full_wh", full_wh, "MoveContext.full_wh of every storage and one behind."),
            ("target_penalty", target_penalty, "MoveContext.target_penalty of every storage."),
            ("reserve", reserve, "MoveContext.reserve of every storage."),
            ("vehicle_value", vehicle_value, "MoveContext.vehicle_value of every storage."),
            ("actions", actions, "MoveContext.actions of every storage, thinned and not."),
            ("terminal_energy", terminal_energy, "MoveContext.terminal_energy."),
            ("load", load, "MoveContext._load with and without each thermal device."),
            (
                "load_from",
                load_from,
                "MoveContext._load of simulations from a later slot (shorter series).",
            ),
            ("add_end_value", add_end_value, "MoveContext._add_end_value of random curves."),
            ("plan_single", plan_single, "MoveContext.plan_single of every storage."),
            (
                "plan_single_settings",
                plan_single_settings,
                "MoveContext.plan_single with numbers of nodes numpy's linspace refuses.",
            ),
            ("plan_pair", plan_pair, "MoveContext.plan_pair of every pair of storages."),
            (
                "plan_pair_settings",
                plan_pair_settings,
                "MoveContext.plan_pair with corridors whose labels numpy cannot hold.",
            ),
            ("plan_thermal", plan_thermal, "MoveContext.plan_thermal of every device."),
        )
    }
    rng = np.random.default_rng(SEED)
    for problem, objective, settings in (*SETUPS, ("many", "deadline", "default")):
        task = ss.problem(problem)
        tag = f"{problem}: {objective}, {settings}"
        storages = len(task.batteries) + len(task.vehicles)
        repaired = ss.move_plan(problem, settings)
        idle = Plan.idle(task)
        cases["move_context"].call(tag, problem, objective, settings)
        for storage in range(storages + 1):
            for name, plan in (("repaired", repaired), ("idle", idle)):
                cases["storage_range"].call(
                    f"{tag}, {name}, storage {storage}", problem, objective, settings, plan, storage
                )
            cases["target_penalty"].call(f"{tag}, storage {storage}", problem, objective, storage)
            cases["full_wh"].call(f"{tag}, storage {storage}", problem, objective, storage)
            cases["reserve"].call(f"{tag}, storage {storage}", problem, objective, storage)
            cases["vehicle_value"].call(f"{tag}, storage {storage}", problem, objective, storage)
        for storage in range(storages):
            for thinned in (False, True):
                cases["actions"].call(
                    f"{tag}, storage {storage}, thinned {thinned}",
                    problem,
                    objective,
                    settings,
                    repaired,
                    storage,
                    thinned,
                )
            cases["plan_single"].call(
                f"{tag}, storage {storage}", problem, objective, settings, repaired, storage
            )
        pairs = list(combinations(range(storages), 2)) + [(0, 0)] * (storages > 0)
        for first, second in pairs:
            for name, plan in (("repaired", repaired), ("idle", idle)):
                cases["plan_pair"].call(
                    f"{tag}, {name}, storages {first} and {second}",
                    problem,
                    objective,
                    settings,
                    plan,
                    first,
                    second,
                )
        for device in range(len(task.thermal)):
            cases["plan_thermal"].call(
                f"{tag}, device {device}", problem, objective, settings, repaired, device, None
            )
        final = simulate(task, repaired).final_soc_wh
        states = [(0, 0.5 * float(final[0]))] if storages else []
        cases["terminal_energy"].call(f"{tag}, none replaced", problem, objective, final, [])
        if storages:
            cases["terminal_energy"].call(f"{tag}, one", problem, objective, final, states)
            twice = [*states, (storages - 1, 123.25), (0, 77.5)]
            cases["terminal_energy"].call(f"{tag}, twice", problem, objective, final, twice)
            cases["terminal_energy"].call(
                f"{tag}, outside", problem, objective, final, [(storages, 1.0)]
            )
        for without in (None, *range(len(task.thermal))):
            cases["load"].call(f"{tag}, without {without}", problem, objective, repaired, without)
        if task.thermal and objective != "none":
            curve = rng.normal(0.0, 1.0, (task.slots, 5, 2))
            curve[rng.random(curve.shape) < 0.2] = np.inf
            curve[0, 0, 0] = -np.inf
            curve[0, 0, 1] = np.nan
            final_soc = rng.uniform(0.0, 9000.0, (task.slots, 5, 2, storages))
            cases["add_end_value"].call(tag, problem, objective, curve, final_soc)
    idle = Plan.idle(ss.problem("many"))
    for corridor in (2**30, 2**31, 2**62, 2**63 - 1):
        cases["plan_pair_settings"].call(
            f"many: targets, default, idle, storages 0 and 1, pair_corridor={corridor}",
            "many",
            "targets",
            "default",
            {"pair_corridor": corridor},
            idle,
            0,
            1,
        )
    small = ss.plan("small", None)
    for start in (1, 5):
        cases["load_from"].call(
            f"small: fixed, idle, from {start}", "small", "fixed", small, start, [3000.0], None
        )
    for curve, final_soc, label in (
        (np.zeros(2), np.ones((1, 1)), "a mask longer than the states"),
        (np.zeros((2, 2)), np.ones(2), "a mask of more dimensions than the states"),
        (np.zeros(()), np.ones((3, 2)), "a curve of no dimension"),
        (np.zeros(3), np.ones((3, 2)), "states of two storages"),
        # numpy skips an axis of length zero of a boolean index and checks the later ones.
        (np.zeros(0), np.ones((3, 1)), "an empty mask on a longer axis"),
        (np.zeros((0, 2)), np.ones((3, 2, 1)), "an empty mask, axis 1 fits"),
        (np.zeros((0, 3)), np.ones((2, 2, 1)), "an empty mask, axis 1 does not fit"),
        (np.zeros((2, 0)), np.ones((2, 3)), "a mask with an empty second axis"),
        (np.zeros(1), np.ones((1, 1, 1)), "credits of two dimensions for one entry"),
    ):
        cases["add_end_value"].call(f"small: fixed, {label}", "small", "fixed", curve, final_soc)
    # numpy's arange of the count: empty from 2**63 - 512 on (y[-1] fails), too big from a
    # length of 2**60 (as a float) on.
    for count in (2**63 - 1, 2**63 - 512, 2**63 - 513, 2**60, 2**60 - 64):
        cases["plan_single_settings"].call(
            f"small: fixed, default, idle, storage 0, soc_nodes={count}",
            "small",
            "fixed",
            "default",
            {"soc_nodes": count, "soc_nodes_max": count},
            small,
            0,
        )
    return list(cases.values())


def record() -> list[Case]:
    """Return the cases of the moves."""
    return _cases()
