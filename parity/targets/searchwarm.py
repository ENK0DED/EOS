"""Golden cases of the start plans of the search, ``akkudoktoreos.optimization.search.warmstart``.

Calls name their problem and objective settings (``searchscenarios``); a space is given by
its appliance schedules as in ``searchbasics`` and settings by name. Thermal devices are
passed themselves: a copy of the device of a problem, or one repeated to more slots than a
seed window holds, with its kernel arrays already cached so that the call does not change it.

- ``empty_plan``: every problem, with the default space and with schedules of its own.
- ``shift_plan``: repaired random plans moved by 0, 1, 7 slots, to the end and beyond, a
  plan of another problem, a negative shift; previous plans with arrays of other dimensions.
- ``vehicle_rule_plan``: every setup with vehicles without noise and with noise 0.3 and
  seeds 0 to 3 (``rough``: a vehicle without target or value draws no noise;
  ``many~away``: a vehicle that is never plugged in draws and is skipped), NaN noise.
- ``thermal_rule_heat``: every thermal device with the room and budget the search passes for
  a plan without heat, with an unlimited budget, a warm room, and a device of 500 slots (four
  overlapping windows); rooms and budgets of other lengths.
- ``trim_heat_window``: windows of the devices with heats of very different magnitude
  (the sums of ``np.einsum``), earlier heat carried in; rooms and targets of other lengths.
- ``secure_full_charge``: every setup with a full-charge target from the empty and from a
  repaired random plan, automatic and with effort limits (also a negative one); ``None``
  where the plan itself is returned.
"""

from dataclasses import replace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.models.thermal import ThermalParams
from akkudoktoreos.optimization.kernel import Plan
from akkudoktoreos.optimization.kernel.simulate import simulate
from akkudoktoreos.optimization.search import checks, warmstart
from akkudoktoreos.optimization.search.actions import import_headroom
from parity.case import Case
from parity.targets import searchscenarios as ss
from parity.targets.searchbasics import _space

SEED = 20261220
NAN = float("nan")

Schedules = Optional[list[tuple[list[np.ndarray], int]]]


def _settings(name: Optional[str]) -> Any:
    return None if name is None else ss.settings(name)


def _changed(result: Plan, plan: Plan) -> Optional[Plan]:
    return None if result is plan else result


def empty_plan(problem: str, schedules: Schedules, settings: Optional[str]) -> Plan:
    """Call ``warmstart.empty_plan``."""
    return warmstart.empty_plan(ss.problem(problem), _space(schedules), _settings(settings))


def shift_plan(
    problem: str, previous: Plan, shift: int, schedules: Schedules, settings: Optional[str]
) -> Plan:
    """Call ``warmstart.shift_plan``."""
    return warmstart.shift_plan(
        ss.problem(problem), previous, shift, _space(schedules), _settings(settings)
    )


def vehicle_rule_plan(
    problem: str,
    objective: str,
    schedules: Schedules,
    settings: Optional[str],
    noise: float,
    seed: int,
) -> Optional[Plan]:
    """Call ``warmstart.vehicle_rule_plan``."""
    return warmstart.vehicle_rule_plan(
        ss.problem(problem),
        ss.objective(problem, objective),
        _space(schedules),
        _settings(settings),
        noise=noise,
        seed=seed,
    )


def thermal_rule_heat(
    unit: ThermalParams, unheated_room_c: np.ndarray, electric_budget_wh: np.ndarray
) -> np.ndarray:
    """Call ``warmstart.thermal_rule_heat``."""
    return warmstart.thermal_rule_heat(unit, unheated_room_c, electric_budget_wh)


def trim_heat_window(
    unit: ThermalParams,
    first: int,
    last: int,
    unheated_room_c: np.ndarray,
    target: np.ndarray,
    heat: np.ndarray,
    added_temperature: np.ndarray,
) -> np.ndarray:
    """Call ``warmstart._trim_heat_window`` with the window ``first:last``; ``heat`` is changed."""
    return warmstart._trim_heat_window(
        unit, slice(first, last), unheated_room_c, target, heat, added_temperature
    )


def secure_full_charge(
    problem: str,
    objective: str,
    plan: Plan,
    schedules: Schedules,
    settings: Optional[str],
    candidate_slots: Optional[int],
    rounds: Optional[int],
) -> Optional[Plan]:
    """Call ``warmstart.secure_full_charge``; None where it returns the plan itself."""
    found = warmstart.secure_full_charge(
        ss.problem(problem),
        ss.objective(problem, objective),
        plan,
        _space(schedules),
        _settings(settings),
        candidate_slots=candidate_slots,
        rounds=rounds,
    )
    return _changed(found, plan)


def _own_space(problem: str, rng: np.random.Generator) -> Schedules:
    task = ss.problem(problem)
    own = []
    for appliance in range(len(task.appliances)):
        allowed = [
            np.sort(
                rng.choice(max(task.slots, 1), size=max(task.slots // 3, 1), replace=False)
            ).astype(np.int64)
            for _ in range(task.appliance_cycles[appliance])
        ]
        own.append((allowed, int(rng.integers(0, 4))))
    return own


def _cached(unit: ThermalParams) -> ThermalParams:
    copy = replace(unit)
    copy.arrays()
    return copy


def _repeated(unit: ThermalParams, slots: int) -> ThermalParams:
    """Return the device with its slot series repeated to ``slots`` slots."""
    fields = (
        "dynamics_a",
        "dynamics_b",
        "dynamics_e",
        "outdoor_c",
        "slot_hours",
        "comfort_min_c",
        "comfort_max_c",
        "operating_heat_w",
        "operating_electric_w",
        "operating_count",
        "protection_min_c",
        "blocked",
        "fixed_power_w",
        "expected_slot_heat_w",
        "under_weight",
        "defrost_rate_per_hour",
        "defrost_electric_w",
    )
    changes: dict[str, Any] = {}
    for name in fields:
        if getattr(unit, name) is None:
            continue
        array = np.asarray(getattr(unit, name))
        changes[name] = np.concatenate([array] * (slots // array.shape[0] + 1))[:slots]
    return _cached(replace(unit, **changes))


def _seed_inputs(problem: str, device: int) -> tuple[np.ndarray, np.ndarray]:
    """Return the room and budget ``DeviceSearch`` passes for a plan without heat."""
    task = ss.problem(problem)
    plan = checks.repair_plan(task, ss.plan(problem, 3))
    plan.thermal_heat_w[:] = 0.0
    sim = simulate(task, plan)
    if sim.thermal is None:
        raise ValueError("a thermal problem without a thermal simulation")
    available_wh = np.full(task.slots, np.inf)
    if task.grid.import_limit_w is not None:
        available_wh = (
            np.maximum(import_headroom(task, sim), 0.0)
            + sim.grid_export_wh
            + sim.export_curtailed_wh
        )
    return sim.thermal.temperature_c[device][1:, 0], sim.thermal.electric_wh[device] + available_wh


def _plan_cases(rng: np.random.Generator) -> list[Case]:
    empty = Case("search/warmstart/empty_plan", empty_plan, "warmstart.empty_plan.")
    shifted = Case("search/warmstart/shift_plan", shift_plan, "warmstart.shift_plan.")
    rules = Case(
        "search/warmstart/vehicle_rule_plan",
        vehicle_rule_plan,
        "warmstart.vehicle_rule_plan without noise and with noise 0.3 and seeds 0 to 3.",
    )
    secured = Case(
        "search/warmstart/secure_full_charge",
        secure_full_charge,
        "warmstart.secure_full_charge from the empty and a repaired random plan.",
    )
    setups = [*ss.SETUPS, ("many~away", "targets")]
    for problem, objective in setups:
        task = ss.problem(problem)
        own = _own_space(problem, rng)
        tag = f"{problem}: {objective}"
        empty.call(f"{tag}, default", problem, None, None)
        empty.call(f"{tag}, own", problem, own, "own")
        repaired = checks.repair_plan(task, ss.plan(problem, 3))
        shifts = sorted({0, 1, 7, max(task.slots - 1, 0), task.slots, task.slots + 2})
        for shift in shifts:
            shifted.call(f"{tag}, shift {shift}", problem, repaired, shift, None, None)
        shifted.call(f"{tag}, shift 1, own", problem, repaired, 1, own, "own")
        if task.vehicles:
            rules.call(f"{tag}, no noise", problem, objective, None, None, 0.0, 0)
            for seed in range(4):
                rules.call(
                    f"{tag}, noise 0.3, seed {seed}", problem, objective, None, None, 0.3, seed
                )
            rules.call(f"{tag}, own, noise 0.3", problem, objective, own, "own", 0.3, 7)
        objective_of = ss.objective(problem, objective)
        if any(objective_of.full_charge_target(b) is not None for b in range(len(task.batteries))):
            starts = (("empty", warmstart.empty_plan(task)), ("repaired", repaired))
            for name, start in starts:
                for candidate_slots, rounds in ((None, None), (4, None), (None, 2), (3, 1)):
                    secured.call(
                        f"{tag}, {name}, slots {candidate_slots}, rounds {rounds}",
                        problem,
                        objective,
                        start,
                        None,
                        None,
                        candidate_slots,
                        rounds,
                    )
            secured.call(f"{tag}, own", problem, objective, repaired, own, "own", None, None)
            secured.call(
                f"{tag}, negative slots", problem, objective, repaired, None, None, -2, None
            )
    many = checks.repair_plan(ss.problem("many"), ss.plan("many", 3))
    shifted.call("house, a plan of many", "house", many, 2, None, None)
    shifted.call("many, negative shift", "many", many, -1, None, None)
    rules.call("many, NaN noise", "many", "targets", None, None, NAN, 2)
    _shapes_of_previous(shifted)
    return [empty, shifted, rules, secured]


def _shapes_of_previous(shifted: Case) -> None:
    """Record ``shift_plan`` of previous plans with arrays of other dimensions."""
    small = Plan.idle(ss.problem("small"))
    many = Plan.idle(ss.problem("many"))
    starts = many.appliance_starts
    previous = {
        "small, heat of one dimension": ("small", replace(small, thermal_heat_w=np.zeros(0))),
        "small, grid charge of one dimension": (
            "small",
            replace(small, battery_grid_charge=small.battery_grid_charge[0].copy()),
        ),
        "small, grid charge of no dimension": (
            "small",
            replace(small, battery_grid_charge=np.array(0.0)),
        ),
        "small, export of three dimensions": (
            "small",
            replace(small, battery_export=small.battery_export[:, :, None].copy()),
        ),
        "small, export of three dimensions, two in the last": (
            "small",
            replace(small, battery_export=np.repeat(small.battery_export[:, :, None], 2, axis=2)),
        ),
        "many, starts of one dimension": ("many", replace(many, appliance_starts=starts[0].copy())),
        "many, starts of no dimension": ("many", replace(many, appliance_starts=np.array(3))),
        "many, starts of three dimensions, earlier": (
            "many",
            replace(many, appliance_starts=np.zeros((*starts.shape, 1), dtype=np.int64)),
        ),
        "many, starts of three dimensions, later": (
            "many",
            replace(many, appliance_starts=np.full((*starts.shape, 1), 5, dtype=np.int64)),
        ),
        "many, starts of three dimensions, none in the last": (
            "many",
            replace(many, appliance_starts=np.zeros((*starts.shape, 0), dtype=np.int64)),
        ),
    }
    for label, (problem, plan) in previous.items():
        shifted.call(f"{label}, shift 1", problem, plan, 1, None, None)


def _heat_cases(rng: np.random.Generator) -> list[Case]:
    rule = Case(
        "search/warmstart/thermal_rule_heat",
        thermal_rule_heat,
        "warmstart.thermal_rule_heat with the inputs of DeviceSearch for a plan without heat.",
    )
    trim = Case(
        "search/warmstart/trim_heat_window",
        trim_heat_window,
        "warmstart._trim_heat_window with heats of very different magnitude.",
    )
    for problem in ("quarter", "heated", "heated~blocked", "rough"):
        task = ss.problem(problem)
        for device in range(len(task.thermal)):
            unit = _cached(task.thermal[device])
            room, budget = _seed_inputs(problem, device)
            tag = f"{problem}, device {device}"
            rule.call(f"{tag}, budget of the search", unit, room, budget)
            rule.call(f"{tag}, no budget limit", unit, room, np.full(task.slots, np.inf))
            rule.call(f"{tag}, warm room", unit, room + 30.0, budget)
            long_unit = _repeated(task.thermal[device], 500)
            repeats = 500 // task.slots + 1
            long_room = np.concatenate([room] * repeats)[:500]
            long_budget = np.concatenate([budget] * repeats)[:500]
            rule.call(f"{tag}, 500 slots", long_unit, long_room, long_budget)
            slots = task.slots
            for first, last in ((0, slots), (1, min(slots, 21)), (slots // 2, slots)):
                count = last - first
                heat = rng.uniform(0.0, 1.0, count) * 10.0 ** rng.uniform(-3.0, 7.0, count)
                heat[rng.random(count) < 0.2] = 0.0
                trim.call(
                    f"{tag}, window {first}:{last}",
                    unit,
                    first,
                    last,
                    room[first:last] - rng.uniform(0.0, 5.0, count),
                    room[first:last] + rng.uniform(-2.0, 2.0, count),
                    heat,
                    rng.normal(0.0, 3.0, unit.states),
                )
    _lengths_of_the_room(rule, trim)
    return [rule, trim]


def _lengths_of_the_room(rule: Case, trim: Case) -> None:
    """Record the seed of ``heated`` device 0 with rooms and budgets of other lengths."""
    task = ss.problem("heated")
    unit = _cached(task.thermal[0])
    room, budget = _seed_inputs("heated", 0)
    slots = task.slots
    zero = np.zeros(slots)
    for label, chosen_room, chosen_budget in (
        ("a warm room of one value, no budget", np.full(1, 35.0), zero),
        ("a warm room of 23 values, no budget", np.full(slots - 1, 35.0), zero),
        ("a warm room of 25 values, no budget", np.full(slots + 1, 35.0), zero),
        ("a cold room of one value", np.full(1, 0.0), budget),
        ("a cold room, an empty budget", np.zeros(slots), np.zeros(0)),
        ("a cold room, a short budget", np.zeros(slots), budget[:3]),
    ):
        rule.call(f"heated, device 0, {label}", unit, chosen_room, chosen_budget)
    heat = np.full(slots, 2000.0)
    added = np.zeros(unit.states)
    target = room + 1.0
    for label, chosen_room, chosen_target, chosen_heat in (
        ("a short room", room[:3], target, heat),
        ("a long room", np.concatenate((room, room[:2])), target, heat),
        ("a target of one value", room, target[:1], heat),
        ("a short target", room, target[:3], heat),
        ("one slot, a long room", room[:4], target[:1], heat[:1]),
        ("one slot, a long room and target", room[:4], target[:4], heat[:1]),
    ):
        trim.call(
            f"heated, device 0, {label}",
            unit,
            0,
            len(chosen_heat),
            np.ascontiguousarray(chosen_room),
            np.ascontiguousarray(chosen_target),
            chosen_heat.copy(),
            added,
        )


def record() -> list[Case]:
    """Return the cases of the start plans."""
    rng = np.random.default_rng(SEED)
    return [*_plan_cases(rng), *_heat_cases(rng)]
