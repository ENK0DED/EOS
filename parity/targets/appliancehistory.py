"""Golden cases of ``akkudoktoreos.devices.appliancehistory``.

A set of masks is passed and recorded as a sorted list, a dict as the list of its items in
their order. An int beyond 64 bits (a mask of more than 63 orders, a count) is passed and
recorded as ``{"kind": "bigint", "text": ...}`` (``py_int`` and ``int_of``). A value of
``count_of_day`` is a plain value of the codec, a list (no number) or such an int.
"""

import itertools
from typing import Any, Optional

import numpy as np

from akkudoktoreos.devices import appliancehistory as ah
from parity.case import Case

SEED = 20270212
NAN = float("nan")
INF = float("inf")


def constants() -> dict[str, Any]:
    """Return the module constants of ``appliancehistory``."""
    return {
        "MAX_EXACT_CYCLES": ah.MAX_EXACT_CYCLES,
        "MAX_ORDER_SETS": ah.MAX_ORDER_SETS,
        "MAX_EXACT_APPLIANCES": ah.MAX_EXACT_APPLIANCES,
    }


# ---------------------------------------------------------------- ints


def _bigint(value: int) -> dict[str, Any]:
    return {"kind": "bigint", "text": str(value)}


def py_int(value: Any) -> Any:
    """An int as the codec holds it: itself within 64 bits, else ``_bigint``."""
    if type(value) is int and not -(2**63) <= value < 2**63:
        return _bigint(value)
    return value


def int_of(desc: Any) -> Any:
    """The int of ``py_int``; other values as they are."""
    if isinstance(desc, dict) and desc.get("kind") == "bigint":
        return int(desc["text"])
    return desc


def _masks(masks: list[Any]) -> set[int]:
    return {int_of(mask) for mask in masks}


# ---------------------------------------------------------------- wrappers


def exact_rule_applies(num_orders: Any) -> bool:
    """``exact_rule_applies(num_orders)``."""
    return ah.exact_rule_applies(int_of(num_orders))


def safe_choices(num_orders: Any, known: list[list[Any]], unknown: Any, possible: list[Any]) -> Any:
    """``safe_choices`` of the masks as sets."""
    return ah.safe_choices(
        int_of(num_orders), [_masks(masks) for masks in known], int_of(unknown), _masks(possible)
    )


def touched_orders(known: list[list[Any]], unknown: Any, possible: list[Any]) -> Any:
    """``touched_orders`` of the masks as sets."""
    return py_int(
        ah.touched_orders([_masks(masks) for masks in known], int_of(unknown), _masks(possible))
    )


def open_orders(
    num_orders: Any, left: Any, touched: Any, safe: Optional[list[bool]], choices: list[Any]
) -> dict[str, Any]:
    """``OpenOrders(...)``: ``allows`` of each choice and ``most()``."""
    orders = ah.OpenOrders(int_of(num_orders), int_of(left), touched=int_of(touched), safe=safe)
    return {
        "allows": [orders.allows(int_of(choice)) for choice in choices],
        "most": py_int(orders.most()),
    }


def open_orders_of_history(
    num_orders: int, left: int, known: list[list[int]], unknown: int, possible: list[int]
) -> dict[str, Any]:
    """The two rules of ``plan_appliance``: ``most()`` and the allowed choices of each.

    ``strict`` is the rule with ``touched_orders``, ``exact`` the one with ``safe_choices``;
    the allowed choices are those below ``1 << num_orders``.
    """
    sets = [set(masks) for masks in known]
    strict = ah.OpenOrders(
        num_orders, left, touched=ah.touched_orders(sets, unknown, set(possible))
    )
    exact = ah.OpenOrders(
        num_orders, left, safe=ah.safe_choices(num_orders, sets, unknown, set(possible))
    )
    return {
        rule: {
            "most": orders.most(),
            "allowed": [c for c in range(1 << num_orders) if orders.allows(c)],
        }
        for rule, orders in (("strict", strict), ("exact", exact))
    }


def run_ends(
    reports: list[list[float]], finished: list[float], duration: float
) -> list[list[float]]:
    """``run_ends`` of the dict of the items; the result as its items."""
    ends = ah.run_ends({start: report for start, report in reports}, finished, duration)
    return [[start, end] for start, end in ends.items()]


def count_of_day(values: list[Any], num_cycles: Any) -> Any:
    """``count_of_day`` of the decoded values; the result as a list."""
    count, reason = ah.count_of_day([int_of(value) for value in values], int_of(num_cycles))
    return [py_int(count), reason]


# ---------------------------------------------------------------- cases


def _rule_cases(rng: np.random.Generator) -> list[Case]:
    known_constants = Case("appliance/history/constants", constants, "The module constants.")
    known_constants.call("constants")
    exact = Case(
        "appliance/history/exact_rule_applies",
        exact_rule_applies,
        "exact_rule_applies around MAX_EXACT_CYCLES and MAX_ORDER_SETS; a negative count "
        "shifts by a negative amount.",
    )
    for num_orders in (0, 1, 7, 8, 9, 63, 64, 10**6, -1, -9, 2**64, -(2**64)):
        exact.call(str(num_orders), py_int(num_orders))
    safe = Case(
        "appliance/history/safe_choices",
        safe_choices,
        "safe_choices of households: no history, one reported run with the masks of its "
        "whole run, start and parts, unknown runs whose masks are any start of the day, "
        "more unknown runs than orders, masks beyond the orders, counts of unknown runs below "
        "Py_ssize_t, and every error.",
    )
    safe.call("no orders", 0, [], 0, [0])
    safe.call("one order, no run", 1, [], 0, [0])
    safe.call("one order, one known run", 1, [[1]], 0, [0])
    safe.call("one order, a run that served none", 1, [[0]], 0, [0])
    safe.call("two orders, a run of the morning", 2, [[1]], 0, [0])
    safe.call("two orders, a run of either", 2, [[1, 2, 3]], 0, [0])
    safe.call("two orders, an unknown run", 2, [], 1, [0, 1, 2])
    safe.call("two orders, two unknown runs", 2, [], 2, [1, 2])
    safe.call("two orders, more unknown runs than orders", 2, [], 5, [1, 2, 3])
    safe.call("three orders, a known and an unknown run", 3, [[1, 3]], 1, [0, 2, 4, 6])
    safe.call("three orders, masks beyond the orders", 3, [[9, 17]], 1, [8, 1])
    safe.call("three orders, a negative count of unknown runs", 3, [[1]], -2, [2])
    safe.call("four orders, crowded", 4, [[1, 3], [2, 6], [4, 12], [8]], 2, [1, 2, 4, 8, 15])
    safe.call("eight orders", 8, [[1, 3], [0xF0]], 2, [0x0F, 0xFF])
    safe.call("negative orders", -1, [], 0, [0])
    safe.call("63 orders", 63, [], 0, [0])
    safe.call("100 orders", 100, [], 0, [0])
    # 2**56 bytes and more are mapped by no x86-64 machine.
    for num_orders in (53, 60, 62):
        safe.call(f"{num_orders} orders, no memory", num_orders, [], 0, [0])
    # The shift succeeds; its int does not fit Py_ssize_t, the count of the list.
    safe.call("1048576 orders, a list beyond Py_ssize_t", 2**20, [], 0, [0])
    # The int of the shift has 307445734561825862 digits of 30 bits: no memory for it.
    safe.call("9223372036854775807 orders, no memory for the shift", 2**63 - 1, [], 0, [0])
    safe.call(
        "three orders, masks beyond 64 bits",
        3,
        [[py_int(2**64 + 1), py_int(2**70 + 6)]],
        1,
        [py_int(2**70), 2],
    )
    safe.call("two orders, unknown beyond 64 bits", 2, [], py_int(2**64), [1, 2])
    # `[x] * unknown` takes a count of Py_ssize_t: below -2**63 it raises OverflowError.
    for label, unknown in (
        ("-2**63", -(2**63)),
        ("-2**63 - 1", -(2**63) - 1),
        ("-2**200", -(2**200)),
    ):
        safe.call(f"one order, {label} unknown runs", 1, [], py_int(unknown), [0])
    # The list of 2**53 items fails first.
    safe.call("53 orders, -2**63 - 1 unknown runs", 53, [], py_int(-(2**63) - 1), [0])
    for index in range(60):
        num_orders = int(rng.integers(1, 7))
        size = 1 << num_orders
        known = [
            sorted({int(rng.integers(0, size)) for _ in range(int(rng.integers(1, 4)))})
            for _ in range(int(rng.integers(0, 4)))
        ]
        possible = sorted({int(rng.integers(0, size)) for _ in range(int(rng.integers(1, 5)))})
        unknown = int(rng.integers(0, 4))
        safe.call(f"random {index}", num_orders, known, unknown, possible)
    touched = Case(
        "appliance/history/touched_orders",
        touched_orders,
        "touched_orders: with and without unknown runs (a negative count is true too).",
    )
    touched_inputs: list[tuple[str, list[list[int]], int, list[int]]] = [
        ("nothing", [], 0, [0]),
        ("known", [[1, 3], [4]], 0, [8]),
        ("unknown", [[1]], 2, [8, 16]),
        ("negative unknown", [[1]], -1, [8]),
        ("empty sets", [[], []], 1, []),
        ("big masks", [[2**62]], 1, [2**40 + 1]),
        ("masks beyond 64 bits", [[2**64, 2**70 + 1]], 0, [2**65]),
        ("masks beyond 64 bits, unknown", [[2**64]], 1, [2**65, 2**200 + 3]),
        ("unknown beyond 64 bits", [[1]], 2**64, [2**63]),
    ]
    for label, known, unknown, possible in touched_inputs:
        touched.call(
            label,
            [[py_int(mask) for mask in masks] for masks in known],
            py_int(unknown),
            [py_int(mask) for mask in possible],
        )
    orders = Case(
        "appliance/history/open_orders",
        open_orders,
        "OpenOrders.allows and most of the strict rule (touched) and of the exact rule "
        "(safe); a choice beyond safe raises.",
    )
    orders.call("strict, nothing touched", 3, 2, 0, None, [0, 1, 3, 7])
    for label, num_orders, left, touched_mask, safe_list, choices in (
        ("strict, 70 orders", 70, 70, 2**69 + 1, None, [0, 2**69, 2**64, 2**63 + 2, 2**70 - 2]),
        ("strict, 70 orders, two left", 70, 2, 2**64, None, [2**65 + 2**66, 7, 2**64 + 1]),
        ("strict, orders -2**63", -(2**63), 1, 1, None, [0, 2]),
        ("strict, orders -2**64", -(2**64), 2**64, 2**64 - 1, None, [0]),
        ("strict, left 2**64", 2, 2**64, 0, None, [3]),
        ("exact, choice 2**63 - 1", 70, 70, 0, [True], [2**63 - 1]),
        ("exact, choice 2**63", 70, 70, 0, [True], [2**63]),
        ("exact, choice 2**65", 70, 70, 0, [True], [2**65]),
        ("exact, choice 2**63 + 1, one left", 70, 1, 0, [True], [2**63 + 1]),
    ):
        orders.call(
            label,
            py_int(num_orders),
            py_int(left),
            py_int(touched_mask),
            safe_list,
            [py_int(choice) for choice in choices],
        )
    orders.call("strict, touched", 3, 3, 5, None, [0, 1, 2, 3, 6, 7])
    orders.call("strict, nothing left", 2, 0, 0, None, [0, 1, 3])
    orders.call("strict, negative left", 2, -1, 0, None, [0, 1])
    orders.call("strict, all touched", 2, 2, 3, None, [0])
    orders.call("strict, more touched than orders", 1, 4, 6, None, [0])
    orders.call("exact", 2, 2, 0, [True, False, True, False], [0, 1, 2, 3])
    orders.call("exact, one left", 2, 1, 0, [True, True, True, True], [0, 1, 2, 3])
    orders.call("exact, none safe", 2, 2, 0, [False, False, False, False], [])
    orders.call("exact, empty safe", 0, 2, 0, [], [])
    orders.call("exact, a choice beyond safe", 2, 2, 0, [True, True, True, True], [4])
    orders.call("exact, a too big choice not left", 2, 1, 0, [True, True, True, True], [7])
    history = Case(
        "appliance/history/open_orders_of_history",
        open_orders_of_history,
        "The strict and the exact rule of plan_appliance for each history of up to three "
        "orders: every known run of one or two masks, unknown runs and their masks.",
    )
    masks_of = [[0], [1], [2], [3], [1, 2], [1, 3], [0, 4], [2, 4, 6], [1, 2, 4]]
    for num_orders in (1, 2, 3):
        size = 1 << num_orders
        fitting = [m for m in masks_of if max(m) < size]
        for pair in itertools.combinations(fitting, 2):
            for unknown in (0, 1):
                left = num_orders - 2 - unknown
                history.call(
                    f"{num_orders} orders, known {list(pair)}, unknown {unknown}",
                    num_orders,
                    left,
                    list(pair),
                    unknown,
                    [0, *range(1, size, 2)],
                )
    return [known_constants, exact, safe, touched, orders, history]


DAY = 1_718_409_600.0  # 2024-06-15 00:00 UTC


def _ends_cases(rng: np.random.Generator) -> list[Case]:
    ends = Case(
        "appliance/history/run_ends",
        run_ends,
        "run_ends of washing machines and dishwashers: runs finished by a report, by the next "
        "start, overlapping and ambiguous runs, stops reported before the next start became "
        "known, reports out of order, equal keys of either sign of zero, and NaN and "
        "infinite durations, reports and finishes.",
    )
    hour = 3600.0
    ends.call("none", [], [], 5400.0)
    ends.call("one run, finished", [[DAY + 8 * hour, DAY + 8 * hour]], [DAY + 9.5 * hour], 5400.0)
    ends.call("one run, not finished", [[DAY + 8 * hour, DAY + 8.2 * hour]], [], 5400.0)
    ends.call(
        "two runs in a row",
        [[DAY + 8 * hour, DAY + 8 * hour], [DAY + 11 * hour, DAY + 11 * hour]],
        [DAY + 9.5 * hour, DAY + 12.5 * hour],
        5400.0,
    )
    ends.call(
        "two runs, the first not finished",
        [[DAY + 8 * hour, DAY + 8 * hour], [DAY + 11 * hour, DAY + 11 * hour]],
        [DAY + 12.5 * hour],
        5400.0,
    )
    ends.call(
        "overlapping by duration",
        [[DAY + 8 * hour, DAY + 8 * hour], [DAY + 9 * hour, DAY + 9 * hour]],
        [DAY + 10.5 * hour],
        5400.0,
    )
    ends.call(
        "overlapping, no finish",
        [
            [DAY + 8 * hour, DAY + 8 * hour],
            [DAY + 9 * hour, DAY + 9 * hour],
            [DAY + 13 * hour, DAY + 13 * hour],
        ],
        [],
        5400.0,
    )
    ends.call(
        "overlapping at the end, no finish",
        [[DAY + 8 * hour, DAY + 8 * hour], [DAY + 9 * hour, DAY + 9 * hour]],
        [],
        5400.0,
    )
    ends.call(
        "stop reported before the next start became known",
        [[DAY + 8 * hour, DAY + 8 * hour], [DAY + 12 * hour, DAY + 13 * hour]],
        [DAY + 12.5 * hour],
        3600.0,
    )
    ends.call(
        "reports out of order",
        [
            [DAY + 11 * hour, DAY + 11 * hour],
            [DAY + 8 * hour, DAY + 8.5 * hour],
            [DAY + 5 * hour, DAY + 5 * hour],
        ],
        [DAY + 6 * hour, DAY + 9.5 * hour],
        5400.0,
    )
    ends.call("a finish at its start", [[DAY, DAY]], [DAY], 60.0)
    ends.call("a finish before its start", [[DAY, DAY - 10]], [DAY - 5], 60.0)
    ends.call("zeros of either sign", [[0.0, 0.0], [-0.0, 5.0], [10.0, 10.0]], [7.0, 20.0], 3.0)
    ends.call("negative zero first", [[-0.0, 1.0], [0.0, 2.0]], [3.0], 1.0)
    ends.call("nan finish", [[DAY, DAY]], [NAN, DAY + 10], 60.0)
    ends.call("nan report", [[DAY, NAN], [DAY + 100, DAY + 100]], [DAY + 50], 60.0)
    ends.call("nan duration", [[DAY, DAY], [DAY + 100, DAY + 100]], [DAY + 150], NAN)
    ends.call("nan duration, overlapping", [[DAY, DAY], [DAY + 100, DAY + 200]], [DAY + 150], NAN)
    ends.call("infinite duration", [[DAY, DAY], [DAY + 100, DAY + 100]], [DAY + 150], INF)
    ends.call("infinite duration, one run", [[DAY, DAY]], [], INF)
    ends.call("negative duration", [[DAY, DAY], [DAY + 100, DAY + 100]], [DAY + 50], -1000.0)
    ends.call("infinite start", [[INF, INF], [DAY, DAY]], [DAY + 10], 60.0)
    ends.call("negative infinite start", [[-INF, 0.0], [DAY, DAY]], [DAY + 10], 60.0)
    ends.call("equal keys, the last report counts", [[0.0, 0.0], [-0.0, 8.0]], [7.0, 20.0], 1.0)
    ends.call(
        "nan duration before a later run",
        [[DAY, DAY], [DAY + 100, DAY + 200], [DAY + 10000, DAY + 10000]],
        [DAY + 150],
        NAN,
    )
    ends.call(
        "an earlier run of the group overlaps",
        [[0.0, 2000.0], [100.0, 100.0], [1000.0, 6000.0]],
        [150.0, 5000.0, 7000.0],
        200.0,
    )
    for index in range(40):
        count = int(rng.integers(1, 7))
        starts = sorted({float(DAY + int(rng.integers(0, 48)) * 900) for _ in range(count)})
        reports = [[s, s + float(rng.choice([0.0, 30.0, 1800.0, 5400.0]))] for s in starts]
        order = rng.permutation(len(reports))
        reports = [reports[i] for i in order]
        finished = sorted(
            float(DAY + int(rng.integers(0, 52)) * 900) for _ in range(int(rng.integers(0, 4)))
        )
        duration = float(rng.choice([1800.0, 5400.0, 9000.0]))
        ends.call(f"random {index}", reports, finished, duration)
    return [ends]


def _count_cases() -> list[Case]:
    count = Case(
        "appliance/history/count_of_day",
        count_of_day,
        "count_of_day of reported values: valid counts, invalid ones replaced by the last "
        "valid one, counts above the cycles, bools, strings read with float(), NaN, "
        "infinities, negative zero, fractions, ints and cycles beyond the floats, and empty lists.",
    )
    for label, values, num_cycles in (
        ("empty", [], 2),
        ("one", [1], 2),
        ("last counts", [0, 1, 2], 3),
        ("float", [1.0], 2),
        ("negative zero", [-0.0], 2),
        ("fraction then valid", [1, 1.5], 2),
        ("all invalid", [1.5, NAN, None], 2),
        ("none", [None], 2),
        ("bool", [True], 2),
        ("bool after a valid", [1, False], 2),
        ("above", [5], 2),
        ("above after invalid", [5, "x"], 2),
        ("invalid then above", ["x", 5], 2),
        ("equal to cycles", [2], 2),
        ("negative", [1, -1], 2),
        ("infinite", [INF], 2),
        ("negative infinite", [1, -INF], 2),
        ("strings", ["2"], 3),
        ("string with spaces", [" 1.0 "], 3),
        ("string with underscores", ["1_0"], 30),
        ("string nan", ["nan"], 3),
        ("string inf", ["inf"], 3),
        ("string exponent", ["1e1"], 30),
        ("bad string", ["two"], 3),
        ("a list", [[1]], 3),
        ("huge float", [1e300], 3),
        ("huge float, huge cycles", [9.223372036854775e18], 2**63 - 1),
        ("large int", [2**62], 2**62),
        ("large int above", [2**62 + 1], 2**62),
        ("2**53 + 1", [2**53 + 1], 2**53),
        ("int beyond 64 bits", [_bigint(2**70)], 3),
        ("int beyond the floats", [_bigint(2**1100)], 3),
        ("negative int beyond the floats", [1, _bigint(-(2**1100))], 3),
        ("zero cycles", [1], 0),
        ("negative cycles", [0], -1),
        ("cycles beyond 64 bits", [5, _bigint(2**63 + 1)], _bigint(2**70)),
        ("an int beyond 64 bits within the cycles", [_bigint(2**64 + 1)], _bigint(2**70)),
        ("an int beyond 64 bits above the cycles", [_bigint(2**64 + 1)], _bigint(2**64)),
        ("a float just above the cycles beyond 2**53", [float(2**53 + 4)], 2**53 + 3),
        # The comparison with cycles that no float holds is exact, and converts nothing.
        ("cycles beyond the floats", [1], _bigint(2**1100)),
    ):
        count.call(label, values, num_cycles)
    return [count]


def record() -> list[Case]:
    """Return the cases of ``appliancehistory``."""
    rng = np.random.default_rng(SEED)
    return [*_rule_cases(rng), *_ends_cases(rng), *_count_cases()]
