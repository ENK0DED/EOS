"""Golden cases of ``akkudoktoreos.optimization.planner`` and ``optimization.solution``.

A planning task is built from a setup of ``searchscenarios`` (problem, objective settings,
search settings), a time grid that matches the problem (the fields of ``TimeGrid`` with the
date-times as descriptors of ``parity.targets.datetimeutil``), the forecasts the problem holds
(control part and tail), generated device ids, and per thermal device a comfort band per slot
(``[min, target, max]``) and the optional presence series.

``run_planning`` runs with the frozen clock of the call (``ctx``), the UUIDs of the
instructions counted from 1 (``00000000-0000-4000-8000-000000000001``, ...), and a search
clock ``[start, step]`` with the starts searched one after the other (as in
``searchsearch``). The result holds the plan, the dumps (``model_dump(mode="json")``) of the
native solution, the instructions and the thermal plans, the fields of the
``OptimizationSolution`` and its two frames (the index as ISO text, the columns after
``date_time``), and the plans read back from the frames and from the instructions.
"""

import contextlib
import types
import uuid
from typing import Any, Iterator, Optional

import numpy as np
import pandas as pd

from akkudoktoreos.core import emplan
from akkudoktoreos.optimization import planner as pl
from akkudoktoreos.optimization import solution as so
from akkudoktoreos.optimization.kernel import Plan
from akkudoktoreos.optimization.objective import ObjectiveSettings
from akkudoktoreos.optimization.request.grid import Forecasts, TimeGrid
from akkudoktoreos.optimization.request.task import PlanningTask
from akkudoktoreos.optimization.request.thermal import ThermalDeviceInfo
from akkudoktoreos.optimization.search.settings import SearchSettings, SearchSpace
from akkudoktoreos.optimization.solutionmodel import PlanningWarning
from akkudoktoreos.thermal.thermalmodels import ThermalComfortBand
from parity.case import Case
from parity.targets import datetimeutil as dtu_target
from parity.targets import searchscenarios as ss
from parity.targets.datetimeutil import _ctx, _dt, _tz, decode, encode
from parity.targets.searchbasics import _space
from parity.targets.searchsearch import _scripted, _StepClock

SEED = 20261214
BERLIN = _tz("Europe/Berlin")
# The frozen clock: 2026-09-16 10:20:30.250 in Berlin (microseconds since the epoch).
CTX = _ctx("Europe/Berlin", now=1_789_546_830_250_000)
CLOCK = [0.0, 0.001]


class _Uuids:
    """``uuid.uuid4`` of ``emplan`` while recording: a counter, from 1 for each call."""

    def __init__(self) -> None:
        self.count = 0

    def uuid4(self) -> uuid.UUID:
        self.count += 1
        return uuid.UUID(f"00000000-0000-4000-8000-{self.count:012x}")


@contextlib.contextmanager
def _counted_uuids() -> Iterator[None]:
    saved = emplan.uuid
    emplan.uuid = types.SimpleNamespace(uuid4=_Uuids().uuid4)  # type: ignore[assignment]
    try:
        yield
    finally:
        emplan.uuid = saved


def ids(prefix: str, count: int) -> list[str]:
    """Device ids ``<prefix>1``, ``<prefix>2``, ..."""
    return [f"{prefix}{index + 1}" for index in range(count)]


def _ids(setup: dict[str, Any], kind: str, prefix: str, count: int) -> tuple[str, ...]:
    """The first ``count`` ids a setup names for a kind of device (``ids``), else generated."""
    return tuple(setup.get("ids", {}).get(kind, ids(prefix, count))[:count])


def grid_fields(problem: str, start: Any, observation: Any, tail_hours: int = 0) -> dict[str, Any]:
    """The fields of a time grid that matches a problem of ``searchscenarios``."""
    built = ss.problem(problem)
    interval = int(round(built.slot_duration_h * 3600))
    tail = len(built.tail_pv_wh)
    return {
        "interval_seconds": interval,
        "start": start,
        "observation": observation,
        "origin": start,
        "first": 0,
        "control_slots": built.slots,
        "requested_tail_slots": tail,
        "prediction_hours": 48,
        "configured_tail_slots": tail + int(tail_hours * 3600 // interval),
    }


def make_grid(fields: dict[str, Any]) -> TimeGrid:
    """The time grid of recorded fields (in the context of the call)."""
    values = dict(fields)
    for key in ("start", "observation", "origin"):
        values[key] = decode(values[key])
    return TimeGrid(**values)


def thermal_inputs(problem: str, presence: bool = False) -> list[dict[str, Any]]:
    """Per thermal device the bands of the comfort range and the presence series."""
    built = ss.problem(problem)
    inputs = []
    for number, unit in enumerate(built.thermal):
        low = np.asarray(unit.comfort_min_c, dtype=float)
        high = np.asarray(unit.comfort_max_c, dtype=float)
        bands = [[float(a), float((a + b) / 2), float(b)] for a, b in zip(low, high)]
        probability: Optional[list[Optional[float]]] = None
        weight: Optional[np.ndarray] = None
        if presence and number == 0:
            probability = [None if slot % 5 == 0 else (slot % 7) / 7 for slot in range(built.slots)]
            weight = np.array([0.5 + 0.5 * ((slot % 3) == 0) for slot in range(built.slots)])
        inputs.append(
            {"bands": bands, "presence_probability": probability, "presence_comfort_weight": weight}
        )
    return inputs


def make_task(
    setup: dict[str, Any], grid: dict[str, Any], schedules: Any, thermal: list[dict[str, Any]]
) -> PlanningTask:
    """The planning task of a setup (in the context of the call)."""
    problem = ss.problem(setup["problem"])
    objective = ss.objective_settings(setup["problem"], setup["objective"]) or ObjectiveSettings()
    search = SearchSettings() if setup["search"] is None else ss.settings(setup["search"])
    space = _space(schedules) or SearchSpace.default(problem)
    infos = tuple(
        ThermalDeviceInfo(
            source_id=_ids(setup, "heat_sources", "heatpump", len(problem.thermal))[number],
            zone_id=f"zone{number + 1}",
            params=unit,
            bands=tuple(
                ThermalComfortBand(
                    min_temperature_c=low, target_temperature_c=target, max_temperature_c=high
                )
                for low, target, high in spec["bands"]
            ),
            comfort_eur_per_kh=0.1,
            protection_eur_per_kh=1.0,
            presence_probability=(
                None
                if spec["presence_probability"] is None
                else tuple(spec["presence_probability"])
            ),
            presence_comfort_weight=spec["presence_comfort_weight"],
        )
        for number, (unit, spec) in enumerate(zip(problem.thermal, thermal))
    )
    forecasts = Forecasts(
        pv_wh=np.concatenate([problem.pv_wh, problem.tail_pv_wh]),
        load_wh=np.concatenate([problem.load_wh, problem.tail_load_wh]),
        price_per_wh=np.concatenate(
            [problem.import_price_per_wh, problem.tail_import_price_per_wh]
        ),
        tariff_per_wh=np.concatenate(
            [problem.feed_in_tariff_per_wh, problem.tail_feed_in_tariff_per_wh]
        ),
        control_slots=problem.slots,
        tail_limited_by=tuple(setup.get("tail_limited_by", ())),
    )
    return PlanningTask(
        problem=problem,
        objective=objective,
        search=search,
        space=space,
        grid=make_grid(grid),
        forecasts=forecasts,
        battery_ids=_ids(setup, "batteries", "battery", len(problem.batteries)),
        vehicle_ids=_ids(setup, "vehicles", "ev", len(problem.vehicles)),
        inverter_ids=tuple(ids("inverter", len(problem.inverters))),
        appliance_ids=_ids(setup, "appliances", "dishwasher", len(problem.appliances)),
        appliance_pinned_end_slots=tuple(setup.get("pinned", (0,) * len(problem.appliances))),
        thermal=infos,
        warnings=tuple(PlanningWarning(**warning) for warning in setup.get("warnings", ())),
    )


def _frame(frame: pd.DataFrame) -> dict[str, Any]:
    """A frame as recorded: the index as ISO text, the columns after ``date_time``."""
    columns: dict[str, Any] = {}
    for name in frame.columns:
        if name == "date_time":
            continue
        column = frame[name]
        if column.dtype == object:
            columns[name] = [None if value is None else float(value) for value in column]
        else:
            columns[name] = [float(value) for value in column]
    return {"index": [stamp.isoformat() for stamp in frame.index], "columns": columns}


def _read_back(plan: Any, read: Any) -> Any:
    """``"plan"`` for a plan read back equal to the plan (every array, bit for bit), else it."""
    same = all(
        np.array_equal(getattr(plan, name), getattr(read, name), equal_nan=True)
        and getattr(plan, name).dtype == getattr(read, name).dtype
        for name in (
            "battery_grid_charge",
            "battery_discharge_limit",
            "battery_pv_charge",
            "battery_export",
            "vehicle_charge",
            "appliance_starts",
            "thermal_heat_w",
        )
    )
    return "plan" if same else read


def _outcome(outcome: so.PlanningOutcome) -> dict[str, Any]:
    task = outcome.task
    solution_frame, prediction_frame = so.solution_frames(task, outcome.plan, outcome.result)
    optimization = outcome.optimization_solution
    heat = {
        info.source_id: outcome.plan.thermal_heat_w[number]
        for number, info in enumerate(task.thermal)
    }
    return {
        "plan": outcome.plan,
        "solution": outcome.solution.model_dump(mode="json"),
        "optimization_solution": {
            "id": optimization.id,
            "generated_at": encode(optimization.generated_at),
            "comment": optimization.comment,
            "valid_from": encode(optimization.valid_from),
            "valid_until": encode(optimization.valid_until),
            "total_losses_energy_wh": optimization.total_losses_energy_wh,
            "total_revenues_amt": optimization.total_revenues_amt,
            "total_costs_amt": optimization.total_costs_amt,
            "fitness_score": sorted(optimization.fitness_score),
            "prediction": _frame(prediction_frame),
            "solution": _frame(solution_frame),
        },
        "energy_management_plan": outcome.energy_management_plan.model_dump(mode="json"),
        "thermal_plans": [plan.model_dump(mode="json") for plan in outcome.thermal_plans],
        "plan_from_frames": _read_back(
            outcome.plan, so.plan_from_frames(task, solution_frame, prediction_frame)
        ),
        "plan_from_instructions": _read_back(
            outcome.plan, so.plan_from_instructions(task, outcome.energy_management_plan, heat)
        ),
    }


def run_planning(
    ctx: dict[str, Any],
    setup: dict[str, Any],
    grid: dict[str, Any],
    schedules: Any,
    thermal: list[dict[str, Any]],
    changed_devices: list[str],
    previous: Optional[dict[str, Any]],
    plan_ttl_seconds: int,
    clock: list[float],
) -> dict[str, Any]:
    """``run_planning`` of one task.

    ``previous`` is ``{plan, start, interval_seconds, same}`` (``same``: the
    signature of the task, else that of another task).
    """
    with dtu_target._context(ctx), _counted_uuids(), _scripted(_StepClock(*clock), []):
        task = make_task(setup, grid, schedules, thermal)
        warm = None
        if previous is not None:
            signature = pl.signature_of(task)
            if not previous["same"]:
                signature = signature[:-1] + (signature[-1] + 1,)
            warm = pl.WarmStart(
                previous["plan"], decode(previous["start"]), previous["interval_seconds"], signature
            )
        outcome = pl.run_planning(task, warm, changed_devices, plan_ttl_seconds)
        return _outcome(outcome)


def battery_operation(g: float, d: float, p: float, e: float, carries_pv_limit: bool) -> list[Any]:
    """``battery_operation`` with the mode as its value."""
    mode, factor = so.battery_operation(g, d, p, e, carries_pv_limit=carries_pv_limit)
    return [str(mode), factor]


def output_names(
    ctx: dict[str, Any], setup: dict[str, Any], grid: dict[str, Any], names: dict[str, list[str]]
) -> dict[str, Any]:
    """``output_names`` of a task whose devices have the given ids (``ids`` of the setup)."""
    with dtu_target._context(ctx):
        task = make_task({**setup, "ids": names}, grid, None, thermal_inputs(setup["problem"]))
        found = so.output_names(task)
        return {table: [list(pair) for pair in pairs] for table, pairs in found.items()}


def check_output_names(
    ctx: dict[str, Any], setup: dict[str, Any], grid: dict[str, Any], names: dict[str, list[str]]
) -> None:
    """``check_output_names`` of a task whose devices have the given ids."""
    with dtu_target._context(ctx):
        task = make_task({**setup, "ids": names}, grid, None, thermal_inputs(setup["problem"]))
        so.check_output_names(task)


def reserve_slots(problem: str) -> Any:
    """``reserve_slots`` of a problem of ``searchscenarios``."""
    return so.reserve_slots(ss.problem(problem))


def reserve_limited_slots(problem: str, plan: Plan) -> Any:
    """``reserve_limited_slots`` of a plan and its simulation."""
    built = ss.problem(problem)
    return so.reserve_limited_slots(built, plan, so.simulate(built, plan))


def planned_import_w(problem: str, plan: Plan) -> Any:
    """``planned_import_w`` of a plan and its simulation."""
    built = ss.problem(problem)
    return so.planned_import_w(built, plan, so.simulate(built, plan))


def battery_import_thresholds(problem: str, plan: Plan) -> Any:
    """``battery_import_thresholds`` of a plan and its simulation."""
    built = ss.problem(problem)
    return so.battery_import_thresholds(built, plan, so.simulate(built, plan))


def vehicle_operation(level: float) -> list[Any]:
    """``vehicle_operation`` with the mode as its value."""
    mode, factor = so.vehicle_operation(level)
    return [str(mode), factor]


def record() -> list[Case]:
    """Record the cases of the planner and the solution."""
    dtu_target._check_versions()
    with dtu_target._bundled_zone_data(), dtu_target._frozen_clock():
        return _cases()


def _setup(
    problem: str, objective: str, search: Optional[str] = None, **extra: Any
) -> dict[str, Any]:
    return {"problem": problem, "objective": objective, "search": search, **extra}


def _cases() -> list[Case]:
    runs = Case(
        "optimization/planner/run_planning",
        run_planning,
        "run_planning on the setups of the search (no device, batteries only, several of "
        "each, an absent vehicle, heat pumps with and without presence, 15-minute and "
        "uneven slots, a tail), with the run inside slot 0 and on its start; warm starts "
        "(the same devices, others, one that starts after the run, one that has elapsed), "
        "events of planned and left-out devices and of an unknown one; batteries whose "
        "instructions carry a PV charge limit on the setups with curtailed PV, and one whose "
        "do not although the search limits it; reserves with an import threshold.",
    )
    start = _dt((2026, 9, 16, 10, 0, 0), BERLIN)
    inside = _dt((2026, 9, 16, 10, 20, 30), BERLIN)
    quarter_start = _dt((2026, 9, 16, 10, 15, 0), BERLIN)
    quarter_inside = _dt((2026, 9, 16, 10, 20, 30), BERLIN)
    for problem, objective in ss.SETUPS + (("many~away", "targets"), ("heated~blocked", "thermal")):
        built = ss.problem(problem)
        if built.slot_duration_h == 1.0:
            begin, observed = start, inside
        else:
            begin, observed = quarter_start, quarter_inside
        search = (
            "fewer"
            if built.slots * max(1, len(built.batteries) + len(built.vehicles)) > 100
            else None
        )
        runs.call(
            f"{problem}: {objective}",
            CTX,
            _setup(problem, objective, search),
            grid_fields(problem, begin, observed),
            None,
            thermal_inputs(problem),
            [],
            None,
            1800,
            CLOCK,
        )
    runs.call(
        "heated with presence, run on the slot start",
        CTX,
        _setup("heated", "thermal"),
        grid_fields("heated", start, start),
        None,
        thermal_inputs("heated", presence=True),
        [],
        None,
        900,
        CLOCK,
    )
    runs.call(
        "small with a requested tail",
        CTX,
        _setup("small", "fixed", tail_limited_by=["load", "feed-in tariff"]),
        grid_fields("small", start, inside, tail_hours=12),
        None,
        [],
        [],
        None,
        1800,
        CLOCK,
    )
    runs.call(
        "house+tail shortened",
        CTX,
        _setup("house+tail", "lookahead", tail_limited_by=["import price"]),
        grid_fields("house+tail", start, inside, tail_hours=48),
        None,
        [],
        [],
        None,
        1800,
        CLOCK,
    )
    small_plan = ss.plan("small", 0)
    for label, prev_start, same in (
        ("warm start one slot later", _dt((2026, 9, 16, 9, 0, 0), BERLIN), True),
        ("warm start same slot", start, True),
        ("warm start of other devices", _dt((2026, 9, 16, 9, 0, 0), BERLIN), False),
        ("warm start after the run", _dt((2026, 9, 16, 11, 0, 0), BERLIN), True),
        ("warm start elapsed", _dt((2026, 9, 15, 10, 0, 0), BERLIN), True),
    ):
        runs.call(
            label,
            CTX,
            _setup("small", "fixed"),
            grid_fields("small", start, inside),
            None,
            [],
            [],
            {"plan": small_plan, "start": prev_start, "interval_seconds": 3600, "same": same},
            1800,
            CLOCK,
        )
    left_out = [{"code": "thermal_not_planned", "message": "left out", "devices": ["heatpump9"]}]
    for label, changed in (
        ("event of a battery and a vehicle", ["ev1", "battery2", "ev1"]),
        ("event of a left-out device", ["heatpump9", "battery1"]),
        ("event of an unknown device", ["battery1", "zz", "aa"]),
    ):
        runs.call(
            label,
            CTX,
            _setup("hollow", "targets", warnings=left_out),
            grid_fields("hollow", start, inside),
            None,
            [],
            changed,
            None,
            1800,
            CLOCK,
        )
    runs.call(
        "pinned run of an appliance",
        CTX,
        _setup("house", "none", pinned=[3]),
        grid_fields("house", start, inside),
        None,
        [],
        [],
        None,
        1800,
        CLOCK,
    )

    for problem, objective in ss.LIMIT_SETUPS:
        for search in ("limitfewer", "limitsome"):
            runs.call(
                f"{problem}: {objective}, {search}",
                CTX,
                _setup(problem, objective, search),
                grid_fields(problem, start, inside),
                None,
                thermal_inputs(problem),
                [],
                None,
                1800,
                CLOCK,
            )
    for label, names in (
        (
            "grid charging of a battery and charging of a vehicle",
            {"vehicles": ["battery1_grid", "e", "f"]},
        ),
        (
            "other ids",
            {"batteries": ["cellar", "attic", "shed"], "vehicles": ["car", "bike", "van"]},
        ),
    ):
        runs.call(
            label,
            CTX,
            _setup("many", "targets", "fewer", ids=names),
            grid_fields("many", start, inside),
            None,
            [],
            [],
            None,
            1800,
            CLOCK,
        )

    operations = Case(
        "optimization/planner/battery_operation",
        battery_operation,
        "battery_operation of every carried combination and every refused one, at the "
        "boundaries (PV charge on and full and discharge ceiling 1 within the tolerance), "
        "each for a battery whose instructions carry a PV charge limit and for one without.",
    )
    for g, d, p, e in (
        (0.0, 0.0, 0.0, 0.0),
        (0.0, 0.0, 1e-9, 0.0),
        (0.0, 0.0, 1.0000000000000002e-9, 0.0),
        (0.0, 0.0, 1.0 - 1e-9, 0.0),
        (0.0, 0.0, 0.9999999989999999, 0.0),
        (0.0, 0.4, 1e-9, 0.0),
        (0.0, 0.4, 0.3, 0.0),
        (0.0, 0.4, 1.0 - 1e-10, 0.0),
        (0.7, 0.0, 0.3, 0.0),
        (0.7, 0.0, 1.0 - 1e-10, 0.0),
        (0.7, 0.0, 1.0 - 1e-8, 0.0),
        (0.0, 1.0, 1e-10, 0.5),
        (0.0, 1.0, 1e-8, 0.5),
        (0.0, 1.0 + 1e-8, 0.0, 0.5),
        (0.0, 0.0, float("nan"), 0.0),
        (0.0, 0.3, float("nan"), 0.0),
        (0.0, 0.0, 1.0, 0.0),
        (0.0, 0.0, 0.5, 0.0),
        (0.0, 0.0, 0.5000001, 0.0),
        (0.0, 0.3, 1.0, 0.0),
        (0.7, 0.0, 1.0, 0.0),
        (0.0, 1.0, 0.0, 0.5),
        (0.0, 1.0 - 1e-10, 0.0, 1.0),
        (0.0, 1.0 - 1e-8, 0.0, 1.0),
        (0.5, 0.2, 1.0, 0.0),
        (0.5, 0.0, 1.0, 0.1),
        (0.5, 0.0, 0.0, 0.0),
        (0.0, 1.0, 1.0, 0.5),
        (0.0, 0.5, 0.0, 0.5),
        (0.0, 0.4, 0.0, 0.0),
        (-0.0, -0.0, 0.0, -0.0),
        (float("nan"), 0.0, 1.0, 0.0),
    ):
        for carries in (False, True):
            operations.call(f"g={g} d={d} p={p} e={e} limit={carries}", g, d, p, e, carries)

    table_names = Case(
        "optimization/planner/output_names",
        output_names,
        "output_names of no device, of every kind of device and of several of each.",
    )
    checks = Case(
        "optimization/planner/check_output_names",
        check_output_names,
        "check_output_names of ids whose results overwrite those of another device (controls, "
        "solution, prediction) or of the house, of equal ids of one kind, and of ids that "
        "only look alike.",
    )
    for problem, objective in (("nothing", "default"), ("many", "targets"), ("heated", "thermal")):
        fields = grid_fields(problem, start, start)
        table_names.call(problem, CTX, _setup(problem, objective), fields, {})
        checks.call(problem, CTX, _setup(problem, objective), fields, {})
    for label, problem, objective, names in (
        ("vehicle and grid charging", "many", "targets", {"vehicles": ["battery1_grid", "e"]}),
        ("vehicle and PV charging", "many", "targets", {"vehicles": ["e", "battery3_pv"]}),
        ("equal batteries", "many", "targets", {"batteries": ["a", "a", "c"]}),
        ("battery and vehicle", "many", "targets", {"batteries": ["b", "ev2", "c"]}),
        ("vehicle and appliance", "many", "targets", {"appliances": ["ev1", "z"]}),
        ("house figure of an appliance", "many", "targets", {"appliances": ["z", "load"]}),
        ("house figure of a vehicle", "many", "targets", {"vehicles": ["load", "e"]}),
        ("equal heat sources", "heated", "thermal", {"heat_sources": ["hp"] * 4}),
        ("alike only", "many", "targets", {"batteries": ["ev1_", "EV1", "ev1_grid_"]}),
        ("empty ids", "many", "targets", {"batteries": ["", "", "c"]}),
        ("a quote in an id", "many", "targets", {"batteries": ["it's", "it's", "c"]}),
    ):
        fields = grid_fields(problem, start, start)
        table_names.call(label, CTX, _setup(problem, objective), fields, names)
        checks.call(label, CTX, _setup(problem, objective), fields, names)

    reserved = Case(
        "optimization/planner/reserve_slots",
        reserve_slots,
        "reserve_slots of problems with and without discharge floors.",
    )
    limited = Case(
        "optimization/planner/reserve_limited_slots",
        reserve_limited_slots,
        "reserve_limited_slots of random plans: batteries with and without an import "
        "threshold, floors in some slots, export and discharge in a reserve window.",
    )
    imports = Case(
        "optimization/planner/planned_import_w",
        planned_import_w,
        "planned_import_w of random plans: a load margin, vehicles that get full, cycles "
        "started in a first slot already running, uneven slots.",
    )
    thresholds = Case(
        "optimization/planner/battery_import_thresholds",
        battery_import_thresholds,
        "battery_import_thresholds of random plans: the connection limit, the reserve, both, "
        "none; grid charging and a held full charge in a reserve window.",
    )
    for problem in (
        "standby",
        "many",
        "many~hold",
        "many~holdshave",
        "rough",
        "house",
        "small~limit",
        "bare",
    ):
        reserved.call(problem, problem)
        for choice in (None, 0, 1, 2):
            for case in (limited, imports, thresholds):
                case.call(f"{problem} {choice}", problem, ss.plan(problem, choice))

    controls = Case(
        "optimization/planner/battery_controls",
        so.battery_controls,
        "battery_controls of every mode of batteries, a mode of vehicles and an unknown one.",
    )
    for mode, factor in (
        ("IDLE", 1.0),
        ("NON_EXPORT", 1.0),
        ("SELF_CONSUMPTION", 0.4),
        ("FORCED_CHARGE", 0.8),
        ("GRID_SUPPORT_EXPORT", 0.5),
        ("GRID_SUPPORT_IMPORT", 1.0),
        ("PEAK_SHAVING", 1.0),
        ("idle", 1.0),
        ("x'y", 1.0),
    ):
        controls.call(mode, mode, factor)

    vehicles = Case(
        "optimization/planner/vehicle_operation",
        vehicle_operation,
        "vehicle_operation of levels above, at and below zero.",
    )
    for level in (0.0, -0.0, 0.25, 1.0, -0.5):
        vehicles.call(str(level), level)

    levels = Case(
        "optimization/planner/vehicle_level",
        so.vehicle_level,
        "vehicle_level of the modes of vehicles and of others.",
    )
    for mode, factor in (("GRID_SUPPORT_IMPORT", 0.4), ("IDLE", 1.0), ("FORCED_CHARGE", 1.0)):
        levels.call(mode, mode, factor)
    return [
        runs,
        operations,
        controls,
        vehicles,
        levels,
        table_names,
        checks,
        reserved,
        limited,
        imports,
        thresholds,
    ]
