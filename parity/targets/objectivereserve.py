"""Golden cases of ``akkudoktoreos.optimization.reserve`` without dates, and the constants.

``reserve_targets`` and ``ReserveTargets``. The functions of the module that need dates and
time windows (``default_reserve_time_windows``, ``reserve_window_mask``,
``reserve_window_percent``) are not recorded: they wait for the port of the time types.
"""

from typing import Any

import numpy as np

from akkudoktoreos.optimization import fullcharge as fc
from akkudoktoreos.optimization import reserve as rs
from parity.case import Case

SEED = 20270103
NAN = float("nan")
INF = float("inf")


def constants() -> dict[str, Any]:
    """Return the module constants of ``reserve`` and ``fullcharge`` the port has."""
    return {
        "DEFAULT_RESERVE_WINDOW_START": rs.DEFAULT_RESERVE_WINDOW_START,
        "DEFAULT_RESERVE_WINDOW_DURATION": rs.DEFAULT_RESERVE_WINDOW_DURATION,
        "FULL_CHARGE_MIN_LEAD_HOURS": fc.FULL_CHARGE_MIN_LEAD_HOURS,
    }


def record() -> list[Case]:
    """Record the cases of the reserve."""
    rng = np.random.default_rng(SEED)
    known = Case(
        "objective/reserve/constants",
        constants,
        "The default reserve window and the minimum lead of a full charge.",
    )
    known.call("constants")
    targets = Case(
        "objective/reserve/ReserveTargets",
        rs.ReserveTargets,
        "ReserveTargets from its fields (it has no defaults).",
    )
    targets.call("fields", (10.0, 0.0), (0.0, 10.0, 0.0), 1)
    case = Case(
        "objective/reserve/reserve_targets",
        rs.reserve_targets,
        "reserve_targets: one reserve for all slots and one per slot, too few values, no "
        "slot, a start outside and inside a window, above and below the reserve, prices "
        "that pay or do not pay the refill, NaN and infinite prices, too few prices, "
        "efficiencies outside (0, 1], windows at the start and end of the run, an int and a "
        "bool as reserve, random runs.",
    )
    window = [False, True, True, True, False, False, True, True]
    case.call("no slot", 20.0, [], 50.0)
    case.call("outside a window", 20.0, window, 10.0)
    case.call("inside, above", 20.0, [True, *window], 30.0)
    case.call("inside, below, no prices", 20.0, [True, *window], 10.0)
    case.call("inside, negative start", 20.0, [True, True, False], -5.0)
    prices = [0.30, 0.20, 0.25, 0.10, 0.40, 0.35, 0.30, 0.20, 0.25]
    case.call("inside, below, prices", 20.0, [True] * 4 + window[4:], 10.0, prices, 0.9)
    case.call(
        "inside, below, prices, efficiency 0", 20.0, [True] * 4 + window[4:], 10.0, prices, 0.0
    )
    case.call(
        "inside, below, prices, efficiency 1.5", 20.0, [True] * 4 + window[4:], 10.0, prices, 1.5
    )
    case.call(
        "inside, below, prices, efficiency NaN", 20.0, [True] * 4 + window[4:], 10.0, prices, NAN
    )
    case.call("inside, below, too few prices", 20.0, [True] * 4 + window[4:], 10.0, prices[:3])
    case.call(
        "inside, below, NaN and infinite prices",
        20.0,
        [True] * 5,
        10.0,
        [NAN, 0.1, INF, 0.3, -INF],
        0.8,
    )
    case.call("all slots inside", 20.0, [True] * 4, 10.0, [0.3, 0.1, 0.2, 0.4], 0.95)
    # A refill must be strictly cheaper than the later slot it would serve.
    case.call("inside, below, equal prices", 20.0, [True, True], 10.0, [0.2, 0.2], 1.0)
    per_slot = [10.0, 20.0, 30.0, 15.0, 25.0, 35.0, 5.0, 45.0, 50.0]
    case.call("per slot", per_slot, window, 50.0)
    case.call("per slot, below", per_slot, [True, *window], 12.0, prices, 0.9)
    case.call("per slot, too few", per_slot[:3], window, 50.0)
    case.call("an int", 20, window, 10.0)
    case.call("a bool", True, [True, True], 0.5)
    case.call("a NaN reserve", NAN, [True, False, True], 10.0)
    case.call("zeros of both signs", [-0.0, 0.0, -0.0], [True, True, True], 0.0, [0.1, 0.2, 0.1])
    for index in range(10):
        slots = int(rng.integers(1, 30))
        inside = [bool(v) for v in rng.random(slots) < 0.6]
        reserve = [float(v) for v in rng.uniform(0.0, 60.0, slots + int(rng.integers(0, 3)))]
        case.call(
            f"random {index}",
            reserve if index % 2 else float(rng.uniform(0.0, 60.0)),
            inside,
            float(rng.uniform(-5.0, 70.0)),
            [float(v) for v in rng.uniform(0.05, 0.5, slots)],
            float(rng.uniform(0.7, 1.0)),
        )
    return [known, targets, case]
