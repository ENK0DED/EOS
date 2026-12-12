"""Golden cases of ``akkudoktoreos.optimization.kernel.selfconsumption``.

- ``load_table``: the table of the reference itself. The Rust kernel compiles in a copy
  (``python -m parity.loadtable``); this case proves the copy.
- ``expected_direct_power_w``: labelled calls that hit every branch, on small tables made by
  hand (also ones that are not valid: an axis of one value, axis values twice).
- ``expected_direct_power_w_each``: the function called once per pair of random loads and
  PV powers, on the table of the reference and on a rough table.
"""

import math
from typing import Optional

import numpy as np

from akkudoktoreos.optimization.kernel import selfconsumption as sc
from parity.case import Case

SEED = 20261221

SWEEP = 400

NAN = math.nan
INF = math.inf

_AXIS = np.array([100.0, 250.0, 500.0, 1000.0])
_LEVELS = np.array([0.0, 50.0, 200.0, 800.0, 3000.0, 9000.0])
_VALUES = np.array(
    [
        [0.1, 0.4, 0.3, 0.15, 0.05, 0.0],
        [0.05, 0.25, 0.4, 0.2, 0.08, 0.02],
        [-0.1, 0.1, 0.3, 0.3, 0.2, 0.1],
        [0.0, 0.05, 0.15, 0.3, 0.3, 0.2],
    ]
)


def expected_direct_power_w_each(
    mean_load_w: np.ndarray,
    pv_power_w: np.ndarray,
    axis: Optional[np.ndarray] = None,
    levels: Optional[np.ndarray] = None,
    values: Optional[np.ndarray] = None,
) -> np.ndarray:
    """Call ``expected_direct_power_w`` for each pair of load and PV power.

    Without a table the table of the reference (``load_table()``) is used.
    """
    if axis is None or levels is None or values is None:
        axis, levels, values = sc.load_table()
    return np.array(
        [
            sc.expected_direct_power_w(float(load), float(pv), axis, levels, values)
            for load, pv in zip(mean_load_w, pv_power_w, strict=True)
        ]
    )


def _labelled_case() -> Case:
    case = Case(
        "kernel/selfconsumption/expected_direct_power_w",
        sc.expected_direct_power_w,
        "Every branch on tables made by hand: no load or no PV (0, negative, -0.0), a NaN, "
        "loads below, on, between and above the values of the axis, PV below and above all "
        "load levels, negative table values (they count as 0), a table without positive "
        "values, load levels that are not positive, and axes that are not valid: one value, "
        "a value twice (a division by zero), two values, descending values. Without levels "
        "the table is not read, whatever its shape, and the result is 0.0.",
    )
    for label, load, pv in (
        ("no load", 0.0, 500.0),
        ("negative load", -200.0, 500.0),
        ("load -0.0", -0.0, 500.0),
        ("no PV", 300.0, 0.0),
        ("negative PV", 300.0, -1.0),
        ("PV -0.0", 300.0, -0.0),
        ("load NaN", NAN, 500.0),
        ("PV NaN", 300.0, NAN),
        ("both NaN", NAN, NAN),
        ("load inf", INF, 500.0),
        ("PV inf", 300.0, INF),
        ("load below the axis", 40.0, 500.0),
        ("load at the start of the axis", 100.0, 500.0),
        ("load in the first interval", 137.5, 500.0),
        ("load on a value of the axis", 250.0, 500.0),
        ("load in an interval with a negative table value", 333.3, 500.0),
        ("load on the next value", 500.0, 120.0),
        ("load in the last interval", 800.0, 2500.0),
        ("load at the end of the axis", 1000.0, 2500.0),
        ("load above the axis", 4000.0, 2500.0),
        ("PV below every level but 0", 300.0, 20.0),
        ("PV above every level", 300.0, 50000.0),
        ("small numbers", 1e-9, 1e-12),
        ("large numbers", 1e12, 1e15),
    ):
        case.call(label, load, pv, _AXIS, _LEVELS, _VALUES)
    not_positive = np.minimum(_VALUES, 0.0) - 0.0
    case.call("no positive table value", 300.0, 500.0, _AXIS, _LEVELS, not_positive)
    case.call("a table of zeros", 300.0, 500.0, _AXIS, _LEVELS, np.zeros((4, 6)))
    case.call("levels of 0", 300.0, 500.0, _AXIS, np.zeros(6), _VALUES)
    case.call("negative levels", 300.0, 500.0, _AXIS, -_LEVELS, _VALUES)
    case.call("a table that is NaN", 300.0, 500.0, _AXIS, _LEVELS, np.full((4, 6), NAN))
    case.call("an axis of one value", 300.0, 500.0, _AXIS[:1], _LEVELS, _VALUES[:1])
    case.call("an axis of two values", 180.0, 500.0, _AXIS[:2].copy(), _LEVELS, _VALUES[:2].copy())
    twice = np.array([100.0, 300.0, 300.0, 300.0])
    case.call("an axis value twice: below it", 200.0, 500.0, twice, _LEVELS, _VALUES)
    case.call("an axis value twice: on it", 300.0, 500.0, twice, _LEVELS, _VALUES)
    case.call("an axis value twice: above it", 900.0, 500.0, twice, _LEVELS, _VALUES)
    descending = _AXIS[::-1].copy()
    case.call("a descending axis: between", 400.0, 500.0, descending, _LEVELS, _VALUES)
    case.call("a descending axis: above", 2000.0, 500.0, descending, _LEVELS, _VALUES)
    case.call("no levels", 300.0, 500.0, _AXIS, np.zeros(0), np.zeros((4, 0)))
    case.call(
        "no levels and no table", 1.0, 1.0, np.array([0.0, 1.0]), np.zeros(0), np.zeros((0, 0))
    )
    return case


def _each_case() -> Case:
    rng = np.random.default_rng(SEED)
    case = Case(
        "kernel/selfconsumption/expected_direct_power_w_each",
        expected_direct_power_w_each,
        f"{SWEEP} random pairs of load (5 W to 25 kW) and PV power (1 W to 30 kW) on the "
        "table of the reference, the loads of its axis with random PV, and "
        f"{SWEEP // 4} pairs on a rough table of 7 mean loads and 9 levels. Seed {SEED}.",
    )
    load = np.exp(rng.uniform(math.log(5.0), math.log(25000.0), SWEEP))
    pv = np.exp(rng.uniform(math.log(1.0), math.log(30000.0), SWEEP))
    case.call("the table of the reference", load, pv)
    axis, _, _ = sc.load_table()
    case.call(
        "the loads of the axis",
        axis.copy(),
        np.exp(rng.uniform(math.log(10.0), math.log(8000.0), len(axis))),
    )
    rough_axis = np.cumsum(rng.uniform(20.0, 600.0, 7))
    rough_levels = np.cumsum(rng.uniform(0.0, 900.0, 9))
    rough_values = rng.uniform(-0.05, 1.0, (7, 9))
    count = SWEEP // 4
    case.call(
        "a rough table",
        rng.uniform(0.0, 1.2, count) * rough_axis[-1],
        rng.uniform(0.0, 1.2, count) * rough_levels[-1],
        rough_axis,
        rough_levels,
        rough_values,
    )
    return case


def record() -> list[Case]:
    """Record the cases of ``optimization/kernel/selfconsumption.py``."""
    table = Case(
        "kernel/selfconsumption/load_table",
        sc.load_table,
        "The load table of the reference: mean load axis, minute load levels, probabilities.",
    )
    table.call("the table")
    return [table, _labelled_case(), _each_case()]
