"""Golden cases of ``akkudoktoreos.optimization.kernel.core``.

- ``rated_export_energy_ac_wh``, ``discharge_to_ac`` and ``shave_peak``: called directly on
  the packed arrays of the problems ``many`` and ``rough`` of
  ``parity.targets.kernelscenarios``, with labelled calls for every branch and ``*_each``
  cases over random inputs.
- ``run_plan`` and ``run_batch``: called directly with plan and result arrays. What is given
  (the 20 arguments from ``constants`` to ``pinned``) comes from a problem by its name, as
  ``simulate._kernel_arguments`` builds it; the problems themselves are the case
  ``kernel/problem/scenarios``. Whole simulations of many plans are in the target
  ``kernel_simulate``; here are the arguments ``simulate`` does not pass (the export ceiling),
  starts from later slots, reference states per slot, and failures.
"""

import math
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices.models import inverter as inv
from akkudoktoreos.devices.models import storage as sto
from akkudoktoreos.optimization.kernel import core
from akkudoktoreos.optimization.kernel.simulate import (
    _kernel_arguments,
    _plan_arrays,
    initial_state,
)
from parity.case import Case
from parity.targets import kernelscenarios as ks

SEED = 20261222

SWEEP = 60

NAN = math.nan
INF = math.inf


def rated_export_energy_ac_wh_each(
    s_fields: np.ndarray,
    s_tables: np.ndarray,
    i_fields: np.ndarray,
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    inverter: np.ndarray,
    battery: np.ndarray,
    export_factor: np.ndarray,
    slot_h: float,
    scale: np.ndarray,
) -> np.ndarray:
    """Call ``core.rated_export_energy_ac_wh`` for each row of the arrays."""
    return np.array(
        [
            core.rated_export_energy_ac_wh(
                s_fields, s_tables, i_fields, curve_x, curve_y, int(i), int(b), float(f), slot_h,
                float(s),
            )
            for i, b, f, s in zip(inverter, battery, export_factor, scale, strict=True)
        ]
    )  # fmt: skip


def discharge_to_ac_each(
    s_fields: np.ndarray,
    s_tables: np.ndarray,
    soc_wh: float,
    i_fields: np.ndarray,
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    inverter: int,
    battery: int,
    requested_ac_wh: np.ndarray,
    limit_factor: np.ndarray,
    slot_h: float,
    scale: float,
    floor_wh: np.ndarray,
) -> np.ndarray:
    """Call ``core.discharge_to_ac`` once per request, one after the other in the same slot.

    Returns:
        One row per call: delivered AC energy, losses, and the state afterwards: stored
        energy, raw and DC energy discharged in the slot.
    """
    storages = s_fields.shape[0]
    soc = np.zeros(storages)
    soc[battery] = soc_wh
    discharged_raw = np.zeros(storages)
    discharged_dc = np.zeros(storages)
    rows = []
    for request, factor, floor in zip(requested_ac_wh, limit_factor, floor_wh, strict=True):
        delivered, losses = core.discharge_to_ac(
            s_fields, s_tables, soc, discharged_raw, discharged_dc, i_fields, curve_x, curve_y,
            inverter, battery, float(request), float(factor), slot_h, scale, float(floor),
        )  # fmt: skip
        rows.append(
            [delivered, losses, soc[battery], discharged_raw[battery], discharged_dc[battery]]
        )
    return np.array(rows)


def shave_peak_each(
    s_fields: np.ndarray,
    s_tables: np.ndarray,
    soc: np.ndarray,
    i_fields: np.ndarray,
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    plan_discharge_limit: np.ndarray,
    spare: np.ndarray,
    slot: int,
    import_wh: np.ndarray,
    import_cap: float,
    slot_h: float,
    scale: float,
    floor_wh: np.ndarray,
) -> np.ndarray:
    """Call ``core.shave_peak`` once per import, each time from the same state.

    Returns:
        One row per call: the import that is left, the losses, and per storage the stored
        energy and the AC energy discharged afterwards.
    """
    storages = s_fields.shape[0]
    rows = []
    for value in import_wh:
        state = soc.copy()
        discharged_ac = np.zeros(storages)
        left, losses = core.shave_peak(
            s_fields, s_tables, state, np.zeros(storages), np.zeros(storages), discharged_ac,
            i_fields, curve_x, curve_y, plan_discharge_limit, spare.copy(), slot, float(value),
            import_cap, slot_h, scale, floor_wh,
        )  # fmt: skip
        rows.append([left, losses, *state, *discharged_ac])
    return np.array(rows)


def run_plan(
    scenario: str,
    start_slot: int,
    soc: np.ndarray,
    plan_grid_charge: np.ndarray,
    plan_discharge_limit: np.ndarray,
    plan_pv_charge: np.ndarray,
    plan_export: np.ndarray,
    plan_vehicle_charge: np.ndarray,
    plan_starts: np.ndarray,
    series: np.ndarray,
    device: np.ndarray,
    totals: np.ndarray,
    slot_soc_wh: Optional[np.ndarray] = None,
    rated_export_limit_wh: float = math.inf,
    constants: Optional[np.ndarray] = None,
) -> None:
    """Call ``core.run_plan`` with what is given from a problem of ``kernelscenarios``.

    Args:
        scenario: Name of the problem. The arguments from ``constants`` to ``pinned`` are
            ``simulate._kernel_arguments(problem)``: the base load without thermal devices.
        start_slot: As ``core.run_plan``.
        soc: As ``core.run_plan``.
        plan_grid_charge: As ``core.run_plan``.
        plan_discharge_limit: As ``core.run_plan``.
        plan_pv_charge: As ``core.run_plan``.
        plan_export: As ``core.run_plan``.
        plan_vehicle_charge: As ``core.run_plan``.
        plan_starts: As ``core.run_plan``.
        series: As ``core.run_plan``.
        device: As ``core.run_plan``.
        totals: As ``core.run_plan``.
        slot_soc_wh: As ``core.run_plan``.
        rated_export_limit_wh: As ``core.run_plan``.
        constants: Replaces the ``constants`` of the problem, for values a problem refuses.
    """
    arguments = list(_kernel_arguments(ks.scenario(scenario)))
    if constants is not None:
        arguments[0] = constants
    call: tuple[Any, ...] = (
        start_slot, soc, *arguments, plan_grid_charge, plan_discharge_limit, plan_pv_charge,
        plan_export, plan_vehicle_charge, plan_starts, series, device, totals, slot_soc_wh,
        rated_export_limit_wh,
    )  # fmt: skip
    core.run_plan(*call)


def run_batch(
    scenario: str,
    soc_start: np.ndarray,
    plans_grid_charge: np.ndarray,
    plans_discharge_limit: np.ndarray,
    plans_pv_charge: np.ndarray,
    plans_export: np.ndarray,
    plans_vehicle_charge: np.ndarray,
    plans_starts: np.ndarray,
    totals: np.ndarray,
) -> None:
    """Call ``core.run_batch`` with what is given from a problem of ``kernelscenarios``."""
    call: tuple[Any, ...] = (
        soc_start, *_kernel_arguments(ks.scenario(scenario)), plans_grid_charge,
        plans_discharge_limit, plans_pv_charge, plans_export, plans_vehicle_charge, plans_starts,
        totals,
    )  # fmt: skip
    core.run_batch(*call)


def _packed(name: str) -> dict[str, np.ndarray]:
    """Return the storage and inverter arrays of a problem."""
    data = ks.scenario(name).kernel_arrays()
    return {
        "s_fields": data["storage_fields"],
        "s_tables": data["storage_tables"],
        "i_fields": data["inverter_fields"],
        "curve_x": data["curve_x"],
        "curve_y": data["curve_y"],
    }


def _pairs(i_fields: np.ndarray) -> list[tuple[int, int]]:
    """Return ``(inverter, battery)`` of every inverter with a battery."""
    return [
        (inverter, int(i_fields[inverter, inv.F_BATTERY]))
        for inverter in range(i_fields.shape[0])
        if i_fields[inverter, inv.F_BATTERY] >= 0
    ]


def _request_above_delivery(
    packed: dict[str, np.ndarray], inverter: int, battery: int, soc: np.ndarray, relative: float
) -> float:
    """Return an AC request whose DC energy is ``relative`` above what the battery delivers.

    The battery is limited by its power; the request is found by iteration, as the
    efficiency of the inverter depends on it.
    """
    storages = len(soc)

    def discharged_dc(request: float) -> float:
        dc = np.zeros(storages)
        core.discharge_to_ac(
            packed["s_fields"], packed["s_tables"], soc.copy(), np.zeros(storages), dc,
            packed["i_fields"], packed["curve_x"], packed["curve_y"], inverter, battery, request,
            1.0, 1.0, 1.0, 0.0,
        )  # fmt: skip
        return float(dc[battery])

    def dc_request(request: float) -> float:
        efficiency = inv.dc_to_ac_efficiency_at(
            packed["i_fields"], packed["curve_x"], packed["curve_y"], inverter, request, 1.0, 1.0
        )
        return float(request / efficiency)

    delivered = discharged_dc(1e9)
    request = delivered
    for _ in range(200):
        request = request * (delivered * (1.0 + relative) / dc_request(request))
    above = dc_request(request) / delivered - 1.0
    if not 0.5 * relative < above < 2.0 * relative or discharged_dc(request) != delivered:
        raise RuntimeError(f"The request is {above} above the delivery, not {relative}.")
    return request


def _rated_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "kernel/core/rated_export_energy_ac_wh",
        core.rated_export_energy_ac_wh,
        "The AC export bound of each battery of the problem many at the levels 0, 0.5 and 1, "
        "in a whole and in a shorter slot, and of a battery with a discharging efficiency of "
        "0 (the bound is 0).",
    )
    many = _packed("many")
    for inverter, battery in _pairs(many["i_fields"]):
        for factor in (0.0, 0.5, 1.0):
            for scale in (1.0, 0.6):
                case.call(
                    f"inverter {inverter}, battery {battery}: level {factor}, scale {scale}",
                    *many.values(), inverter, battery, factor, 1.0, scale,
                )  # fmt: skip
    stalled = _packed("stalled")
    case.call("a discharging efficiency of 0", *stalled.values(), 0, 0, 1.0, 1.0, 1.0)

    each = Case(
        "kernel/core/rated_export_energy_ac_wh_each",
        rated_export_energy_ac_wh_each,
        f"{SWEEP} random pairs of inverter and battery, levels from -0.2 to 1.3 and slot "
        f"shares per problem (many, rough, uneven). Seed {SEED}.",
    )
    for name in ("many", "rough", "uneven"):
        packed = _packed(name)
        pairs = np.array(_pairs(packed["i_fields"]))
        chosen = pairs[rng.integers(0, len(pairs), SWEEP)]
        each.call(
            name, *packed.values(), chosen[:, 0], chosen[:, 1], rng.uniform(-0.2, 1.3, SWEEP),
            ks.scenario(name).slot_duration_h, rng.uniform(0.05, 1.0, SWEEP),
        )  # fmt: skip
    return [case, each]


def _discharge_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "kernel/core/discharge_to_ac",
        core.discharge_to_ac,
        "Each battery of the problem many through its inverter (a curve, a constant "
        "efficiency, a curve of two points): no request, no ceiling, a request the battery "
        "delivers, one above its power (with a curve the AC energy is solved for), one above "
        "what is stored, a ceiling of a half, a reserve; a NaN (constant efficiency only); "
        "an inverter and a battery with an efficiency of 0 (a division by zero); and requests "
        "whose DC energy is 4e-13 and 4e-12 above what the battery delivers (a delivery "
        "within 1e-12 of the request is not a limited one).",
    )
    many = _packed("many")
    fields = many["s_fields"]
    storages = fields.shape[0]
    for inverter, battery in _pairs(many["i_fields"]):
        capacity = fields[battery, sto.F_CAPACITY_WH]
        lowest = fields[battery, sto.F_MIN_SOC_PCT] / 100.0 * capacity
        rated = fields[battery, sto.F_MAX_DISCHARGE_W]
        calls: list[tuple[str, float, float, float, float, float]] = [
            # label, stored energy, request, ceiling, share of the slot, reserve
            ("no request", 0.6 * capacity, 0.0, 1.0, 1.0, 0.0),
            ("a negative request", 0.6 * capacity, -100.0, 1.0, 1.0, 0.0),
            ("no ceiling", 0.6 * capacity, 500.0, 0.0, 1.0, 0.0),
            ("a negative ceiling", 0.6 * capacity, 500.0, -0.5, 1.0, 0.0),
            ("a small request", 0.6 * capacity, 0.05 * rated, 1.0, 1.0, 0.0),
            ("a request", 0.6 * capacity, 0.71 * rated, 1.0, 1.0, 0.0),
            ("a request above the power", 0.9 * capacity, 3.0 * rated, 1.0, 1.0, 0.0),
            ("a request above the power of a shorter slot", 0.9 * capacity, rated, 1.0, 0.6, 0.0),
            ("a ceiling of a half", 0.9 * capacity, 0.9 * rated, 0.5, 1.0, 0.0),
            ("little stored", lowest + 120.0, 0.5 * rated, 1.0, 1.0, 0.0),
            ("at the minimum", lowest, 0.5 * rated, 1.0, 1.0, 0.0),
            ("below the minimum", 0.5 * lowest, 0.5 * rated, 1.0, 1.0, 0.0),
            ("a reserve above the minimum", 0.6 * capacity, rated, 1.0, 1.0, 0.55 * capacity),
            ("a reserve above the stored", 0.6 * capacity, rated, 1.0, 1.0, 0.8 * capacity),
            ("an infinite request", 0.6 * capacity, INF, 1.0, 1.0, 0.0),
        ]
        if many["i_fields"][inverter, inv.F_DC_TO_AC_POINTS] == 0:
            calls.append(("a request that is NaN", 0.6 * capacity, NAN, 1.0, 1.0, 0.0))
            calls.append(("a ceiling that is NaN", 0.6 * capacity, 500.0, NAN, 1.0, 0.0))
        for label, stored, request, ceiling, scale, reserve in calls:
            soc = np.zeros(storages)
            soc[battery] = stored
            case.call(
                f"inverter {inverter}, battery {battery}: {label}",
                fields, many["s_tables"], soc, np.zeros(storages), np.zeros(storages),
                many["i_fields"], many["curve_x"], many["curve_y"], inverter, battery,
                float(request), ceiling, 1.0, scale, float(reserve),
            )  # fmt: skip
    dead = many["i_fields"].copy()
    dead[1, inv.F_DC_TO_AC_EFFICIENCY] = 0.0
    soc = np.full(storages, 4000.0)
    case.call(
        "an inverter efficiency of 0",
        fields, many["s_tables"], soc, np.zeros(storages), np.zeros(storages), dead,
        many["curve_x"], many["curve_y"], 1, 0, 500.0, 1.0, 1.0, 1.0, 0.0,
    )  # fmt: skip
    for relative in (4e-13, 4e-12):
        soc = np.zeros(storages)
        soc[2] = 0.5 * fields[2, sto.F_CAPACITY_WH]
        request = _request_above_delivery(many, 3, 2, soc, relative)
        case.call(
            f"inverter 3, battery 2: a request {relative} above what is delivered",
            fields, many["s_tables"], soc, np.zeros(storages), np.zeros(storages),
            many["i_fields"], many["curve_x"], many["curve_y"], 3, 2, request, 1.0, 1.0, 1.0, 0.0,
        )  # fmt: skip
    stalled = _packed("stalled")
    case.call(
        "a discharging efficiency of 0",
        stalled["s_fields"], stalled["s_tables"], np.array([4000.0]), np.zeros(1), np.zeros(1),
        stalled["i_fields"], stalled["curve_x"], stalled["curve_y"], 0, 0, 500.0, 1.0, 1.0, 1.0,
        0.0,
    )  # fmt: skip

    each = Case(
        "kernel/core/discharge_to_ac_each",
        discharge_to_ac_each,
        f"Per battery of the problems many, rough and uneven {SWEEP // 3} calls one after the "
        "other in the same slot: random requests, ceilings and reserves, from a nearly full "
        f"battery until it is empty. Seed {SEED}.",
    )
    count = SWEEP // 3
    for name in ("many", "rough", "uneven"):
        packed = _packed(name)
        problem = ks.scenario(name)
        for inverter, battery in _pairs(packed["i_fields"]):
            capacity = packed["s_fields"][battery, sto.F_CAPACITY_WH]
            rated = packed["s_fields"][battery, sto.F_MAX_DISCHARGE_W] * problem.slot_duration_h
            ceilings = rng.choice([1.0, 1.0, 0.5, 0.25, 0.0], count)
            reserve = rng.choice([0.0, 0.0, 0.3, 0.6], count) * capacity
            each.call(
                f"{name}: inverter {inverter}, battery {battery}",
                packed["s_fields"], packed["s_tables"], float(rng.uniform(0.7, 0.95) * capacity),
                packed["i_fields"], packed["curve_x"], packed["curve_y"], inverter, battery,
                rng.uniform(0.0, 0.3, count) * rated, ceilings, problem.slot_duration_h,
                float(rng.uniform(0.3, 1.0)), reserve,
            )  # fmt: skip
    return [case, each]


def _excess_above_delivery(many: dict[str, np.ndarray], soc: np.ndarray, relative: float) -> float:
    """Return an import above a limit of 0 that is ``relative`` above what battery 1 delivers.

    Only battery 1 of the problem many is held; it is nearly empty, so it delivers less than
    any larger excess.
    """
    storages = len(soc)
    limits = np.ones((3, 1))
    limits[1] = 0.0

    def delivered(excess: float) -> float:
        discharged_ac = np.zeros(storages)
        core.shave_peak(
            many["s_fields"], many["s_tables"], soc.copy(), np.zeros(storages), np.zeros(storages),
            discharged_ac, many["i_fields"], many["curve_x"], many["curve_y"], limits,
            np.full(4, 1e6), 0, excess, 0.0, 1.0, 1.0, np.zeros(storages),
        )  # fmt: skip
        return float(discharged_ac[1])

    excess = 1e6
    for _ in range(200):
        excess = delivered(excess) * (1.0 + relative)
    above = excess / delivered(excess) - 1.0
    if not 0.5 * relative < above < 2.0 * relative:
        raise RuntimeError(f"The excess is {above} above the delivery, not {relative}.")
    return excess


def _shave_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "kernel/core/shave_peak",
        core.shave_peak,
        "The held batteries of the problem many that shave peaks (batteries 1 and 2): no "
        "limit (NaN), an import below, at and above the limit, an excess the first battery "
        "covers (the import is the limit itself), one that needs both, one above both, "
        "batteries that are not held, an inverter without capacity left, a reserve; and an "
        "excess 4e-13 and 4e-12 above what a nearly empty battery delivers (a delivery within "
        "1e-12 of the excess counts as the whole of it).",
    )
    many = _packed("many")
    fields = many["s_fields"]
    storages = fields.shape[0]
    inverters = many["i_fields"].shape[0]
    held = np.zeros((3, 4))
    free = np.ones((3, 4))
    first_free = held.copy()
    first_free[1] = 0.5
    full = fields[:, sto.F_CAPACITY_WH] * 0.9
    for label, limits, slot, import_wh, cap, spare, soc, floor in (
        ("no limit", held, 0, 5000.0, NAN, 4000.0, full, 0.0),
        ("an import below the limit", held, 0, 2000.0, 3000.0, 4000.0, full, 0.0),
        ("an import at the limit", held, 0, 3000.0, 3000.0, 4000.0, full, 0.0),
        ("a small excess", held, 1, 3000.0 + 1e-9, 3000.0, 4000.0, full, 0.0),
        ("an excess the first battery covers", held, 1, 3400.0, 3000.0, 4000.0, full, 0.0),
        ("an excess that needs both", held, 2, 7000.0, 3000.0, 4000.0, full, 0.0),
        ("an excess above both", held, 3, 12000.0, 3000.0, 4000.0, full, 0.0),
        ("an excess above the capacity left", held, 0, 9000.0, 3000.0, 700.0, full, 0.0),
        ("no capacity left", held, 0, 9000.0, 3000.0, 0.0, full, 0.0),
        ("batteries that are not held", free, 0, 9000.0, 3000.0, 4000.0, full, 0.0),
        ("the first battery is not held", first_free, 0, 9000.0, 3000.0, 4000.0, full, 0.0),
        ("empty batteries", held, 0, 9000.0, 3000.0, 4000.0, full * 0.0, 0.0),
        ("a reserve", held, 0, 9000.0, 3000.0, 4000.0, full, 0.85),
        ("an infinite import", held, 0, INF, 3000.0, 4000.0, full, 0.0),
        ("a negative limit", held, 0, 500.0, -100.0, 4000.0, full, 0.0),
    ):
        case.call(
            label,
            fields, many["s_tables"], soc.copy(), np.zeros(storages), np.zeros(storages),
            np.zeros(storages), many["i_fields"], many["curve_x"], many["curve_y"], limits,
            np.full(inverters, spare), slot, import_wh, cap, 1.0, 1.0,
            fields[:, sto.F_CAPACITY_WH] * floor,
        )  # fmt: skip
    low = np.zeros(storages)
    low[1] = fields[1, sto.F_MIN_SOC_PCT] / 100.0 * fields[1, sto.F_CAPACITY_WH] + 180.0
    only_first = np.ones((3, 1))
    only_first[1] = 0.0
    for relative in (4e-13, 4e-12):
        case.call(
            f"an excess {relative} above what the battery delivers",
            fields, many["s_tables"], low.copy(), np.zeros(storages), np.zeros(storages),
            np.zeros(storages), many["i_fields"], many["curve_x"], many["curve_y"], only_first,
            np.full(inverters, 1e6), 0, _excess_above_delivery(many, low, relative), 0.0, 1.0, 1.0,
            np.zeros(storages),
        )  # fmt: skip

    each = Case(
        "kernel/core/shave_peak_each",
        shave_peak_each,
        f"{SWEEP * 2} random imports per problem (many, rough, uneven) from a limit up to "
        "what both held batteries and their inverters cover, each from the same nearly full "
        "state: energy divided by an efficiency and multiplied by it again is often one step "
        f"below the excess, and still the import becomes the limit itself. Seed {SEED}.",
    )
    for name in ("many", "rough", "uneven"):
        packed = _packed(name)
        problem = ks.scenario(name)
        s_fields = packed["s_fields"]
        count = s_fields.shape[0]
        batteries = len(problem.batteries)
        slot_h = problem.slot_duration_h
        limits_held = np.zeros((batteries, 1))
        cap = float(rng.uniform(500.0, 3000.0)) * slot_h
        rated = float(np.sum(s_fields[:batteries, sto.F_MAX_DISCHARGE_W])) * slot_h
        each.call(
            name,
            s_fields, packed["s_tables"], s_fields[:, sto.F_CAPACITY_WH] * 0.85,
            packed["i_fields"], packed["curve_x"], packed["curve_y"], limits_held,
            packed["i_fields"][:, inv.F_MAX_POWER_W] * slot_h, 0,
            cap + rng.uniform(0.0, 1.1, SWEEP * 2) * rated, cap, slot_h, 1.0, np.zeros(count),
        )  # fmt: skip
    return [case, each]


def _results(name: str, start_slot: int = 0) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Return empty result arrays of ``run_plan`` for a problem."""
    problem = ks.scenario(name)
    storages = len(problem.batteries) + len(problem.vehicles)
    length = problem.slots - start_slot
    return (
        np.zeros((core.N_SERIES, length)),
        np.zeros((storages, core.N_DEVICE, length)),
        np.zeros(core.N_TOTALS),
    )


def _run_plan_case(rng: np.random.Generator) -> Case:
    case = Case(
        "kernel/core/run_plan",
        run_plan,
        "Direct calls on the problems of kernelscenarios, without the electricity of thermal "
        "devices: from slot 0 with an AC export ceiling, from a later slot, with a reference "
        "state per slot, a problem without battery, a single slot; and failures by a "
        "division by zero (the results hold what was written before): a discharging "
        "efficiency of 0, a slot duration of 0; a first slot of no length does not fail.",
    )

    def call(
        label: str,
        name: str,
        plan: ks.Plan,
        start_slot: int = 0,
        soc: Optional[np.ndarray] = None,
        **options: object,
    ) -> None:
        problem = ks.scenario(name)
        arrays = _plan_arrays(problem, plan)
        state = initial_state(problem) if soc is None else soc
        case.call(
            f"{name}: {label}",
            name,
            start_slot,
            state,
            *arrays,
            *_results(name, start_slot),
            **options,
        )

    def states(name: str, start_slot: int) -> np.ndarray:
        problem = ks.scenario(name)
        capacity = np.array([s.capacity_wh for s in problem.batteries + problem.vehicles])
        return (
            rng.uniform(0.05, 1.0, (len(capacity), problem.slots - start_slot)) * capacity[:, None]
        )

    many = ks.scenario("many")
    rough = ks.scenario("rough")
    call(
        "a plan with an export ceiling of 350 Wh",
        "many",
        ks.random_plan(many, SEED),
        rated_export_limit_wh=350.0,
    )
    call("a plan from slot 9", "many", ks.random_plan(many, SEED + 1), 9, states("many", 47)[:, 0])
    call(
        "a reference state per slot",
        "many",
        ks.random_plan(many, SEED + 2),
        slot_soc_wh=states("many", 0),
    )
    call(
        "a rough plan from slot 20 with a reference state and an export ceiling",
        "rough",
        ks.random_plan(rough, SEED + 3, rough=True),
        20,
        states("rough", 35)[:, 0],
        slot_soc_wh=states("rough", 20),
        rated_export_limit_wh=120.0,
    )
    call("a plan", "rough", ks.random_plan(rough, SEED + 4))
    call("from behind the last slot", "rough", ks.random_plan(rough, SEED + 4), rough.slots)
    for name in ("pvonly", "derated", "moment"):
        call("a plan", name, ks.random_plan(ks.scenario(name), SEED + 5))
    stalled = ks.scenario("stalled")
    plan = ks.Plan.idle(stalled)
    plan.battery_discharge_limit[0, :2] = 0.0
    call("the battery discharges from slot 2 on", "stalled", plan)
    moment = ks.scenario("moment")
    constants = moment.kernel_arrays()["constants"].copy()
    constants[core.C_SLOT_H] = 0.0
    call("a slot duration of 0", "moment", ks.Plan.idle(moment), constants=constants)
    house = ks.scenario("house")
    constants = house.kernel_arrays()["constants"].copy()
    constants[core.C_FIRST_SLOT_FRACTION] = 0.0
    idle = ks.Plan.idle(house)
    call("a first slot of no length", "house", idle, constants=constants)
    call(
        "a first slot of no length, from slot 1",
        "house",
        idle,
        1,
        initial_state(house),
        constants=constants,
    )
    return case


def _run_batch_case() -> Case:
    case = Case(
        "kernel/core/run_batch",
        run_batch,
        "Direct calls on the problems of kernelscenarios, without the electricity of thermal "
        "devices: six plans each, no plan, a batch whose second plan fails by a division by "
        "zero (the totals of the first one are written), and totals of another width: the six "
        "values of a plan are written from the start of its row on, whatever the width (of "
        "seven columns the last one is kept, with three columns a plan overwrites the second "
        "half of the plan before; the rows to spare keep the values inside the array).",
    )

    def call(
        label: str, name: str, plans: list[ks.Plan], totals: Optional[np.ndarray] = None
    ) -> None:
        problem = ks.scenario(name)
        arrays = [_plan_arrays(problem, plan) for plan in plans]
        storages = len(problem.batteries)
        vehicles = len(problem.vehicles)
        rows = (storages, storages, storages, storages, vehicles)
        stacked = [
            np.ascontiguousarray(np.stack([a[position] for a in arrays]))
            if plans
            else np.zeros((0, rows[position], problem.slots))
            for position in range(5)
        ]
        cycles = max(problem.appliance_cycles, default=1)
        starts = np.full((len(plans), len(problem.appliances), cycles), -1, dtype=np.int64)
        for position, plan_arrays in enumerate(arrays):
            starts[position] = plan_arrays[5]
        case.call(
            f"{name}: {label}", name, initial_state(problem), *stacked, starts,
            np.zeros((len(plans), core.N_TOTALS)) if totals is None else totals,
        )  # fmt: skip

    for name in ("many", "rough", "pvonly"):
        problem = ks.scenario(name)
        call("six plans", name, ks.random_plans(problem, SEED + 20, 6, rough_from=4))
    call("no plan", "many", [])
    stalled = ks.scenario("stalled")
    held = ks.Plan.idle(stalled)
    held.battery_discharge_limit[:] = 0.0
    call("the second plan fails", "stalled", [held, ks.Plan.idle(stalled), held])
    many = ks.scenario("many")
    two = ks.random_plans(many, SEED + 20, 2, rough_from=4)
    call("totals of seven columns", "many", two, np.full((2, 7), -1.0))
    call("totals of three columns and four rows", "many", two, np.full((4, 3), -1.0))
    return case


def record() -> list[Case]:
    """Record the cases of ``optimization/kernel/core.py``."""
    rng = np.random.default_rng(SEED)
    return [
        *_rated_cases(rng),
        *_discharge_cases(rng),
        *_shave_cases(rng),
        _run_plan_case(rng),
        _run_batch_case(),
    ]
