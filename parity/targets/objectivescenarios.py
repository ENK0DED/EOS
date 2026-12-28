"""Planning problems, plans and objective settings for the golden cases of the objective.

Not a target: the objective targets build their problems, plans and settings here.

- **Problems** by name: every problem of ``parity.targets.kernelscenarios`` (case
  ``kernel/problem/scenario``), and problems with a tail after the horizon,
  ``<base>+tail``: the problem ``<base>`` with 24 tail slots of random forecasts, and
  ``<base>+signedtail``: the same with the first tail load ``-0.0``. Only those are recorded
  here (``objective/objective/problem``).
- **Plans** of a problem: the random plans of ``kernel/simulate/plans`` of its base problem
  by position, ``None`` for the idle plan.
- **Settings** by name and problem (``objective/objective/settings``): weights, terminal
  value modes and targets, with one target per device of the problem where the settings
  have targets.
- **Setups**: the pairs of problem and settings the cases of ``Objective`` use.
"""

import math
from dataclasses import replace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.optimization.kernel.problem import Plan, PlanningProblem
from akkudoktoreos.optimization.objective import (
    FullChargeTarget,
    Objective,
    ObjectiveSettings,
    TerminalValueSettings,
    ThermalObjectiveSettings,
    VehicleTarget,
)
from akkudoktoreos.optimization.reserve import ReserveTargets
from parity.targets import kernelscenarios as ks
from parity.targets import kernelsimulate as ksim

SEED = 20261230

TAIL_SLOTS = 24

# The problems with a tail, by the problem they extend.
TAILED = ("house", "many", "heated", "rough", "uneven", "derated", "standby", "slotheat")

# Problems with a tail whose first load is ``-0.0``.
SIGNED = ("many+signedtail",)


def base(name: str) -> str:
    """Return the problem of ``kernelscenarios`` a problem is made from."""
    return name.split("+")[0]


def _tailed(name: str) -> PlanningProblem:
    problem = ks.scenario(base(name))
    seed = SEED + TAILED.index(base(name))
    tail = ks.forecasts(
        seed, TAIL_SLOTS, problem.slot_duration_h, negative_tariff=problem.direct_marketing
    )
    load = tail["load_wh"]
    if name.endswith("+signedtail"):
        load = load.copy()
        load[0] = -0.0
    return replace(
        problem,
        tail_pv_wh=tail["pv_wh"],
        tail_load_wh=load,
        tail_import_price_per_wh=tail["import_price_per_wh"],
        tail_feed_in_tariff_per_wh=tail["feed_in_tariff_per_wh"],
    )


_problems: dict[str, PlanningProblem] = {}


def problem(name: str) -> PlanningProblem:
    """Return the problem with the given name (built once)."""
    if "+" not in name:
        return ks.scenario(name)
    if name not in _problems:
        _problems[name] = _tailed(name)
    return _problems[name]


def tailed() -> tuple[str, ...]:
    """Return the names of the problems with a tail."""
    return tuple(f"{name}+tail" for name in TAILED)


def plan(name: str, choice: Optional[int]) -> Plan:
    """Return a plan of a problem: a random plan of its base problem, None for the idle one."""
    if choice is None:
        return Plan.idle(problem(name))
    return ksim._random_plans(base(name))[choice]


def _targets(name: str, rng: np.random.Generator, wrong: str = "") -> dict:
    """Return vehicle, full charge and reserve targets for every device of a problem."""
    task = problem(name)
    slots = task.slots
    vehicles: list[Optional[VehicleTarget]] = []
    for index, vehicle in enumerate(task.vehicles):
        if index % 3 == 2:
            vehicles.append(None)
            continue
        target = float(rng.uniform(vehicle.initial_soc_pct - 10.0, 95.0))
        steps = tuple(
            (float(rng.uniform(target - 5.0, 100.0)), float(rng.uniform(-0.05, 0.4)))
            for _ in range(3)
        )
        deadline = None if index % 2 else int(rng.integers(0, max(slots, 1) + 2))
        vehicles.append(VehicleTarget(target, deadline, tuple(sorted(steps))))
    full: list[Optional[FullChargeTarget]] = []
    reserve: list[Optional[ReserveTargets]] = []
    for index, _battery in enumerate(task.batteries):
        if index % 3 == 1:
            full.append(None)
        else:
            full.append(
                FullChargeTarget(
                    float(rng.uniform(80.0, 100.0)),
                    int(rng.integers(0, slots + 3)),
                    int(rng.integers(0, 4)),
                )
            )
        if index % 3 == 2:
            reserve.append(None)
            continue
        length = slots + 1 + int(rng.integers(-3, 3))
        required = rng.uniform(-20.0, 60.0, max(length, 0))
        required[rng.random(len(required)) < 0.3] = 0.0
        reserve.append(
            ReserveTargets(
                floor_percent=tuple(float(v) for v in rng.uniform(0.0, 40.0, slots)),
                required_percent=tuple(float(v) for v in required),
                relaxed_slots=int(rng.integers(0, 3)),
            )
        )
    if wrong == "vehicles":
        vehicles.append(None)
    if wrong == "full":
        full.append(None)
    if wrong == "reserve":
        reserve.append(None)
    return {
        "vehicle_targets": tuple(vehicles),
        "full_charge_targets": tuple(full),
        "reserve_targets": tuple(reserve),
    }


def settings(name: str, problem_name: str) -> Optional[ObjectiveSettings]:
    """Return the objective settings of the given name for a problem.

    - ``none``: no settings (``Objective`` takes its defaults).
    - ``default``: ``ObjectiveSettings()``.
    - ``fixed``: a fixed terminal price and other weights, all with full mantissas.
    - ``auto``: the concave curve from the trailing window.
    - ``lookahead``: the curve refined over the tail, two charge and two export levels.
    - ``estimates``: lookahead with expected appliance loads of one value (broadcast).
    - ``fullestimates``: lookahead with expected appliance loads as long as the trailing
      window and the tail (added element by element).
    - ``badestimates``: lookahead with an expected tail load of two values, which numpy
      cannot broadcast against the 24 tail slots.
    - ``exportzero``: lookahead whose export levels hold 0.0 and a repeated level.
    - ``ceiling``: lookahead with a ceiling of the local discharge of 0.4 and no grid charge
      level.
    - ``nanexport``, ``nanexports``: lookahead with export levels NaN, 1.0, NaN: the two NaN
      the same float object (one key of the dict of export capacities), or two objects (two
      keys).
    - ``targets``: random vehicle, full charge and reserve targets for every device.
    - ``thermal``: prices of the thermal devices and a scaled end value of the heat.
    - ``mode``: a mode that is no ``Literal`` value (``"auto"``), which is not ``"AUTO"``.
    - ``wrongvehicles``, ``wrongfull``, ``wrongreserve``: one target too many.
    """
    rng = np.random.default_rng(SEED + len(name) * 7 + len(problem_name))
    rough: dict[str, Any] = {
        "vehicle_miss_eur_per_pct": float(rng.uniform(1.0, 20.0)),
        "full_charge_miss_eur_per_pct": float(rng.uniform(1.0, 20.0)),
        "reserve_miss_eur_per_pct_h": float(rng.uniform(1.0, 20.0)),
        "ac_break_even_factor": float(rng.uniform(0.3, 2.0)),
        "import_limit_eur_per_kwh": float(rng.uniform(5.0, 15.0)),
    }
    fixed = float(rng.uniform(1e-4, 3e-4))
    if name == "none":
        return None
    if name == "default":
        return ObjectiveSettings()
    if name == "fixed":
        return ObjectiveSettings(TerminalValueSettings(fixed_price_per_wh=fixed), **rough)
    if name == "auto":
        return ObjectiveSettings(TerminalValueSettings(mode="AUTO", window_slots=20), **rough)
    if name == "mode":
        return ObjectiveSettings(TerminalValueSettings(mode="auto", fixed_price_per_wh=fixed))  # type: ignore[arg-type]
    if name in ("nanexport", "nanexports"):
        shared = float("nan")
        rates = (shared, 1.0, shared if name == "nanexport" else float("nan"))
        lookahead = settings("lookahead", problem_name)
        if lookahead is None:
            raise KeyError("lookahead")
        terminal = replace(lookahead.terminal_value, tail_export_rates=rates)
        return replace(lookahead, terminal_value=terminal)
    if name in ("fullestimates", "badestimates"):
        lookahead = settings("lookahead", problem_name)
        if lookahead is None:
            raise KeyError("lookahead")
        task = problem(problem_name)
        tail_slots = len(task.tail_load_wh)
        window = min(lookahead.terminal_value.window_slots, task.slots + tail_slots)
        full = name == "fullestimates"
        terminal = replace(
            lookahead.terminal_value,
            appliance_estimate_window_wh=rng.uniform(50.0, 150.0, window) if full else None,
            appliance_estimate_tail_wh=rng.uniform(50.0, 150.0, tail_slots if full else 2),
        )
        return replace(lookahead, terminal_value=terminal)
    if name == "ceiling":
        lookahead = settings("lookahead", problem_name)
        if lookahead is None:
            raise KeyError("lookahead")
        terminal = replace(lookahead.terminal_value, tail_charge_rates=(), tail_discharge_limit=0.4)
        return replace(lookahead, terminal_value=terminal)
    if name in ("lookahead", "estimates", "exportzero"):
        terminal = TerminalValueSettings(
            mode="AUTO",
            fixed_price_per_wh=fixed,
            lookahead=True,
            window_slots=30,
            tail_charge_rates=(0.5, 1.0),
            tail_export_rates=(0.0, 1.0, 0.5, 1.0) if name == "exportzero" else (0.5, 1.0),
            tail_pv_charge_switchable=name != "estimates",
        )
        if name == "estimates":
            terminal = replace(
                terminal,
                appliance_estimate_window_wh=np.array([float(rng.uniform(50.0, 150.0))]),
                appliance_estimate_tail_wh=np.array([float(rng.uniform(50.0, 150.0))]),
            )
        return ObjectiveSettings(terminal, **rough)
    if name == "thermal":
        return ObjectiveSettings(
            thermal=ThermalObjectiveSettings(
                comfort_eur_per_kh=float(rng.uniform(50.0, 150.0)),
                protection_eur_per_kh=float(rng.uniform(500.0, 1500.0)),
                terminal_scale=float(rng.uniform(0.5, 2.0)),
            ),
            **rough,
        )
    if name == "targets" or name.startswith("wrong"):
        return ObjectiveSettings(
            TerminalValueSettings(fixed_price_per_wh=fixed),
            **_targets(problem_name, rng, name.removeprefix("wrong")),
            **rough,
        )
    raise KeyError(name)


# The pairs of problem and settings of the cases of ``Objective``.
SETUPS = (
    ("house", "none"),
    ("house", "fixed"),
    ("house", "auto"),
    ("house", "mode"),
    ("house+tail", "auto"),
    ("house+tail", "lookahead"),
    ("house+tail", "estimates"),
    ("house+tail", "exportzero"),
    ("many", "targets"),
    ("many+tail", "lookahead"),
    ("many+tail", "exportzero"),
    ("quarter", "targets"),
    ("quarter", "thermal"),
    ("heated", "thermal"),
    ("heated+tail", "lookahead"),
    ("pvonly", "targets"),
    ("rough", "targets"),
    ("rough+tail", "lookahead"),
    ("uneven", "auto"),
    ("uneven+tail", "lookahead"),
    ("derated", "auto"),
    ("derated+tail", "lookahead"),
    ("hollow", "targets"),
    ("small", "fixed"),
    ("moment", "targets"),
    ("flat", "default"),
    ("nothing", "default"),
    # Inverters with standby power, a load margin, a battery that starts above its ceiling
    # and a grid import limit: the curve follows the forecast without the margin, its grid
    # ends above the ceiling, and the lookahead prices import above the limit.
    ("standby", "auto"),
    ("standby", "fixed"),
    ("standby", "targets"),
    ("standby+tail", "lookahead"),
    ("standby+tail", "ceiling"),
    # Heat pumps: their expected electricity is load after the horizon and for the best
    # price a grid charge can earn.
    ("slotheat", "fixed"),
    ("slotheat", "auto"),
    ("slotheat+tail", "lookahead"),
    ("heated", "fixed"),
    ("quarter", "auto"),
)

# Setups only the cases of the constructor record (``settings``, ``objective_state``).
CONSTRUCTED = (
    ("many+tail", "nanexport"),
    ("many+tail", "nanexports"),
    ("many+signedtail", "lookahead"),
    ("many+tail", "fullestimates"),
    ("many+tail", "badestimates"),
)

# Settings an objective refuses.
REFUSED = (
    ("many", "wrongvehicles"),
    ("many", "wrongfull"),
    ("many", "wrongreserve"),
)

_objectives: dict[tuple[str, str], Objective] = {}


def objective(problem_name: str, settings_name: str) -> Objective:
    """Return the objective of a setup (built once)."""
    key = (problem_name, settings_name)
    if key not in _objectives:
        _objectives[key] = Objective(problem(problem_name), settings(settings_name, problem_name))
    return _objectives[key]


NAN = math.nan
INF = math.inf
