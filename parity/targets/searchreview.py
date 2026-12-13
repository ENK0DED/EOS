"""Golden cases of the search on problems given whole, found by the reviews of the port.

Each call is an end-to-end search (``searchsearch.solve_given``: the problem, the objective
settings and the search settings as objects, a scripted clock) of four hourly slots where a
rule of the reference decides the plan: the refined outcomes that are twice in the pool of the
winner without a warm plan, CPython's order of NaN totals (also of 63 and 64 starts whose
totals are all NaN: one run, in the order of the starts), the target inserted among the
nodes. Two more calls search the problem
``small`` itself with a full-charge hold of 1 and of 2**63 - 1 slots.
"""

from dataclasses import replace
from typing import Any, Optional

import numpy as np

from akkudoktoreos.optimization.kernel import PlanningProblem
from akkudoktoreos.optimization.objective import FullChargeTarget, ObjectiveSettings, VehicleTarget
from akkudoktoreos.optimization.search import SearchSettings
from parity.case import Case
from parity.targets import searchscenarios as ss
from parity.targets.searchsearch import NAN, solve_given


def _hex(*values: str) -> np.ndarray:
    return np.array([float.fromhex(value) for value in values])


def _review_problem(
    base: str, battery_soc: Optional[float], vehicle: dict[str, Any], **arrays: Any
) -> PlanningProblem:
    """A problem of four hourly slots of the review: ``base`` with one vehicle of its own."""
    task = ss.problem(base)
    car = replace(
        ss.problem("many").vehicles[0],
        available=(True,) * 4,
        capacity_wh=10000.0,
        initial_soc_pct=0.0,
        charging_efficiency=1.0,
        max_charge_power_w=3600.0,
        **vehicle,
    )
    batteries = task.batteries
    if battery_soc is not None:
        batteries = (replace(batteries[0], initial_soc_pct=battery_soc),)
    return replace(task, batteries=batteries, vehicles=(car,), **arrays)


def _cases() -> list[Case]:
    """End-to-end searches the review found, each where a rule of the port decides the plan."""
    case = Case(
        "search/review/solve_given",
        solve_given,
        "DeviceSearch.solve of small problems given whole, where the order of NaN totals decides.",
    )
    targets = ObjectiveSettings(
        full_charge_targets=(FullChargeTarget(20.0, 1),),
        vehicle_targets=(VehicleTarget(35.0, 4),),
        full_charge_miss_eur_per_pct=NAN,
    )
    charge = {"charge_rates": (0.0, 1.0)}
    minimal = _review_problem(
        "small",
        0.0,
        charge,
        pv_wh=np.array([3000.0, 3423.0, 1840.0, 839.0]),
        load_wh=np.array([0.0, 1782.0, 3579.0, 1419.0]),
        import_price_per_wh=np.array([0.000038, 0.000048, 0.000371, 0.000256]),
        feed_in_tariff_per_wh=np.zeros(4),
    )
    few = SearchSettings(
        soc_nodes=3,
        dp_transitions=57,
        start_orders=("vehicles_first", "batteries_first"),
        random_starts=0,
        max_passes=1,
        secure_targets=False,
        battery_pv_switchable=(False,),
    )
    # Without a warm plan the refined outcomes are twice in the pool of the winner.
    case.call("refined twice, rounded data", minimal, targets, few, None, [], [0.0, 1.0])
    refine = _review_problem(
        "small",
        0.0,
        charge,
        pv_wh=_hex(
            "0x1.77p+11", "0x1.abdd726dc8f4ep+11", "0x1.cbf71aac5292dp+10", "0x1.a3abd0e12267fp+9"
        ),
        load_wh=_hex(
            "0x0p+0", "0x1.bd99eb080f62ap+10", "0x1.bf51b74cf7710p+11", "0x1.62c7182cffdc6p+10"
        ),
        import_price_per_wh=_hex(
            "0x1.42d90e095efdap-15",
            "0x1.96bbe42ceca16p-15",
            "0x1.8549859080a4ap-12",
            "0x1.0cde94d52d947p-12",
        ),
        feed_in_tariff_per_wh=np.zeros(4),
    )
    coarse = SearchSettings(
        discharge_levels=(0.25, 1.0),
        export_levels=(0.25,),
        pv_charge_switchable=False,
        battery_discharge_levels=((0.7, 1.0),),
        battery_export_levels=((0.75,),),
        battery_pv_switchable=(False,),
        soc_nodes=3,
        soc_nodes_max=45,
        pair_levels=3,
        pair_cells=5,
        pair_corridor=2,
        pair_moves=(),
        thermal_order="last",
        start_orders=("vehicles_first", "batteries_first"),
        vehicle_frozen_view=False,
        warm_start_keep_margin_eur=0.002,
        secure_targets=False,
        refine_factor=8,
        random_starts=0,
        random_start_noise=1.0,
        max_passes=1,
        min_improvement_eur=1e-08,
        appliance_joint_limit=8,
        dp_transitions=57,
    )
    case.call("refined twice, full mantissas", refine, targets, coarse, None, [], [0.0, 1.0])
    unique = _review_problem(
        "bare",
        None,
        {"max_soc_pct": 100.0, "charge_rates": (0.0, 0.5, 1.0)},
        pv_wh=np.zeros(4),
        load_wh=np.zeros(4),
        import_price_per_wh=_hex(
            "0x1.38863aeccfca0p-13",
            "0x1.817a8401f49c8p-12",
            "0x1.054251490737bp-11",
            "0x1.5a789aa28f1e5p-12",
        ),
        feed_in_tariff_per_wh=_hex(
            "0x1.1791b0b11f4bfp-14",
            "0x1.55c92f8b39967p-14",
            "0x1.992126a7bc5e4p-16",
            "0x1.130e6a4ad8bcep-15",
        ),
    )
    # The target inserted among three nodes once (np.unique) decides the vehicle's plan.
    case.call(
        "inserted target, three nodes",
        unique,
        ObjectiveSettings(vehicle_targets=(VehicleTarget(73.0, 3),)),
        replace(
            coarse,
            soc_nodes_max=3,
            dp_transitions=190,
            start_orders=("vehicles_first",),
            rule_starts=False,
            refine_factor=1,
            random_starts=1,
            random_start_noise=0.8,
        ),
        None,
        [],
        [0.0, 1.0],
    )
    sort = _review_problem(
        "small",
        0.0,
        charge,
        pv_wh=np.array([3000.0, 0.0, 0.0, 0.0]),
        load_wh=np.zeros(4),
        import_price_per_wh=np.array([-0.00018, -0.00015, -0.00011, -0.00013]),
        feed_in_tariff_per_wh=np.zeros(4),
    )
    # Totals [350, NaN, -0.140448, -0.19152]: CPython's sort, not a stable sort with NaN
    # equal to everything, puts the cheapest finite total first.
    case.call(
        "NaN among the starts",
        sort,
        replace(targets, full_charge_targets=(FullChargeTarget(20.0, 4),)),
        SearchSettings(
            start_orders=("vehicles_first",),
            secure_targets=False,
            random_starts=2,
            random_start_noise=2.0,
            refine_factor=1,
            max_passes=0,
        ),
        None,
        [],
        [0.0, 1.0],
    )
    # 63 and 64 starts whose totals are all NaN (the NaN price of slot 3 reaches the
    # balance): no comparison with NaN is a descent, so CPython's sort keeps the starts as
    # one run in their order; f6cfa2d refused 64 keys and more with NaN.
    nan_price = minimal.import_price_per_wh.copy()
    nan_price[3] = NAN
    for random_starts in (59, 60):
        case.call(
            f"{random_starts + 4} starts with NaN totals",
            replace(minimal, import_price_per_wh=nan_price),
            replace(targets, full_charge_miss_eur_per_pct=10.0),
            SearchSettings(
                max_passes=0,
                random_starts=random_starts,
                secure_targets=False,
                refine_factor=1,
            ),
            None,
            [],
            [0.0, 1.0],
        )
    # A hold beyond the signed 64-bit range of the compiled reach check.
    for hold in (1, 2**63 - 1):
        case.call(
            f"full-charge hold {hold}",
            ss.problem("small"),
            ObjectiveSettings(full_charge_targets=(FullChargeTarget(95.0, 6, hold),)),
            SearchSettings(max_passes=0, warm_start_compare=False),
            None,
            [],
            [0.0, 1.0],
        )
    return [case]


def record() -> list[Case]:
    """Return the cases of the review."""
    return _cases()
