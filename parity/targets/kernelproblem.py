"""Golden cases of ``akkudoktoreos.optimization.kernel.problem``.

- ``scenarios``: the problems of ``parity.targets.kernelscenarios`` by name, each as the
  dataclass after its validation. The other kernel cases refer to a problem by this name
  and do not repeat it.
- ``planning_problem``: the validation of ``PlanningProblem``, every message, on the problem
  ``small`` with some arguments replaced.
- ``kernel_arrays``: the flat arrays of each problem (without the load table, which is the
  case ``kernel/selfconsumption/load_table``), and the problems they cannot be built for.
- ``idle``, ``copy``, ``validate``: the methods of ``Plan``.
"""

import dataclasses
import math
from typing import Any

import numpy as np

from akkudoktoreos.devices.models.appliance import ApplianceParams
from akkudoktoreos.devices.models.inverter import InverterParams
from akkudoktoreos.devices.models.storage import StorageParams
from akkudoktoreos.optimization.kernel.problem import GridConnection, Plan, PlanningProblem
from parity.case import Case
from parity.targets import kernelscenarios as ks
from parity.targets import thermalscenarios as ts

SEED = 20261223

NAN = math.nan
INF = math.inf

# The series of the problem ``small`` have this many values.
_SLOTS = 6

_TABLE = ("load_axis", "load_levels", "load_values")


def planning_problem(scenario: str, changes: dict[str, Any]) -> dict[str, Any]:
    """Build a ``PlanningProblem`` from the arguments of another one with some replaced.

    Args:
        scenario: Name of the problem of ``kernelscenarios`` whose fields are the arguments.
        changes: The arguments that are replaced, by name.

    Returns:
        What the validation sets: the number of slots, the cycles per appliance and the
        eight series.
    """
    base = ks.scenario(scenario)
    arguments = {field.name: getattr(base, field.name) for field in dataclasses.fields(base)}
    arguments.update(changes)
    problem = PlanningProblem(**arguments)
    return {
        "slots": problem.slots,
        "appliance_cycles": problem.appliance_cycles,
        "pv_wh": problem.pv_wh,
        "load_wh": problem.load_wh,
        "import_price_per_wh": problem.import_price_per_wh,
        "feed_in_tariff_per_wh": problem.feed_in_tariff_per_wh,
        "tail_pv_wh": problem.tail_pv_wh,
        "tail_load_wh": problem.tail_load_wh,
        "tail_import_price_per_wh": problem.tail_import_price_per_wh,
        "tail_feed_in_tariff_per_wh": problem.tail_feed_in_tariff_per_wh,
        "load_margin_wh": problem.load_margin_wh,
    }


def kernel_arrays(scenario: str) -> dict[str, Any]:
    """Return ``kernel_arrays()`` of a problem of ``kernelscenarios`` without the load table."""
    data = ks.scenario(scenario).kernel_arrays()
    return {name: value for name, value in data.items() if name not in _TABLE}


def idle(scenario: str) -> dict[str, Any]:
    """Return the arrays of ``Plan.idle`` for a problem of ``kernelscenarios``."""
    return ks.plan_fields(Plan.idle(ks.scenario(scenario)))


def idle_cycles(scenario: str, power: int, less: int) -> dict[str, Any]:
    """Return the arrays of ``Plan.idle`` for a problem with ``2**power - less`` cycles.

    Every appliance of the problem gets that number of cycles. A golden value holds ints of
    64 bits with a sign, so the number is given by a power.
    """
    problem = ks.scenario(scenario)
    cycles = (2**power - less,) * len(problem.appliances)
    return ks.plan_fields(Plan.idle(dataclasses.replace(problem, appliance_cycles=cycles)))


def copy(plan: dict[str, Any]) -> dict[str, Any]:
    """Return the arrays of the copy of a plan, and whether one of them is the same array."""
    original = Plan(**plan)
    duplicate = original.copy()
    same = any(
        getattr(original, field.name) is getattr(duplicate, field.name)
        for field in dataclasses.fields(Plan)
    )
    return {"plan": ks.plan_fields(duplicate), "same_array": same}


def validate(scenario: str, changes: dict[str, Any]) -> None:
    """Call ``Plan.validate`` on the idle plan of a problem with some arrays replaced."""
    problem = ks.scenario(scenario)
    fields = ks.plan_fields(Plan.idle(problem))
    fields.update(changes)
    Plan(**fields).validate(problem)


def _scenarios_case() -> Case:
    case = Case(
        "kernel/problem/scenario",
        ks.scenario,
        "The problems of parity.targets.kernelscenarios by name: the valid ones (house, many, "
        "quarter, heated, pvonly, derated, moment, rough, small, nothing) and the ones the "
        "kernel fails on (stalled, tables, stepless, nanstep, nantable, nanrange). Other cases "
        "name "
        "their problem.",
    )
    for name in ks.names():
        case.call(name, name)
    return case


def _problem_case() -> Case:
    case = Case(
        "kernel/problem/planning_problem",
        planning_problem,
        "The validation on the problem small (6 slots, a battery, an inverter) with some "
        "arguments replaced: valid ones, every message, and pairs of faults that show the "
        "order of the checks. Rust cannot build the calls whose label starts with "
        "'python only' (a series with two dimensions, an int in the message). A load margin is "
        "empty or has a value per slot, none of them negative (a NaN is not). A series "
        "without dimension is the series of its one value, and the int 1 is the fraction 1.0: "
        "Rust replays those with the values they become.",
    )
    rng = np.random.default_rng(SEED)
    series = rng.uniform(0.0, 900.0, _SLOTS)
    battery = StorageParams(capacity_wh=5000.0)
    vehicle = StorageParams(capacity_wh=40000.0, is_vehicle=True)
    lone = InverterParams(max_power_w=4000.0, battery_index=None)
    appliance = ApplianceParams(run_energy_wh=(300.0, 200.0))
    tail = rng.uniform(0.0, 500.0, 4)
    tails = {
        "tail_pv_wh": tail,
        "tail_load_wh": tail * 0.5,
        "tail_import_price_per_wh": tail * 1e-6,
        "tail_feed_in_tariff_per_wh": tail * 1e-7,
    }

    def call(label: str, **changes: Any) -> None:
        case.call(label, "small", changes)

    call("no change")
    call("other series", pv_wh=series, load_wh=series[::-1].copy())
    call("series of ints", pv_wh=[0, 1, 2, 3, 4, 5], load_wh=(5, 4, 3, 2, 1, 0))
    call("tails", **tails)
    call(
        "no slots",
        pv_wh=np.zeros(0),
        load_wh=np.zeros(0),
        import_price_per_wh=np.zeros(0),
        feed_in_tariff_per_wh=np.zeros(0),
    )
    call("an infinite slot duration", slot_duration_h=INF)
    call("the smallest slot duration", slot_duration_h=5e-324)
    call("the smallest first slot fraction", first_slot_fraction=5e-324)
    call("a first slot fraction of 0.3", first_slot_fraction=0.3)
    call("direct marketing and limits", direct_marketing=True, grid=GridConnection(1000.0, 500.0))
    call("no battery", batteries=(), inverters=(lone,))
    call("two inverters, one without battery", inverters=(lone, InverterParams(max_power_w=1.0)))
    call(
        "two batteries, inverters in the other order",
        batteries=(battery, battery),
        inverters=(
            InverterParams(max_power_w=1.0, battery_index=1),
            lone,
            InverterParams(max_power_w=1.0, battery_index=0),
        ),
    )
    call("a vehicle", vehicles=(vehicle,))
    call("appliances without cycles", appliances=(appliance, appliance))
    call("appliances with cycles", appliances=(appliance, appliance), appliance_cycles=(3, 0))
    call("a thermal device", thermal=(ts.rough_thermal(SEED, _SLOTS, 2),))
    call("a load margin", load_margin_wh=series * 0.25)
    call("a load margin with a NaN and zeros", load_margin_wh=[0.0, -0.0, NAN, 1.0, INF, 0.0])
    call("a load margin of ints", load_margin_wh=(0, 1, 2, 3, 4, 5))

    # Every message, in the order of the checks.
    call("load_wh is shorter", load_wh=series[:5].copy())
    call("import_price_per_wh is longer", import_price_per_wh=np.zeros(7))
    call("feed_in_tariff_per_wh is empty", feed_in_tariff_per_wh=np.zeros(0))
    call("pv_wh is shorter", pv_wh=series[:2].copy())
    call("one tail is missing", **{**tails, "tail_load_wh": np.zeros(0)})
    call("one tail is longer", **{**tails, "tail_feed_in_tariff_per_wh": np.zeros(5)})
    call("only one tail", tail_import_price_per_wh=tail)
    call("a load margin that is shorter", load_margin_wh=series[:5].copy())
    call("a load margin of one value", load_margin_wh=[1.0])
    call("a load margin with a negative value", load_margin_wh=[0.0, 0.0, -5e-324, 0.0, 0.0, 0.0])
    call("a load margin that is shorter and negative", load_margin_wh=[-1.0])
    for label, duration in (("0", 0.0), ("-0.0", -0.0), ("negative", -0.25), ("NaN", NAN)):
        call(f"a slot duration that is {label}", slot_duration_h=duration)
    for fraction in (0.0, -0.0, -0.5, 1.0000000000000002, 2.0, 1e16, 1.5e-7, NAN, INF, -INF):
        call(f"a first slot fraction of {fraction!r}", first_slot_fraction=fraction)
    call("a first slot fraction of -1.5e-7", first_slot_fraction=-1.5e-7)
    call("a first slot fraction of 123456789.125", first_slot_fraction=123456789.125)
    call("no inverter", inverters=())
    call("no inverter and no battery", batteries=(), inverters=())
    call("a battery without inverter", inverters=(lone,))
    call("an inverter for a battery that is missing", batteries=())
    call(
        "two inverters for one battery",
        inverters=(InverterParams(max_power_w=1.0), InverterParams(max_power_w=2.0)),
    )
    call(
        "an inverter for battery 1 of one",
        inverters=(InverterParams(max_power_w=1.0, battery_index=1),),
    )
    call(
        "two batteries, both inverters for battery 1",
        batteries=(battery, battery),
        inverters=(
            InverterParams(max_power_w=1.0, battery_index=1),
            InverterParams(max_power_w=1.0, battery_index=1),
        ),
    )
    call("a vehicle that is not marked", vehicles=(vehicle, battery))
    call("a battery that is marked as a vehicle", batteries=(vehicle,))
    call(
        "cycles for one appliance of two", appliances=(appliance, appliance), appliance_cycles=(2,)
    )
    call("cycles without appliance", appliance_cycles=(1,))
    call("a thermal device with other slots", thermal=(ts.rough_thermal(SEED, 4, 2),))
    call(
        "the second thermal device has other slots",
        thermal=(ts.rough_thermal(SEED, _SLOTS, 2), ts.rough_thermal(SEED + 1, 9, 2)),
    )

    # Two faults: the first check wins.
    call("load_wh is shorter, tails differ", load_wh=np.zeros(1), tail_pv_wh=tail)
    call("tails differ, slot duration 0", tail_pv_wh=tail, slot_duration_h=0.0)
    call("tails differ, a negative load margin", tail_pv_wh=tail, load_margin_wh=-series)
    call("a negative load margin, slot duration 0", load_margin_wh=-series, slot_duration_h=0.0)
    call("slot duration 0, first slot fraction 2", slot_duration_h=0.0, first_slot_fraction=2.0)
    call("first slot fraction 2, no inverter", first_slot_fraction=2.0, inverters=())
    call("no inverter, vehicle not marked", inverters=(), vehicles=(battery,))
    call("battery without inverter, vehicle not marked", inverters=(lone,), vehicles=(battery,))
    call("vehicle not marked, cycles without appliance", vehicles=(battery,), appliance_cycles=(1,))
    call(
        "cycles without appliance, thermal device with other slots",
        appliance_cycles=(1,),
        thermal=(ts.rough_thermal(SEED, 4, 2),),
    )

    # What the types of the Rust port cannot hold.
    call("python only: pv_wh with two dimensions", pv_wh=np.zeros((2, _SLOTS)))
    call("python only: load_wh with two dimensions", load_wh=np.zeros((1, _SLOTS)))
    call("python only: a tail with two dimensions", tail_load_wh=np.zeros((1, 4)))
    call("python only: a load margin with two dimensions", load_margin_wh=np.zeros((1, _SLOTS)))
    call("python only: a first slot fraction that is the int 2", first_slot_fraction=2)
    # What Python turns into a value the Rust port has: np.ascontiguousarray makes a series
    # of the one value, and the int 1 is the float 1.0 in every later use.
    call("pv_wh without dimension is a series of one value", pv_wh=3.0)
    call("a first slot fraction that is the int 1", first_slot_fraction=1)
    return case


def _arrays_case() -> Case:
    case = Case(
        "kernel/problem/kernel_arrays",
        kernel_arrays,
        "The arrays of every problem of kernelscenarios, and the ones they cannot be built "
        "for: a limit table of two values, and a charge power step of 0 W with a grid import "
        "limit (Python's own division by zero, with its message); the same two behind a "
        "battery with the charge rates NaN and 1, whose order does not follow from the values "
        "(the error does); and the rates NaN, 0.5 and 1 with a step of 2**-65 W, where every "
        "order of the two positive rates asks np.arange for more elements than it allows.",
    )
    for name in ks.names():
        case.call(name, name)
    return case


def _idle_case() -> Case:
    case = Case(
        "kernel/problem/idle",
        idle,
        "The idle plan of every valid problem of kernelscenarios.",
    )
    for name in ks.VALID:
        case.call(name, name)
    return case


def _idle_cycles_case() -> Case:
    case = Case(
        "kernel/problem/idle_cycles",
        idle_cycles,
        "The idle plan of the problem house with numbers of cycles numpy has no array of "
        "start slots for: 2**63 is no dimension, and from 2**60 on the ints of a row have "
        "more bytes than 63 bits count. (2**57 cycles are more memory than a machine has, "
        "MemoryError: not recorded.)",
    )
    case.call("2**63 cycles: no dimension of numpy", "house", 63, 0)
    case.call("2**63 - 1 cycles: more bytes than 63 bits count", "house", 63, 1)
    case.call("2**60 cycles: more bytes than 63 bits count", "house", 60, 0)
    return case


def _copy_case() -> Case:
    case = Case(
        "kernel/problem/copy",
        copy,
        "The copy of a random plan of the problems many and rough, and of a plan without "
        f"thermal heat (the default of the dataclass is left out). Seed {SEED}.",
    )
    for name in ("many", "rough"):
        case.call(name, ks.plan_fields(ks.random_plan(ks.scenario(name), SEED, rough=True)))
    fields = ks.plan_fields(ks.random_plan(ks.scenario("small"), SEED))
    del fields["thermal_heat_w"]
    case.call("no thermal heat", fields)
    return case


def _validate_case() -> Case:
    case = Case(
        "kernel/problem/validate",
        validate,
        "The idle plan of a problem with arrays replaced: every message (each array with "
        "other rows, other slots, one and three dimensions), and what is accepted: other "
        "cycle counts, empty thermal heat of any shape without thermal devices.",
    )

    def call(scenario: str, label: str, **changes: Any) -> None:
        case.call(f"{scenario}: {label}", scenario, changes)

    for scenario in ks.VALID:
        call(scenario, "the idle plan")
    # many: 3 batteries, 2 vehicles, 2 appliances with 2 cycles, 48 slots, no thermal device.
    for name, rows in (
        ("battery_grid_charge", 3),
        ("battery_discharge_limit", 3),
        ("battery_pv_charge", 3),
        ("battery_export", 3),
        ("vehicle_charge", 2),
    ):
        call("many", f"{name} with a row more", **{name: np.zeros((rows + 1, 48))})
        call("many", f"{name} with a slot less", **{name: np.zeros((rows, 47))})
        call("many", f"{name} with one dimension", **{name: np.zeros(48)})
        call("many", f"{name} with three dimensions", **{name: np.zeros((rows, 48, 1))})
        call("many", f"{name} without rows", **{name: np.zeros((0, 48))})
    call(
        "many",
        "battery_export and vehicle_charge are wrong",
        battery_export=np.zeros((1, 1)),
        vehicle_charge=np.zeros((1, 1)),
    )
    call("many", "starts with one cycle", appliance_starts=np.full((2, 1), 3, dtype=np.int64))
    call("many", "starts with five cycles", appliance_starts=np.full((2, 5), -1, dtype=np.int64))
    call("many", "starts without cycles", appliance_starts=np.zeros((2, 0), dtype=np.int64))
    call("many", "starts with a row more", appliance_starts=np.zeros((3, 2), dtype=np.int64))
    call("many", "starts without rows", appliance_starts=np.zeros((0, 2), dtype=np.int64))
    call("many", "starts with one dimension", appliance_starts=np.zeros(2, dtype=np.int64))
    call(
        "many", "starts with three dimensions", appliance_starts=np.zeros((2, 2, 1), dtype=np.int64)
    )
    call("many", "thermal heat without a device", thermal_heat_w=np.zeros((1, 48)))
    call("many", "one value of thermal heat without a device", thermal_heat_w=np.zeros((1, 1)))
    call("many", "empty thermal heat (0, 0)", thermal_heat_w=np.zeros((0, 0)))
    call("many", "empty thermal heat (0, 48)", thermal_heat_w=np.zeros((0, 48)))
    call("many", "empty thermal heat (3, 0)", thermal_heat_w=np.zeros((3, 0)))
    call("many", "empty thermal heat with one dimension", thermal_heat_w=np.zeros(0))
    call(
        "many",
        "a wrong vehicle_charge and thermal heat without a device",
        vehicle_charge=np.zeros((2, 4)),
        thermal_heat_w=np.zeros((1, 48)),
    )
    call(
        "many",
        "wrong starts and thermal heat without a device",
        appliance_starts=np.zeros(2, dtype=np.int64),
        thermal_heat_w=np.zeros((1, 48)),
    )
    # heated: 1 battery, no vehicle, no appliance, 2 thermal devices, 24 slots.
    call("heated", "thermal heat with a row less", thermal_heat_w=np.zeros((1, 24)))
    call("heated", "thermal heat with a slot more", thermal_heat_w=np.zeros((2, 25)))
    call("heated", "no thermal heat", thermal_heat_w=np.zeros((0, 0)))
    call("heated", "thermal heat with one dimension", thermal_heat_w=np.zeros(24))
    call("heated", "thermal heat with three dimensions", thermal_heat_w=np.zeros((2, 24, 1)))
    call("heated", "starts with a row", appliance_starts=np.zeros((1, 1), dtype=np.int64))
    call(
        "heated",
        "starts without rows and four cycles",
        appliance_starts=np.zeros((0, 4), dtype=np.int64),
    )
    call("heated", "vehicle_charge with a row", vehicle_charge=np.zeros((1, 24)))
    call("nothing", "a slot", battery_grid_charge=np.zeros((1, 1)))
    return case


def record() -> list[Case]:
    """Record the cases of ``optimization/kernel/problem.py``."""
    return [
        _scenarios_case(),
        _problem_case(),
        _arrays_case(),
        _idle_case(),
        _idle_cycles_case(),
        _copy_case(),
        _validate_case(),
    ]
