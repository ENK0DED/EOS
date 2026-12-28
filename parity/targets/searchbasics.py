"""Golden cases of the settings, action sets, appliance starts and plan checks of the search.

``akkudoktoreos.optimization.search.settings``, ``.actions``, ``.appliances`` and ``.checks``.
The problems, objectives and search settings are those of ``searchscenarios`` by name; the
cases ``variant``, ``objective_settings`` and ``settings`` record what the names stand for.
Plans are passed whole: the idle plan, random plans of the kernel cases, those plans repaired
(``repair_plan``), and repaired plans with some values changed to values that are not allowed.

- ``thin``, ``positive_levels``: lists with ties, halves of the rounding, counts of 0 and
  below.
- ``planned_levels``, ``ac_charge_possible``, ``export_possible``, ``held_slots``,
  ``held_action``, ``slot_scale``: every device of every problem, one index behind.
- ``fill_level``, ``fill_step``: random headrooms around the energies of the levels, a
  rated energy that fits everything, NaN; arrays of one value (broadcast) and of other lengths.
- ``import_headroom``, ``drop_cut_charge``, ``neutral_plan``, ``normalize_discharge``,
  ``release_reserve``, ``battery_actions``, ``vehicle_actions``: the plans of every setup.
  A result of ``None`` is the plan object itself (the function changed nothing). The
  rewrites also of plans without the rows of the batteries or of other dimensions, which
  the reference reads before a simulation checks the plan.
- ``import_headroom_from``: simulations from a later slot (series shorter than the slots).
- ``runnable``, ``anywhere``, ``default_space``, ``joint_size``, ``joint_rows``,
  ``cycle_rows``: schedules with gaps, unsorted and empty windows; ``joint_rows`` of 1500
  cycles (``RecursionError``); ``joint_rows_from_script``: 997 and 998 cycles, called from
  a script in a new process (the frames of a direct call); ``joint_size_digits``: products
  beyond 64 bits.
- ``check_plan``, ``repair_plan``: all plans, the default space and schedules of their own,
  the search settings of their own.
- ``on_levels``, ``snap``: the comparisons with the levels, with ties, NaN and -0.0, the
  tolerance, no levels and no values.
- The PV charge ceilings (``pv_limitable_of``, ``pv_limit_possible``,
  ``export_limit_ceiling``, ``end_waiting``, ``feed_in_first``, ``release_pv_limit`` and the
  functions above with the settings ``limit``, ``limitsome`` and ``limitrest``): the plans
  of the setups with a feed-in limit that cuts PV off (``searchscenarios.LIMIT_SETUPS``),
  also plans with ceilings between 0 and 1 and plans that wait in every slot.
- ``next_start``, ``starts_before`` and the schedules with a gap of their own after a cycle
  that starts in slot 0 (``first``).
"""

import json
import subprocess  # noqa: S404 - runs Python with a fixed script
import sys
from contextlib import contextmanager
from dataclasses import replace
from types import SimpleNamespace
from typing import Iterator
from typing import Any, Optional

import numpy as np

from akkudoktoreos.optimization.kernel import Plan
from akkudoktoreos.optimization.kernel.simulate import simulate
from akkudoktoreos.optimization.search import actions as ac
from akkudoktoreos.optimization.search import appliances as ap
from akkudoktoreos.optimization.search import checks as ch
from akkudoktoreos.optimization.search.settings import (
    ApplianceSchedule,
    SearchSettings,
    SearchSpace,
)
from parity.case import Case
from parity.targets import searchscenarios as ss

SEED = 20261213
NAN = float("nan")
INF = float("inf")


def variant(name: str) -> dict[str, Any]:
    """Return the fields a variant of ``searchscenarios`` changes in its problem."""
    return ss.variant(name)


def objective_settings(problem: str, settings: str) -> Any:
    """Return the objective settings of a setup of ``searchscenarios``."""
    return ss.objective_settings(problem, settings)


def settings(fields: dict[str, Any]) -> SearchSettings:
    """Build search settings from the given fields (``SearchSettings.__post_init__``)."""
    return SearchSettings(**fields)


def discharge_levels_of(settings: str, battery: int) -> tuple[float, ...]:
    """Call ``SearchSettings.discharge_levels_of``."""
    return ss.settings(settings).discharge_levels_of(battery)


def export_levels_of(settings: str, battery: int) -> tuple[float, ...]:
    """Call ``SearchSettings.export_levels_of``."""
    return ss.settings(settings).export_levels_of(battery)


def pv_switchable_of(settings: str, battery: int) -> bool:
    """Call ``SearchSettings.pv_switchable_of``."""
    return ss.settings(settings).pv_switchable_of(battery)


def pv_limitable_of(settings: str, battery: int) -> bool:
    """Call ``SearchSettings.pv_limitable_of``."""
    return ss.settings(settings).pv_limitable_of(battery)


def defaults(name: str, args: tuple) -> Any:
    """Build the dataclass of the given name from the given (required) arguments."""
    classes: dict[str, Any] = {
        "SearchSettings": SearchSettings,
        "ApplianceSchedule": ApplianceSchedule,
        "SearchSpace": SearchSpace,
    }
    return classes[name](*args)


def _schedule(
    allowed: list[np.ndarray], gap: int, first: Optional[int] = None
) -> ApplianceSchedule:
    return ApplianceSchedule(tuple(allowed), gap, first)


def runnable(
    allowed: list[np.ndarray], gap: int, cycles: int, first: Optional[int] = None
) -> tuple:
    """Call ``ApplianceSchedule.runnable`` of a schedule (``first``: ``first_gap_slots``)."""
    return _schedule(allowed, gap, first).runnable(cycles)


def next_start(gap: int, first: Optional[int], start: int) -> str:
    """Call ``ApplianceSchedule.next_start`` of a schedule with the given gaps.

    Returns the decimal digits of the slot: an int of any size.
    """
    return str(_schedule([], gap, first).next_start(start))


def starts_before(
    gap: int, first: Optional[int], allowed: np.ndarray, following: int
) -> np.ndarray:
    """Call ``ApplianceSchedule.starts_before`` of a schedule with the given gaps."""
    return _schedule([], gap, first).starts_before(allowed, following)


def anywhere(problem: str, appliance: int, min_gap_slots: Optional[int]) -> ApplianceSchedule:
    """Call ``ApplianceSchedule.anywhere``."""
    return ApplianceSchedule.anywhere(ss.problem(problem), appliance, min_gap_slots)


def default_space(problem: str) -> SearchSpace:
    """Call ``SearchSpace.default``."""
    return SearchSpace.default(ss.problem(problem))


def joint_size(
    allowed: list[np.ndarray], gap: int, cycles: int, first: Optional[int] = None
) -> int:
    """Call ``appliances.joint_size``."""
    return ap.joint_size(_schedule(allowed, gap, first), cycles)


def joint_rows(
    allowed: list[np.ndarray], gap: int, cycles: int, first: Optional[int] = None
) -> list[np.ndarray]:
    """Call ``appliances.joint_rows``."""
    return ap.joint_rows(_schedule(allowed, gap, first), cycles)


# ``joint_rows`` called from the module frame of a script, as ``python -c`` runs it.
_JOINT_ROWS_SCRIPT = """
import json, sys
import numpy as np
from akkudoktoreos.optimization.search import appliances
given = json.load(sys.stdin)
windows = tuple(np.asarray(window, dtype=np.int64) for window in given["allowed"])
schedule = appliances.ApplianceSchedule(windows, given["gap"])
try:
    rows = appliances.joint_rows(schedule, given["cycles"])
except RecursionError as exc:
    found = {"error": str(exc)}
else:
    found = {"rows": [[int(start) for start in row] for row in rows]}
print("ROWS " + json.dumps(found))
"""


def joint_rows_from_script(allowed: list[np.ndarray], gap: int, cycles: int) -> list[np.ndarray]:
    """Call ``appliances.joint_rows`` from a script in a new Python process.

    The recursion of ``joint_rows`` reaches Python's limit of frames at a number of cycles
    that depends on the frames of its caller; a call from the module frame of a script has
    the fewest. The recorder calls it from deeper.

    Raises:
        RecursionError: with the message of the script's.
    """
    given = {"allowed": [window.tolist() for window in allowed], "gap": gap, "cycles": cycles}
    run = subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [sys.executable, "-c", _JOINT_ROWS_SCRIPT],
        input=json.dumps(given),
        capture_output=True,
        text=True,
        check=True,
    )
    line = next(line for line in run.stdout.splitlines() if line.startswith("ROWS "))
    found = json.loads(line.removeprefix("ROWS "))
    if "error" in found:
        raise RecursionError(found["error"])
    return [np.asarray(row, dtype=np.int64) for row in found["rows"]]


def cycle_rows(
    allowed: list[np.ndarray],
    gap: int,
    current: np.ndarray,
    cycle: int,
    first: Optional[int] = None,
) -> list[np.ndarray]:
    """Call ``appliances.cycle_rows``."""
    return ap.cycle_rows(_schedule(allowed, gap, first), current, cycle)


def joint_size_digits(allowed: list[np.ndarray], gap: int, cycles: int) -> str:
    """Call ``appliances.joint_size``; its decimal digits (an int of any size)."""
    return str(ap.joint_size(_schedule(allowed, gap), cycles))


def thin(levels: tuple[float, ...], count: int) -> tuple[float, ...]:
    """Call ``actions.thin``."""
    return ac.thin(levels, count)


def positive_levels(rates: tuple[float, ...]) -> tuple[float, ...]:
    """Call ``actions.positive_levels``."""
    return ac.positive_levels(rates)


def planned_levels(problem: str, vehicle: bool, index: int) -> tuple[float, ...]:
    """Call ``actions.planned_levels`` for a battery or a vehicle of a problem."""
    task = ss.problem(problem)
    units = task.vehicles if vehicle else task.batteries
    return ac.planned_levels(task, units[index])


def ac_charge_possible(problem: str, battery: int) -> bool:
    """Call ``actions.ac_charge_possible``."""
    return ac.ac_charge_possible(ss.problem(problem), battery)


def export_possible(problem: str, battery: int) -> bool:
    """Call ``actions.export_possible``."""
    return ac.export_possible(ss.problem(problem), battery)


def held_slots(problem: str, battery: int) -> int:
    """Call ``actions.held_slots``."""
    return ac.held_slots(ss.problem(problem), battery)


def held_action(problem: str, battery: int) -> tuple[float, float, float, float]:
    """Call ``actions.held_action``."""
    return ac.held_action(ss.problem(problem), battery)


def slot_scale(problem: str) -> np.ndarray:
    """Call ``actions.slot_scale``."""
    return ac.slot_scale(ss.problem(problem))


def fill_level(
    levels: tuple[float, ...], energy_per_level_wh: Any, headroom_wh: np.ndarray, max_energy_wh: Any
) -> np.ndarray:
    """Call ``actions._fill_level`` (per slot arrays or one float)."""
    return ac._fill_level(levels, energy_per_level_wh, headroom_wh, max_energy_wh)


def fill_step(
    levels: tuple[float, ...],
    energy_per_level_wh: np.ndarray,
    headroom_wh: np.ndarray,
    max_energy_wh: Any,
) -> np.ndarray:
    """Call ``actions._fill_step``."""
    return ac._fill_step(levels, energy_per_level_wh, headroom_wh, max_energy_wh)


def import_headroom(problem: str, plan: Plan, shaves_peaks: bool) -> np.ndarray:
    """Call ``actions.import_headroom`` on the simulation of a plan."""
    task = ss.problem(problem)
    return ac.import_headroom(task, simulate(task, plan), shaves_peaks)


def import_headroom_from(
    problem: str, plan: Plan, start_slot: int, initial_soc_wh: list[float], shaves_peaks: bool
) -> np.ndarray:
    """Call ``actions.import_headroom`` on a simulation of a plan from a later slot."""
    task = ss.problem(problem)
    baseline = simulate(task, plan, start_slot, np.asarray(initial_soc_wh))
    return ac.import_headroom(task, baseline, shaves_peaks)


def _changed(result: Plan, plan: Plan) -> Optional[Plan]:
    return None if result is plan else result


def drop_cut_charge(problem: str, plan: Plan) -> Optional[Plan]:
    """Call ``actions.drop_cut_charge``; None where it returns the plan itself."""
    return _changed(ac.drop_cut_charge(ss.problem(problem), plan), plan)


def neutral_plan(plan: Plan, battery: Optional[int], vehicle: Optional[int]) -> Plan:
    """Call ``actions.neutral_plan``."""
    return ac.neutral_plan(plan, battery=battery, vehicle=vehicle)


def normalize_discharge(problem: str, plan: Plan, settings: str, reference: bool) -> Optional[Plan]:
    """Call ``actions.normalize_discharge`` with the simulation as reference or without.

    None where it returns the plan itself.
    """
    task = ss.problem(problem)
    given = simulate(task, plan) if reference else None
    return _changed(ac.normalize_discharge(task, plan, ss.settings(settings), given), plan)


def release_reserve(problem: str, plan: Plan, settings: str, reference: bool) -> Optional[Plan]:
    """Call ``actions.release_reserve``, see ``normalize_discharge``."""
    task = ss.problem(problem)
    given = simulate(task, plan) if reference else None
    return _changed(ac.release_reserve(task, plan, ss.settings(settings), given), plan)


def pv_limit_possible(problem: str, settings: str, battery: int) -> bool:
    """Call ``actions.pv_limit_possible``."""
    return ac.pv_limit_possible(ss.problem(problem), ss.settings(settings), battery)


def export_limit_ceiling(
    problem: str, plan: Plan, battery: int, discharge_limit: Any, given_soc: bool
) -> np.ndarray:
    """Call ``actions._export_limit_ceiling``.

    ``discharge_limit`` is one float or a value per slot; with ``given_soc`` the states of
    charge are those of the simulation of the plan.
    """
    task = ss.problem(problem)
    soc_wh = simulate(task, plan).soc_wh if given_soc else None
    return ac._export_limit_ceiling(task, plan, battery, discharge_limit, soc_wh)


def end_waiting(problem: str, plan: Plan, settings: str) -> Optional[Plan]:
    """Call ``actions.end_waiting``; None where it returns the plan itself."""
    return _changed(ac.end_waiting(ss.problem(problem), plan, ss.settings(settings)), plan)


def feed_in_first(problem: str, plan: Plan, settings: str) -> Optional[Plan]:
    """Call ``actions.feed_in_first``."""
    return ac.feed_in_first(ss.problem(problem), plan, ss.settings(settings))


@contextmanager
def _clock(start: float, step: float) -> Iterator[list[int]]:
    """Let ``actions`` read a clock whose n-th reading is ``start + step * n``."""
    calls = [0]

    def perf_counter() -> float:
        calls[0] += 1
        return start + step * (calls[0] - 1)

    saved = ac.time
    ac.time = SimpleNamespace(perf_counter=perf_counter)  # type: ignore[assignment]
    try:
        yield calls
    finally:
        ac.time = saved


def release_pv_limit(
    problem: str, objective: str, settings: str, plan: Plan, deadline: Optional[float]
) -> dict[str, Any]:
    """Call ``actions.release_pv_limit`` on a clock that reads 0.0, 1.0, 2.0, ...

    Returns the plan (None where it is the given plan itself) and the readings of the clock.
    """
    with _clock(0.0, 1.0) as calls:
        result = ac.release_pv_limit(
            ss.problem(problem),
            ss.objective(problem, objective),
            plan,
            ss.settings(settings),
            deadline,
        )
    return {"plan": _changed(result, plan), "readings": calls[0]}


def battery_actions(
    problem: str,
    objective: str,
    settings: str,
    plan: Plan,
    battery: int,
    levels_count: Optional[int],
) -> ac.ActionTable:
    """Call ``actions.battery_actions`` with the objective of a setup."""
    return ac.battery_actions(
        ss.problem(problem),
        ss.objective(problem, objective),
        ss.settings(settings),
        plan,
        battery,
        levels_count,
    )


def vehicle_actions(
    problem: str, plan: Plan, vehicle: int, levels_count: Optional[int]
) -> ac.ActionTable:
    """Call ``actions.vehicle_actions``."""
    return ac.vehicle_actions(ss.problem(problem), plan, vehicle, levels_count)


def _space(schedules: Optional[list[tuple]]) -> Optional[SearchSpace]:
    """Return a space of schedules ``(allowed, gap)`` or ``(allowed, gap, first gap)``."""
    if schedules is None:
        return None
    return SearchSpace(tuple(_schedule(*schedule) for schedule in schedules))


def check_plan(
    problem: str,
    plan: Plan,
    schedules: Optional[list[tuple[list[np.ndarray], int]]],
    settings: Optional[str],
) -> list[ch.Violation]:
    """Call ``checks.check_plan``; ``schedules`` are the appliance schedules of the space."""
    chosen = None if settings is None else ss.settings(settings)
    return ch.check_plan(ss.problem(problem), plan, _space(schedules), chosen)


def repair_plan(
    problem: str,
    plan: Plan,
    schedules: Optional[list[tuple[list[np.ndarray], int]]],
    settings: Optional[str],
) -> Plan:
    """Call ``checks.repair_plan``, see ``check_plan``."""
    chosen = None if settings is None else ss.settings(settings)
    return ch.repair_plan(ss.problem(problem), plan, _space(schedules), chosen)


def on_levels(values: np.ndarray, levels: np.ndarray) -> np.ndarray:
    """Call ``checks._on_levels``."""
    return ch._on_levels(values, levels)


def snap(values: np.ndarray, levels: np.ndarray) -> np.ndarray:
    """Call ``checks._snap``."""
    return ch._snap(values, levels)


# Values that a plan should not have, and some that it may have.
_ODD = (0.33, -0.1, 0.5, 1.0, 0.0, -0.0, 1e-10, 0.7, 2.0, NAN, 1.0 + 1e-10)


def _broken(problem: str, plan: Plan, seed: int) -> Plan:
    """Return a copy of a plan with a few values replaced by odd ones."""
    rng = np.random.default_rng(seed)
    broken = plan.copy()
    task = ss.problem(problem)
    if not task.slots:
        return broken
    for name in (
        "battery_grid_charge",
        "battery_discharge_limit",
        "battery_pv_charge",
        "battery_export",
        "vehicle_charge",
    ):
        values = getattr(broken, name)
        for row in range(values.shape[0]):
            for slot in rng.choice(task.slots, size=min(4, task.slots), replace=False):
                values[row, slot] = _ODD[int(rng.integers(len(_ODD)))]
    for row in range(broken.thermal_heat_w.shape[0]):
        slot = int(rng.integers(task.slots))
        broken.thermal_heat_w[row, slot] = -0.5
    for row in range(broken.appliance_starts.shape[0]):
        starts = broken.appliance_starts[row]
        if starts.shape[0]:
            starts[int(rng.integers(starts.shape[0]))] = int(rng.integers(-1, task.slots + 2))
    return broken


def _limited_plans(problem: str, seed: int) -> list[tuple[str, Plan]]:
    """Return plans with PV charge ceilings: random ones, waiting everywhere, and odd values."""
    rng = np.random.default_rng(seed)
    task = ss.problem(problem)
    limit = ss.settings("limit")
    found = []
    for choice in (3, 4):
        plan = ss.plan(problem, choice).copy()
        shape = plan.battery_pv_charge.shape
        drawn = rng.random(shape)
        plan.battery_pv_charge = np.where(rng.random(shape) < 0.6, drawn, plan.battery_pv_charge)
        found.append((f"ceilings {choice}", ch.repair_plan(task, plan, settings=limit)))
    waiting = found[0][1].copy()
    waiting.battery_pv_charge[:] = 0.0
    found.append(("waiting", waiting))
    odd = ss.plan(problem, 5).copy()
    values = np.asarray((NAN, -0.0, -0.3, 1.7, 1e-12, 1.0 - 1e-12, 0.5, 1.0, 0.0))
    odd.battery_pv_charge = values[rng.integers(len(values), size=odd.battery_pv_charge.shape)]
    found.append(("odd ceilings", odd))
    return found


_plans: dict[str, list[tuple[str, Plan]]] = {}


def plans(problem: str) -> list[tuple[str, Plan]]:
    """Return labelled plans of a problem: idle, random, repaired, broken."""
    if problem not in _plans:
        task = ss.problem(problem)
        chosen = [("idle", Plan.idle(task))]
        index = [s for s, _ in (*ss.SETUPS, *ss.LIMIT_SETUPS)].index(problem)
        for choice in (0, 1):
            random = ss.plan(problem, choice)
            chosen.append((f"random {choice}", random))
            repaired = ch.repair_plan(task, random)
            chosen.append((f"repaired {choice}", repaired))
            if choice == 0:
                chosen.append(("broken 0", _broken(problem, repaired, SEED + 31 * index)))
        own = ch.repair_plan(task, ss.plan(problem, 2), settings=ss.settings("own"))
        chosen.append(("own 2", own))
        if problem in [name for name, _ in ss.LIMIT_SETUPS]:
            chosen.extend(_limited_plans(problem, SEED + 977 * index))
        _plans[problem] = chosen
    return _plans[problem]


def _setup_cases() -> list[Case]:
    variants = Case(
        "search/basics/variant",
        variant,
        "The fields each variant of searchscenarios changes in its problem.",
    )
    for name in ss.VARIANTS:
        variants.call(name, name)
    objectives = Case(
        "search/basics/objective_settings",
        objective_settings,
        "The objective settings of objectivescenarios for each setup of searchscenarios.",
    )
    for problem, name in (*ss.SETUPS, *ss.EXTRA_OBJECTIVES):
        objectives.call(f"{problem}: {name}", problem, name)
    chosen = Case(
        "search/basics/settings",
        settings,
        "The search settings of searchscenarios by name (the label), and those "
        "SearchSettings.__post_init__ refuses (every check, NaN, the sorted names of unknown "
        "pair moves).",
    )
    for name, fields in ss.SETTINGS.items():
        chosen.call(name, fields)
    for label, move in (
        ("no-break space", "\u00a0"),
        ("zero-width space", "\u200b"),
        ("delete", "\x7f"),
    ):
        chosen.call(f"pair move of a {label}", {"pair_moves": (move,)})
    defaults_case = Case(
        "search/basics/defaults",
        defaults,
        "The dataclasses of settings.py built from their required arguments only.",
    )
    defaults_case.call("SearchSettings", "SearchSettings", ())
    defaults_case.call("ApplianceSchedule", "ApplianceSchedule", ((np.arange(3, dtype=np.int64),),))
    defaults_case.call("SearchSpace", "SearchSpace", ())
    return [variants, objectives, chosen, defaults_case]


def _settings_cases() -> list[Case]:
    found = []
    for function in (discharge_levels_of, export_levels_of, pv_switchable_of, pv_limitable_of):
        case = Case(
            f"search/basics/{function.__name__}",
            function,
            f"SearchSettings.{function.__name__} of the valid settings for the batteries 0 to 2.",
        )
        for name in ("default", "coarse", "own", "fewer", "limit", "limitsome", "limitrest"):
            for battery in range(4):
                case.call(f"{name}, {battery}", name, battery)
        found.append(case)
    return found


def _schedules(rng: np.random.Generator) -> list[tuple[str, list[np.ndarray], int, int]]:
    """Return labelled schedules: allowed starts per cycle, gap, cycles."""

    def slots(*values: int) -> np.ndarray:
        return np.asarray(values, dtype=np.int64)

    found = [
        ("one cycle anywhere", [np.arange(10, dtype=np.int64)], 3, 1),
        ("two cycles with a gap", [np.arange(12, dtype=np.int64)] * 2, 4, 2),
        ("three cycles, the last cannot run", [np.arange(8, dtype=np.int64)] * 3, 4, 3),
        ("windows of their own", [slots(0, 2, 5, 7), slots(3, 6, 9), slots(8, 12)], 2, 3),
        ("no gap", [slots(1, 2, 3), slots(1, 2, 3)], 0, 2),
        ("negative gap", [slots(4, 5), slots(1, 2, 3)], -3, 2),
        ("first window empty", [slots(), slots(1, 2)], 1, 2),
        ("no cycles", [slots(1, 2)], 1, 0),
        ("unsorted, a window left empty", [slots(9, 1), slots(5, 3)], 6, 2),
        ("unsorted slots", [slots(7, 2, 5), slots(9, 4, 8)], 1, 2),
        ("more cycles than windows", [slots(1, 2)], 1, 2),
        ("gap of 2**63 - 1", [slots(1), slots(2)], 2**63 - 1, 2),
        ("gap of -2**63", [slots(4, 5), slots(1, 2, 3)], -(2**63), 2),
    ]
    for number in range(4):
        cycles = int(rng.integers(1, 4))
        allowed = [
            np.sort(rng.choice(30, size=int(rng.integers(1, 12)), replace=False)).astype(np.int64)
            for _ in range(cycles)
        ]
        found.append((f"random {number}", allowed, int(rng.integers(0, 6)), cycles))
    return found


def _appliance_cases(rng: np.random.Generator) -> list[Case]:
    schedules = _schedules(rng)
    run = Case(
        "search/basics/runnable",
        runnable,
        "ApplianceSchedule.runnable of schedules with gaps, unsorted and empty windows.",
    )
    size = Case("search/basics/joint_size", joint_size, "appliances.joint_size of the schedules.")
    rows = Case("search/basics/joint_rows", joint_rows, "appliances.joint_rows of the schedules.")
    moved = Case(
        "search/basics/cycle_rows",
        cycle_rows,
        "appliances.cycle_rows of the schedules from their earliest starts, every cycle and "
        "one behind, and from starts that do not keep the gap.",
    )
    for label, allowed, gap, cycles in schedules:
        run.call(label, allowed, gap, cycles)
        size.call(label, allowed, gap, cycles)
        rows.call(label, allowed, gap, cycles)
        if cycles == 0 or label == "more cycles than windows":
            continue
        try:
            count, windows = _schedule(allowed, gap).runnable(cycles)
        except IndexError:
            continue
        current = np.full(cycles, -1, dtype=np.int64)
        for cycle in range(count):
            current[cycle] = windows[cycle][0]
        for cycle in range(cycles + 1):
            moved.call(f"{label}: earliest, cycle {cycle}", allowed, gap, current, cycle)
        if count >= 2:
            close = current.copy()
            close[1] = close[0]
            moved.call(f"{label}: starts without the gap", allowed, gap, close, 1)
    first_gaps = _first_gap_cases(run, size, rows, moved)
    beyond = np.asarray((2**63 - 1, 1), dtype=np.int64)
    one_each = [np.asarray((0,), dtype=np.int64), np.asarray((1,), dtype=np.int64)]
    moved.call("a start of 2**63 - 1 before, gap 1", one_each, 1, beyond, 1)
    moved.call("a start of 2**63 - 1 after, gap 1", one_each, 1, beyond[::-1].copy(), 0)
    # The recursion of joint_rows: 1500 cycles exceed the limit of 1000 frames.
    many_cycles = [np.zeros(0, dtype=np.int64)] * 1500
    rows.call("1500 cycles, the first window empty", many_cycles, 0, 1500)
    rows.call("1500 cycles of one slot", [np.asarray((3,), dtype=np.int64)] * 1500, 0, 1500)
    # The limit itself, at the depth of a call from a script: 997 cycles give their rows,
    # 998 raise.
    from_script = Case(
        "search/basics/joint_rows_from_script",
        joint_rows_from_script,
        "appliances.joint_rows called from a script, at the limit of the recursion.",
    )
    for count in (997, 998):
        for tag, window in (("empty windows", ()), ("windows of one slot", (0,))):
            from_script.call(
                f"{count} cycles, {tag}",
                [np.asarray(window, dtype=np.int64)] * count,
                0,
                count,
            )
    digits = Case(
        "search/basics/joint_size_digits",
        joint_size_digits,
        "appliances.joint_size of products beyond 64 bits (its decimal digits).",
    )
    for count in (62, 63, 64, 128):
        two = [np.asarray((0, 1), dtype=np.int64)] * count
        digits.call(f"{count} windows of two slots", two, 0, count)
    whole = Case(
        "search/basics/anywhere",
        anywhere,
        "ApplianceSchedule.anywhere for every appliance of the problems, the default gap and "
        "others, and an appliance behind the last.",
    )
    space = Case("search/basics/default_space", default_space, "SearchSpace.default.")
    for problem in ("house", "many", "pvonly", "rough", "nothing", "small"):
        task = ss.problem(problem)
        for appliance in range(len(task.appliances) + 1):
            gaps: tuple[Optional[int], ...] = (None, 0, 5)
            for chosen_gap in gaps:
                whole.call(f"{problem}, {appliance}, {chosen_gap}", problem, appliance, chosen_gap)
        space.call(problem, problem)
    return [run, size, rows, from_script, moved, whole, space, digits, *first_gaps]


def _first_gap_cases(run: Case, size: Case, rows: Case, moved: Case) -> list[Case]:
    """Record the gap after a cycle that starts in slot 0 (``first_gap_slots``)."""

    def slots(*values: int) -> np.ndarray:
        return np.asarray(values, dtype=np.int64)

    schedules = (
        ("first gap longer", [np.arange(8, dtype=np.int64)] * 3, 2, 3, 3),
        ("first gap shorter", [np.arange(8, dtype=np.int64)] * 3, 3, 3, 1),
        ("first gap, no start in slot 0", [slots(1, 2, 5), slots(2, 3, 6)], 2, 2, 4),
        ("first gap of 0", [slots(0, 1), slots(0, 1, 2)], 2, 2, 0),
        ("first gap, a window of slot 0 only", [slots(0), slots(0, 1, 2, 3)], 1, 2, 3),
        ("first gap beyond the next window", [slots(0, 4), slots(2, 5, 6)], 1, 2, 9),
        ("first gap of 2**63 - 1", [slots(0), slots(5)], 1, 2, 2**63 - 1),
        ("negative first gap", [slots(0, 3), slots(0, 1, 4)], 2, 2, -1),
    )
    for label, allowed, gap, cycles, first in schedules:
        run.call(label, allowed, gap, cycles, first)
        size.call(label, allowed, gap, cycles, first)
        rows.call(label, allowed, gap, cycles, first)
        count, windows = _schedule(allowed, gap, first).runnable(cycles)
        current = np.full(cycles, -1, dtype=np.int64)
        for cycle in range(count):
            current[cycle] = windows[cycle][0]
        for cycle in range(cycles):
            moved.call(f"{label}: earliest, cycle {cycle}", allowed, gap, current, cycle, first)
        if count >= 2:
            late = current.copy()
            late[1] = windows[1][-1]
            moved.call(f"{label}: the second cycle late", allowed, gap, late, 0, first)
    following = Case(
        "search/basics/next_start",
        next_start,
        "ApplianceSchedule.next_start: the gap after a cycle in slot 0 and after another one, "
        "with and without a gap of its own for slot 0.",
    )
    before = Case(
        "search/basics/starts_before",
        starts_before,
        "ApplianceSchedule.starts_before: the starts that leave the gap to the next cycle, "
        "slot 0 with the gap of its own; unsorted and no starts, gaps beyond 64 bits.",
    )
    starts = slots(0, 1, 2, 3, 5, 8)
    for gap, first in (
        (3, None),
        (3, 5),
        (3, 0),
        (0, 2),
        (2, -1),
        (2**63 - 1, None),
        (1, 2**63 - 1),
    ):
        for start in (0, 1, 7, -1, 2**63 - 1):
            following.call(f"gap {gap}, first {first}, start {start}", gap, first, start)
        for later in (0, 1, 3, 4, 6, 9, -2):
            before.call(f"gap {gap}, first {first}, before {later}", gap, first, starts, later)
    before.call("unsorted starts", 2, 4, slots(6, 0, 3, 0, 1), 4)
    before.call("no starts", 2, 4, slots(), 4)
    before.call("before -2**63 with a gap of 2**63 - 1", 2**63 - 1, None, starts, -(2**63))
    return [following, before]


def _level_cases(rng: np.random.Generator) -> list[Case]:
    thinned = Case(
        "search/basics/thin",
        thin,
        "actions.thin: lists of several lengths, counts of 0 and below, the halves of Python's "
        "round (to even), unsorted levels and ties, NaN levels.",
    )
    ten = tuple(round(j / 10.0, 10) for j in range(1, 11))
    for number, (levels, count) in enumerate(
        (
            (ten, 2),
            (ten, 3),
            (ten, 4),
            (ten, 6),
            (ten, 9),
            (ten, 10),
            (ten, 11),
            ((0.5, 1.0), 1),
            ((1.0, 0.25, 0.5, 0.75), 8),
            ((0.25, 0.5, 0.75, 1.0), 3),
            ((0.2, 0.4, 0.6, 0.8, 1.0, 0.1), 4),
            ((0.3, 0.3, 0.9, 0.9), 3),
            ((0.5,), 0),
            ((0.5, 1.0), -1),
            ((), 2),
            ((), -2),
            (tuple(float(v) for v in rng.random(7)), 5),
        )
    ):
        thinned.call(f"{number}: {len(levels)} levels to {count}", levels, count)
    # NaN levels: `sorted` leaves them where CPython's comparisons put them (binary insertion
    # below 64 levels, the merges of timsort from 64 on). A generator of their own keeps the
    # draws of the other cases.
    nan_rng = np.random.default_rng(SEED + 5)
    with_nan: list[tuple[str, tuple[float, ...], int]] = [
        ("NaN inside", (2.0, 1.0, NAN, 0.0), 4),
        ("NaN inside", (2.0, 1.0, NAN, 0.0), 2),
        ("NaN first", (NAN, 2.0, 1.0), 2),
    ]
    for size, count in ((70, 7), (200, 9)):
        values = nan_rng.random(size)
        values[nan_rng.random(size) < 0.15] = NAN
        with_nan.append(("random with NaN", tuple(float(value) for value in values), count))
    for tag, levels, count in with_nan:
        thinned.call(f"{tag}: {len(levels)} levels to {count}", levels, count)
    positive = Case(
        "search/basics/positive_levels",
        positive_levels,
        "actions.positive_levels: zeros of both signs, repeats, negative and NaN rates.",
    )
    for label, rates in (
        ("default", (0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0)),
        ("unsorted with repeats", (1.0, 0.5, -0.0, 0.5, 0.25, 1.0)),
        ("negative and NaN", (-0.5, NAN, 0.3, 0.0)),
        ("none positive", (0.0, -1.0)),
        ("empty", ()),
        ("random", tuple(float(v) for v in rng.random(6))),
    ):
        positive.call(label, rates)

    devices = []
    for function in (ac_charge_possible, export_possible, held_slots, held_action):
        devices.append(
            Case(
                f"search/basics/{function.__name__}",
                function,
                f"actions.{function.__name__} for every battery of the problems and one behind.",
            )
        )
    planned = Case(
        "search/basics/planned_levels",
        planned_levels,
        "actions.planned_levels for every battery and vehicle of the problems.",
    )
    scale = Case("search/basics/slot_scale", slot_scale, "actions.slot_scale of the problems.")
    limitable = Case(
        "search/basics/pv_limit_possible",
        pv_limit_possible,
        "actions.pv_limit_possible for every battery of the problems and one behind, with "
        "settings that let every battery limit its PV charge power, some of them and none; a "
        "battery without capacity and one without charge power.",
    )
    for problem, _ in (*ss.SETUPS, *ss.LIMIT_SETUPS, ("many~curtailnone", "targets")):
        for battery in range(len(ss.problem(problem).batteries) + 1):
            for name in ("limit", "limitsome", "default"):
                limitable.call(f"{problem}, {name}, {battery}", problem, name, battery)
    for problem, _ in ss.SETUPS:
        task = ss.problem(problem)
        for battery in range(len(task.batteries) + 1):
            for case in devices:
                case.call(f"{problem}, {battery}", problem, battery)
        for battery in range(len(task.batteries)):
            planned.call(f"{problem}, battery {battery}", problem, False, battery)
        for vehicle in range(len(task.vehicles)):
            planned.call(f"{problem}, vehicle {vehicle}", problem, True, vehicle)
        scale.call(problem, problem)
    return [thinned, positive, *devices, planned, scale, limitable]


def _fill_cases(rng: np.random.Generator) -> list[Case]:
    level = Case(
        "search/basics/fill_level",
        fill_level,
        "actions._fill_level: random headrooms around the energies of the levels, per slot "
        "arrays and floats, an infinite and a NaN rated energy.",
    )
    step = Case(
        "search/basics/fill_step",
        fill_step,
        "actions._fill_step: random headrooms around the energies of many fine levels, a "
        "headroom on a level (the rounding of the division), NaN and no levels.",
    )
    slots = 40
    coarse = (0.1, 0.25, 0.5, 0.75, 1.0)
    fine = tuple(float(v) for v in np.unique(np.round(rng.uniform(0.05, 1.0, 30), 6)))
    for number in range(4):
        per_level = rng.uniform(500.0, 5000.0, slots)
        headroom = per_level * rng.uniform(-0.2, 1.3, slots)
        headroom[:3] = (-0.0, 0.0, NAN)
        max_energy = rng.uniform(0.0, 5000.0, slots)
        level.call(f"arrays {number}", coarse, per_level, headroom, max_energy)
        level.call(f"floats {number}", coarse, float(per_level[0]), headroom, INF)
        level.call(f"NaN rated energy {number}", coarse, per_level, headroom, NAN)
        on_level = headroom.copy()
        on_level[3:9] = np.asarray(fine[:6]) * per_level[3:9]
        step.call(f"arrays {number}", fine, per_level, on_level, max_energy)
        step.call(f"no rated limit {number}", fine, per_level, on_level, INF)
        step.call(f"coarse {number}", coarse, per_level, headroom, max_energy)
    below = rng.uniform(500.0, 5000.0, 10 * slots)
    picked = np.asarray(fine)[rng.integers(len(fine), size=10 * slots)]
    just_below = np.nextafter(picked * below, -INF)
    step.call("just below a level", fine, below, just_below, INF)
    step.call("no levels, no slots", (), np.zeros(0), np.zeros(0), INF)
    step.call("no levels", (), np.full(2, 100.0), np.full(2, 50.0), INF)
    level.call("no levels", (), np.full(2, 100.0), np.full(2, 50.0), INF)
    # numpy broadcasts an array of one value; other lengths do not broadcast.
    lengths = {
        "energy of one value": ((0.5, 1.0), np.ones(1), np.asarray((0.5, 1.0)), np.full(2, INF)),
        "headroom of one value": ((0.5, 1.0), np.ones(3), np.ones(1), np.full(3, INF)),
        "limit of one value": ((0.5, 1.0), np.ones(2), np.asarray((0.5, 1.0)), np.ones(1)),
        "energy shorter": ((0.5, 1.0), np.ones(2), np.ones(3), np.full(3, INF)),
        "limit shorter": ((0.5, 1.0), np.ones(3), np.ones(3), np.full(2, INF)),
        "headroom shorter": ((0.5, 1.0), np.ones(3), np.ones(2), np.full(3, INF)),
        "no slots, energy of one value": ((0.5, 1.0), np.ones(1), np.zeros(0), np.ones(1)),
    }
    for label, (levels, energy, room, limit) in lengths.items():
        level.call(label, levels, energy, room, limit)
        step.call(label, levels, energy, room, limit)
    return [level, step]


def _plan_cases() -> list[Case]:
    headroom = Case(
        "search/basics/import_headroom",
        import_headroom,
        "actions.import_headroom on the simulation of the plans of the problems with a grid "
        "import limit, for a device that shaves peaks and one that does not; without a limit "
        "it raises.",
    )
    dropped = Case(
        "search/basics/drop_cut_charge",
        drop_cut_charge,
        "actions.drop_cut_charge of the plans of every setup (None: the plan itself).",
    )
    neutral = Case(
        "search/basics/neutral_plan",
        neutral_plan,
        "actions.neutral_plan of a random plan for every battery and vehicle, both, none and "
        "a device behind the last.",
    )
    normalized = Case(
        "search/basics/normalize_discharge",
        normalize_discharge,
        "actions.normalize_discharge of the plans of every setup, with the simulation as "
        "reference and without (None: the plan itself).",
    )
    released = Case(
        "search/basics/release_reserve",
        release_reserve,
        "actions.release_reserve of the plans of every setup, see normalize_discharge.",
    )
    for problem, _ in ss.SETUPS:
        task = ss.problem(problem)
        for label, plan in plans(problem):
            if task.grid.import_limit_w is not None or label == "idle":
                for shaves in (False, True):
                    headroom.call(f"{problem}, {label}, {shaves}", problem, plan, shaves)
            dropped.call(f"{problem}, {label}", problem, plan)
            for name in ("default", "own"):
                for reference in (False, True):
                    tag = f"{problem}, {label}, {name}, {reference}"
                    normalized.call(tag, problem, plan, name, reference)
                    released.call(tag, problem, plan, name, reference)
        random = plans(problem)[1][1]
        for battery in range(len(task.batteries) + 1):
            neutral.call(f"{problem}, battery {battery}", random, battery, None)
        for vehicle in range(len(task.vehicles) + 1):
            neutral.call(f"{problem}, vehicle {vehicle}", random, None, vehicle)
        neutral.call(f"{problem}, both", random, 0, 0)
        neutral.call(f"{problem}, none", random, None, None)
    _short_plan_calls(dropped, neutral, normalized, released)
    limits = _limit_cases(released)
    later = Case(
        "search/basics/import_headroom_from",
        import_headroom_from,
        "actions.import_headroom on simulations from a later slot: the shorter series of the "
        "simulation against the slots of the problem.",
    )
    task = ss.problem("small~limit")
    idle = ss.plan("small~limit", None)
    empty = [0.0] * (len(task.batteries) + len(task.vehicles))
    for start in (1, task.slots - 1, task.slots):
        for shaves in (False, True):
            tag = f"small~limit, idle, from {start}, {shaves}"
            later.call(tag, "small~limit", idle, start, empty, shaves)
    return [headroom, dropped, neutral, normalized, released, later, *limits]


# The plans of the larger problems with a feed-in limit that the cases of the ceilings take.
_FEW = ("idle", "repaired 0", "ceilings 3", "waiting", "odd ceilings")


def limit_plans(problem: str) -> list[tuple[str, Plan]]:
    """Return the plans of a setup with a feed-in limit: all of a small one, a few of a large."""
    small = ss.problem(problem).slots <= 6
    return [(label, plan) for label, plan in plans(problem) if small or label in _FEW]


def _limit_cases(released: Case) -> list[Case]:
    """Record the functions of the PV charge ceilings on the setups with a feed-in limit."""
    ceiling = Case(
        "search/basics/export_limit_ceiling",
        export_limit_ceiling,
        "actions._export_limit_ceiling for every battery of the setups with a feed-in limit: "
        "beside a battery that rests (limit 0.0), one that discharges (1.0) and the discharge "
        "ceilings of the plan with the states of charge of its simulation.",
    )
    ended = Case(
        "search/basics/end_waiting",
        end_waiting,
        "actions.end_waiting of the plans of the setups with a feed-in limit (None: the plan "
        "itself).",
    )
    first = Case(
        "search/basics/feed_in_first",
        feed_in_first,
        "actions.feed_in_first of the plans of the setups with a feed-in limit (None with "
        "fewer than two batteries that can limit or without curtailment).",
    )
    lifted = Case(
        "search/basics/release_pv_limit",
        release_pv_limit,
        "actions.release_pv_limit of the plans of the setups with a feed-in limit, without "
        "a deadline and with one the clock reaches at once or after two readings.",
    )
    for problem, objective in ss.LIMIT_SETUPS:
        task = ss.problem(problem)
        for label, plan in limit_plans(problem):
            for name in ("limit", "limitsome", "limitrest", "default"):
                tag = f"{problem}, {label}, {name}"
                ended.call(tag, problem, plan, name)
                first.call(tag, problem, plan, name)
                if name != "default":
                    released.call(f"{tag}, False", problem, plan, name, False)
            released.call(f"{problem}, {label}, limit, True", problem, plan, "limit", True)
            for battery in range(len(task.batteries)):
                tag = f"{problem}, {label}, battery {battery}"
                ceiling.call(f"{tag}, resting", problem, plan, battery, 0.0, False)
                ceiling.call(f"{tag}, discharging", problem, plan, battery, 1.0, False)
                own = plan.battery_discharge_limit[battery].copy()
                ceiling.call(f"{tag}, as planned", problem, plan, battery, own, True)
            for name, deadline in (
                ("limit", None),
                ("limitsome", None),
                ("limit", 0.0),
                ("limit", 1.5),
            ):
                tag = f"{problem}, {label}, {name}, deadline {deadline}"
                lifted.call(tag, problem, objective, name, plan, deadline)
    ended.call("small, idle, limit (no feed-in limit)", "small", chosen_idle("small"), "limit")
    first.call("many, idle, limit", "many", chosen_idle("many"), "limit")
    lifted.call(
        "small, idle, limit (no feed-in limit)",
        "small",
        "fixed",
        "limit",
        chosen_idle("small"),
        None,
    )
    return [ceiling, ended, first, lifted]


def _short_plan_calls(dropped: Case, neutral: Case, normalized: Case, released: Case) -> None:
    """Record the rewrites of plans whose rows the reference reads before it checks them."""
    for problem in ("small~limit", "many"):
        idle = ss.plan(problem, None)
        rows = {
            name: replace(idle, **{name: getattr(idle, name)[:0].copy()})
            for name in ("battery_grid_charge", "battery_export", "battery_discharge_limit")
        }
        flat = replace(idle, battery_grid_charge=idle.battery_grid_charge[0].copy())
        point = replace(idle, battery_export=np.array(0.0))
        for name, plan in rows.items():
            tag = f"{problem}, idle, no rows of {name}"
            dropped.call(tag, problem, plan)
            neutral.call(tag, plan, 0, None)
            # Without a reference: the wrapper would simulate the plan first.
            normalized.call(tag, problem, plan, "default", False)
            released.call(tag, problem, plan, "default", False)
        dropped.call(f"{problem}, idle, grid charge of one dimension", problem, flat)
        neutral.call(f"{problem}, idle, export of no dimension", point, 0, None)
        normalized.call(
            f"{problem}, idle, export of no dimension", problem, point, "default", False
        )
        released.call(f"{problem}, idle, export of no dimension", problem, point, "default", False)
    vehicles = ss.plan("many", None)
    neutral.call(
        "many, idle, vehicle charge of one dimension",
        replace(vehicles, vehicle_charge=vehicles.vehicle_charge[0].copy()),
        None,
        0,
    )
    # Two rows missing: the error is that of the row the reference writes first.
    none_of = {
        name: getattr(vehicles, name)[:0].copy()
        for name in ("battery_grid_charge", "battery_discharge_limit")
    }
    for label, changes, battery, vehicle in (
        (
            "vehicle 1 of one row, no rows of battery_grid_charge",
            {"vehicle_charge": vehicles.vehicle_charge[:1].copy(), **none_of},
            0,
            1,
        ),
        (
            "no rows of battery_grid_charge, export of no dimension",
            {
                "battery_grid_charge": none_of["battery_grid_charge"],
                "battery_export": np.array(0.0),
            },
            0,
            None,
        ),
        (
            "export of no dimension, no rows of battery_discharge_limit",
            {
                "battery_export": np.array(0.0),
                "battery_discharge_limit": none_of["battery_discharge_limit"],
            },
            0,
            None,
        ),
    ):
        neutral.call(f"many, idle, {label}", replace(vehicles, **changes), battery, vehicle)


def _action_cases() -> list[Case]:
    battery = Case(
        "search/basics/battery_actions",
        battery_actions,
        "actions.battery_actions for every battery of every setup: the idle plan, a repaired "
        "plan with all levels and two per control, the own settings.",
    )
    vehicle = Case(
        "search/basics/vehicle_actions",
        vehicle_actions,
        "actions.vehicle_actions for every vehicle of every setup, see battery_actions.",
    )
    for problem, objective in ss.SETUPS:
        task = ss.problem(problem)
        chosen = dict(plans(problem))
        calls = (
            ("idle", "default", None),
            ("repaired 0", "default", None),
            ("repaired 0", "default", 2),
            ("own 2", "own", None),
        )
        for index in range(len(task.batteries)):
            for label, name, count in calls:
                tag = f"{problem}, {index}, {label}, {name}, {count}"
                battery.call(tag, problem, objective, name, chosen[label], index, count)
        for index in range(len(task.vehicles)):
            for label, _, count in calls[:3]:
                tag = f"{problem}, {index}, {label}, {count}"
                vehicle.call(tag, problem, chosen[label], index, count)
    for problem, objective in ss.LIMIT_SETUPS:
        chosen = dict(plans(problem))
        for index in range(len(ss.problem(problem).batteries)):
            for label, name, count in (
                ("idle", "limit", None),
                ("repaired 0", "limit", None),
                ("ceilings 3", "limit", None),
                ("ceilings 3", "limit", 2),
                ("waiting", "limitsome", None),
                ("ceilings 4", "limitrest", None),
            ):
                tag = f"{problem}, {index}, {label}, {name}, {count}"
                battery.call(tag, problem, objective, name, chosen[label], index, count)
    battery.call(
        "small, a battery behind", "small", "fixed", "default", chosen_idle("small"), 1, None
    )
    vehicle.call("pvonly, a vehicle behind", "pvonly", chosen_idle("pvonly"), 1, None)
    return [battery, vehicle]


def chosen_idle(problem: str) -> Plan:
    """Return the idle plan of a problem."""
    return plans(problem)[0][1]


def _check_cases(rng: np.random.Generator) -> list[Case]:
    checked = Case(
        "search/basics/check_plan",
        check_plan,
        "checks.check_plan of the plans of every setup with the default space and settings, "
        "the own settings and spaces of their own.",
    )
    repaired = Case(
        "search/basics/repair_plan",
        repair_plan,
        "checks.repair_plan of the plans of every setup, see check_plan.",
    )
    for problem, _ in ss.SETUPS:
        task = ss.problem(problem)
        own_space = []
        for appliance in range(len(task.appliances)):
            cycles = task.appliance_cycles[appliance]
            allowed = [
                np.sort(
                    rng.choice(max(task.slots, 1), size=max(task.slots // 3, 1), replace=False)
                ).astype(np.int64)
                for _ in range(cycles)
            ]
            own_space.append((allowed, int(rng.integers(0, 4))))
        for label, plan in plans(problem):
            if label == "random 1":
                continue
            for space, settings_name in ((None, None), (own_space, "own")):
                tag = f"{problem}, {label}, {settings_name}"
                checked.call(tag, problem, plan, space, settings_name)
                repaired.call(tag, problem, plan, space, settings_name)
    for problem, _ in ss.LIMIT_SETUPS:
        for label, plan in limit_plans(problem):
            for settings_name in ("limit", "limitsome", "limitrest"):
                tag = f"{problem}, {label}, {settings_name}"
                checked.call(tag, problem, plan, None, settings_name)
                repaired.call(tag, problem, plan, None, settings_name)
    gapped = dict(plans("many"))["repaired 0"].copy()
    gapped.appliance_starts[0] = (0, 4)
    gapped.appliance_starts[1] = (0, 1)
    wide = [np.arange(40, dtype=np.int64)] * 2
    for label, schedules in (
        ("a longer and a shorter gap after slot 0", [(wide, 4, 6), (wide, 2, 1)]),
        ("the gaps after slot 0 as elsewhere", [(wide, 4, None), (wide, 2, None)]),
    ):
        checked.call(f"many: {label}", "many", gapped, schedules, None)
        repaired.call(f"many: {label}", "many", gapped, schedules, None)
    for problem in ("heated", "quarter"):
        task = ss.problem(problem)
        valid = dict(plans(problem))["repaired 0"]
        for label, heat in (("NaN", NAN), ("infinite", INF), ("above the table", 1e7)):
            odd = valid.copy()
            odd.thermal_heat_w[0, 1] = heat
            checked.call(f"{problem}: heat {label}", problem, odd, None, None)
            repaired.call(f"{problem}: heat {label}", problem, odd, None, None)
        blocked = valid.copy()
        for device, unit in enumerate(task.thermal):
            slots = np.flatnonzero(np.asarray(unit.blocked, dtype=bool))
            blocked.thermal_heat_w[device, slots[:2]] = 300.0
        checked.call(f"{problem}: heat while blocked", problem, blocked, None, None)
        repaired.call(f"{problem}: heat while blocked", problem, blocked, None, None)
    many = dict(plans("many"))["repaired 0"].copy()
    many.appliance_starts[0] = (5, 1)
    many.appliance_starts[1] = (-1, 3)
    late = [([np.asarray((5, 6), dtype=np.int64), np.asarray((1, 2), dtype=np.int64)], 1)] * 2
    checked.call("many: a cycle that cannot run", "many", many, late, None)
    repaired.call("many: a cycle that cannot run", "many", many, late, None)
    far = Plan.idle(ss.problem("many"))
    far.appliance_starts[0] = (2**63 - 1, 1)
    checked.call("many: a start of 2**63 - 1", "many", far, None, None)
    repaired.call("many: a start of 2**63 - 1", "many", far, None, None)
    return [checked, repaired]


def _compare_cases(rng: np.random.Generator) -> list[Case]:
    levels = np.asarray((0.0, 0.25, 0.5, 1.0))
    values = np.concatenate(
        (
            np.asarray((0.125, 0.375, -0.0, NAN, INF, -INF, 0.25 + 1e-9, 0.25 + 2e-9, 0.75, 2.0)),
            rng.uniform(-0.2, 1.2, 30),
        )
    )
    on = Case(
        "search/basics/on_levels",
        on_levels,
        "checks._on_levels: ties, NaN, infinite values, the tolerance; levels with NaN.",
    )
    near = Case(
        "search/basics/snap",
        snap,
        "checks._snap: ties (the lower level), NaN (the first level), levels with NaN and "
        "unsorted levels.",
    )
    for label, chosen in (
        ("levels", levels),
        ("levels with NaN", np.asarray((0.0, NAN, 0.5))),
        ("unsorted levels", np.asarray((0.0, 1.0, 0.5, 0.25))),
        ("zero only", np.asarray((0.0,))),
    ):
        on.call(label, values, chosen)
        near.call(label, values, chosen)
    for label, few, chosen in (
        ("no levels", np.ones(1), np.zeros(0)),
        ("no values, no levels", np.zeros(0), np.zeros(0)),
        ("no values", np.zeros(0), levels),
        ("on the tolerance", np.asarray((1e-9,)), np.asarray((0.0,))),
        ("past the tolerance", np.asarray((np.nextafter(1e-9, 1.0),)), np.asarray((0.0,))),
    ):
        on.call(label, few, chosen)
        near.call(label, few, chosen)
    return [on, near]


def record() -> list[Case]:
    """Record the cases of the settings, actions, appliances and checks of the search."""
    rng = np.random.default_rng(SEED)
    return [
        *_setup_cases(),
        *_settings_cases(),
        *_appliance_cases(rng),
        *_level_cases(rng),
        *_fill_cases(rng),
        *_plan_cases(),
        *_action_cases(),
        *_check_cases(rng),
        *_compare_cases(rng),
    ]
