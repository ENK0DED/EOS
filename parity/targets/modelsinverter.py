"""Golden cases of ``akkudoktoreos.devices.models.inverter``.

Two kinds of cases:

- One case per function with single, labelled calls that hit every branch. Their inverters
  cover each kind of parameter set the functions branch on: constant efficiencies, curves
  of different length, no battery, AC charging disabled, an AC charge limit, and curves
  that are not valid (a repeated load fraction, an efficiency of 0) to record how the
  functions fail.
- One ``*_each`` case per numeric function: the function called once per element of
  arrays of random inputs (a sweep), on curves whose values use all bits of a double. They
  show a wrong rounding (another order of operations, a fused multiply-add), which the
  smooth values of real inverters nearly always hide.
"""

import dataclasses
import math
from typing import Any, Iterable

import numpy as np

from akkudoktoreos.devices.models import inverter as inv
from akkudoktoreos.devices.models.jit import njit
from parity import codec
from parity.case import Case

SEED = 20261214

# Number of inverters with rough curves, and of random inputs per call of an ``*_each``
# function. Many curves matter more than many inputs: some terms only depend on the curve.
ROUGH = 8
SWEEP = 48

# A typical curve of a hybrid inverter: weak at low load, best around half load.
_TYPICAL = ((0.0, 0.8), (0.05, 0.9), (0.1, 0.945), (0.25, 0.965), (0.5, 0.97), (1.0, 0.96))
_CHARGE = ((0.02, 0.85), (0.1, 0.93), (0.5, 0.96), (1.0, 0.95))

INVERTERS = (
    # 0: constant efficiencies, no limits
    inv.InverterParams(max_power_w=5000.0, dc_to_ac_efficiency=0.95, ac_to_dc_efficiency=0.93),
    # 1: curves in both directions, AC charge limit that caps the total charge
    inv.InverterParams(
        max_power_w=8000.0,
        battery_index=1,
        dc_to_ac_efficiency_curve=_TYPICAL,
        ac_to_dc_efficiency_curve=_CHARGE,
        max_ac_charge_power_w=3000.0,
        ac_charge_limits_total_charge=True,
        dc_to_ac_efficiency_reference_load_fraction=0.2,
    ),
    # 2: no battery
    inv.InverterParams(max_power_w=3000.0, battery_index=None, dc_to_ac_efficiency=0.97),
    # 3: AC charging disabled, curve of two points
    inv.InverterParams(
        max_power_w=4600.0,
        ac_to_dc_efficiency=0.0,
        dc_to_ac_efficiency_curve=((0.1, 0.9), (0.9, 0.98)),
    ),
    # 4: curves of one point, no power
    inv.InverterParams(
        max_power_w=0.0,
        dc_to_ac_efficiency_curve=((0.5, 0.91),),
        ac_to_dc_efficiency_curve=((0.5, 0.89),),
        max_ac_charge_power_w=0.0,
    ),
    # 5: values a double holds exactly; slope 4 of the first piece gives a zero denominator.
    inv.InverterParams(
        max_power_w=4000.0,
        dc_to_ac_efficiency_curve=((0.0, 0.5), (0.125, 1.0), (1.0, 0.75)),
        ac_to_dc_efficiency_curve=((0.0, 0.5), (0.25, 1.0), (0.5, 1.0), (1.0, 0.5)),
        max_ac_charge_power_w=1000.0,
    ),
    # 6: falling and flat pieces down to an efficiency of 0, negative AC charge limit
    inv.InverterParams(
        max_power_w=6000.0,
        dc_to_ac_efficiency_curve=((0.0, 0.5), (0.25, 0.0), (0.5, 0.0), (1.0, 0.9)),
        ac_to_dc_efficiency_curve=((0.0, 0.5), (0.25, 0.0), (0.5, 0.0), (1.0, 0.9)),
        max_ac_charge_power_w=-100.0,
    ),
    # 7: a load fraction twice (not valid): the slope of that piece divides by zero.
    inv.InverterParams(
        max_power_w=5000.0,
        dc_to_ac_efficiency_curve=((0.0, 0.8), (0.5, 0.9), (0.5, 0.95), (1.0, 0.96)),
        ac_to_dc_efficiency_curve=((0.0, 0.8), (0.5, 0.9), (0.5, 0.95), (1.0, 0.96)),
    ),
    # 8: efficiencies of 0 at the ends of the AC to DC curve (not valid): division by zero.
    inv.InverterParams(
        max_power_w=5000.0,
        ac_to_dc_efficiency_curve=((0.0, 0.0), (0.5, 0.9), (1.0, 0.0)),
    ),
    # 9: only the required argument: every other field is its default.
    inv.InverterParams(max_power_w=100.0),
)

# The inverter that is built from its defaults.
DEFAULTS = 9


def _rough_curve(rng: np.random.Generator, points: int) -> tuple[tuple[float, float], ...]:
    """Return a curve with large steps and values that use all bits of a double."""
    fractions = np.cumsum(rng.uniform(0.03, 0.3, points))
    efficiencies = rng.uniform(0.3, 1.0, points)
    return tuple((float(x), float(y)) for x, y in zip(fractions, efficiencies, strict=True))


def _rough_inverters() -> tuple[inv.InverterParams, ...]:
    """Return the inverters of the ``*_each`` cases. They are not real inverters."""
    rng = np.random.default_rng(SEED + 1)
    return tuple(
        inv.InverterParams(
            max_power_w=float(rng.uniform(3000.0, 9000.0)),
            dc_to_ac_efficiency_curve=_rough_curve(rng, 6 - number % 3),
            ac_to_dc_efficiency_curve=_rough_curve(rng, 4 + number % 3),
            ac_to_dc_efficiency=float(rng.uniform(0.8, 1.0)),
            max_ac_charge_power_w=float(rng.uniform(1000.0, 4000.0)),
        )
        for number in range(ROUGH)
    )


def interpolate_curve_points_each(
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    inverter: int,
    kind: int,
    points: int,
    load_fraction: np.ndarray,
) -> np.ndarray:
    """Call ``inverter.interpolate_curve_points`` for each element of ``load_fraction``."""
    return np.array(
        [
            inv.interpolate_curve_points(curve_x, curve_y, inverter, kind, points, float(value))
            for value in load_fraction
        ]
    )


def dc_to_ac_efficiency_at_each(
    fields: np.ndarray,
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    inverter: int,
    ac_wh: np.ndarray,
    slot_duration_h: float,
    scale: float,
) -> np.ndarray:
    """Call ``inverter.dc_to_ac_efficiency_at`` for each element of ``ac_wh``."""
    return np.array(
        [
            inv.dc_to_ac_efficiency_at(
                fields, curve_x, curve_y, inverter, float(value), slot_duration_h, scale
            )
            for value in ac_wh
        ]
    )


def ac_charge_factor_each(
    fields: np.ndarray, max_charge_w: np.ndarray, inverter: int, factor: np.ndarray
) -> np.ndarray:
    """Call ``inverter.ac_charge_factor`` for each pair of ``max_charge_w`` and ``factor``."""
    return np.array(
        [
            inv.ac_charge_factor(fields, float(charge), inverter, float(level))
            for charge, level in zip(max_charge_w, factor, strict=True)
        ]
    )


def solve_ac_for_dc_energy_each(
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    inverter: int,
    points: int,
    dc_wh: np.ndarray,
    rated_wh: float,
    upper_ac_wh: np.ndarray,
) -> np.ndarray:
    """Call ``inverter.solve_ac_for_dc_energy`` for each pair of ``dc_wh`` and ``upper_ac_wh``."""
    return np.array(
        [
            inv.solve_ac_for_dc_energy(
                curve_x, curve_y, inverter, points, float(energy), rated_wh, float(bound)
            )
            for energy, bound in zip(dc_wh, upper_ac_wh, strict=True)
        ]
    )


def solve_ac_for_charge_dc_energy_each(
    curve_x: np.ndarray,
    curve_y: np.ndarray,
    inverter: int,
    points: int,
    dc_wh: np.ndarray,
    rated_wh: float,
) -> np.ndarray:
    """Call ``inverter.solve_ac_for_charge_dc_energy`` for each element of ``dc_wh``."""
    return np.array(
        [
            inv.solve_ac_for_charge_dc_energy(
                curve_x, curve_y, inverter, points, float(energy), rated_wh
            )
            for energy in dc_wh
        ]
    )


_SPECIAL = (math.nan, math.inf, -math.inf, 0.0, -0.0)


@njit
def _curve_of_compiled_shape(shape: Any, points: int, load_fraction: float) -> Any:
    """Return the shape of the efficiency for a curve that compiled code makes."""
    curve_x = np.ones((1, 1, 2))
    curve_x[0, 0, 0] = 0.0
    curve_y = np.empty(shape)
    # An array here, where the reference is annotated for the float of its own callers.
    value: Any = inv.interpolate_curve_points(curve_x, curve_y, 0, 0, points, load_fraction)
    return value.shape


def interpolate_curve_points_compiled(
    shape: tuple[int, ...], points: int, load_fraction: float
) -> tuple[int, ...]:
    """Return the shape of ``inv.interpolate_curve_points`` for efficiencies made in compiled code.

    Compiled code makes arrays numpy has none of: without elements and with dimensions
    whose product numpy refuses, like ``(1, 1, 1, 0, 2**60)``. The load fractions are 0 and
    1 for the one inverter and the one kind of the efficiencies.

    Args:
        shape: The shape of the efficiencies, ``np.empty(shape)`` in compiled code.
        points: As ``inv.interpolate_curve_points``.
        load_fraction: As ``inv.interpolate_curve_points``.

    Returns:
        The shape of the result.
    """
    return tuple(int(length) for length in _curve_of_compiled_shape(shape, points, load_fraction))


def ac_charge_factor_inverter(
    fields: np.ndarray, max_charge_w: float, power: int, factor: float
) -> float:
    """Return ``inv.ac_charge_factor`` for the inverter ``2**power``.

    A golden value holds ints of 64 bits with a sign, so an inverter of 2**63 is given by
    its power. The function is called for inverter 0 of fields of two dimensions first:
    that compiles it for signed ints, as every use by the reference does.

    Args:
        fields: As ``inv.ac_charge_factor``.
        max_charge_w: As ``inv.ac_charge_factor``.
        power: The inverter is ``2**power``.
        factor: As ``inv.ac_charge_factor``.

    Returns:
        What ``inv.ac_charge_factor`` returns.
    """
    inv.ac_charge_factor(np.ones((1, inv.N_FIELDS)), max_charge_w, 0, factor)
    return float(inv.ac_charge_factor(fields, max_charge_w, 2**power, factor))


def _unequal_width_curves() -> tuple[np.ndarray, np.ndarray]:
    """Return curve arrays of one inverter with three and with four columns."""
    narrow = np.tile(np.array([0.0, 0.1, 0.2]), (1, 2, 1))
    wide = np.tile(np.array([0.5, 0.75, 0.875, 1.0]), (1, 2, 1))
    return narrow, wide


def _number(value: float) -> str:
    """Return a short text of a value for a label."""
    return repr(float(value))


def _distinct(values: Iterable[float]) -> list[float]:
    """Return the values without repetitions (same bits), in their order."""
    seen: dict[str, float] = {}
    for value in values:
        seen.setdefault(codec.float_to_hex(float(value)), float(value))
    return list(seen.values())


def _pack_case() -> Case:
    case = Case(
        "models/inverter/pack_inverters",
        inv.pack_inverters,
        "No inverter, inverters alone (without curve, with curves of one point, with "
        "curves of different length) and all together (curves padded to one width). Standby "
        "powers, also those that are refused (a ValueError).",
    )
    case.call("no inverter", ())
    for index in (0, 4, 1):
        case.call(f"inverter {index}", (INVERTERS[index],))
    case.call("inverter with defaults", (INVERTERS[DEFAULTS],))
    case.call("all inverters", INVERTERS)
    for standby in (13.37, -0.0, math.nan, math.inf, -5e-324):
        unit = dataclasses.replace(INVERTERS[1], standby_power_w=standby)
        case.call(f"standby power of {standby!r} W", (INVERTERS[0], unit))
    return case


def _reference_case() -> Case:
    case = Case(
        "models/inverter/reference_dc_to_ac_efficiency",
        inv.reference_dc_to_ac_efficiency,
        "Inverters without and with curve, with slot durations of an hour, a quarter of an "
        "hour and 0, and the inverters with rough curves.",
    )
    for index in (0, 1, 3, 4):
        for hours in (1.0, 0.25, 0.0) if index == 1 else (1.0,):
            case.call(f"inverter {index}, {hours} h", INVERTERS[index], hours)
    for number, inverter in enumerate(_rough_inverters()[:3]):
        case.call(f"rough inverter {number}, 0.3 h", inverter, 0.3)
    refused = dataclasses.replace(INVERTERS[1], standby_power_w=-1.0)
    case.call("a refused standby power", refused, 1.0)
    return case


def _interpolate_case(curve_x: np.ndarray, curve_y: np.ndarray, fields: np.ndarray) -> Case:
    case = Case(
        "models/inverter/interpolate_curve_points",
        inv.interpolate_curve_points,
        "Curves of six, four and one point and one with a repeated load fraction: at the "
        "points, next to them, between them, outside and at NaN and infinities. Also with "
        "fewer points than the curve has. Then efficiencies of four and five dimensions: "
        "the result is an array, of the shape of the dimensions behind the third (also "
        "without elements); and curves of fewer dimensions, which fail the compilation "
        "(TypingError). Then load fractions of more dimensions too: a point of them is an "
        "array that the code compares, so it needs one element (else the ValueError of "
        "numpy for the truth value of an array), and the function compiles if the "
        "efficiencies have at least as many dimensions as the load fractions.",
    )
    for index, kind, name, neighbours in (
        (1, inv.DC_TO_AC, "dc to ac", True),
        (1, inv.AC_TO_DC, "ac to dc", False),
        (4, inv.DC_TO_AC, "dc to ac", False),
        (7, inv.AC_TO_DC, "ac to dc", True),
    ):
        points = int(fields[index, inv.F_DC_TO_AC_POINTS + kind])
        xs = curve_x[index, kind, :points]
        parts = [np.array(_SPECIAL), xs, np.array([-0.5, 1.5, 0.07, 0.3, 0.77])]
        if neighbours:
            parts += [np.nextafter(xs, math.inf), np.nextafter(xs, -math.inf)]
        for fraction in _distinct(np.concatenate(parts)):
            case.call(
                f"inverter {index} {name} at {_number(fraction)}",
                curve_x,
                curve_y,
                index,
                kind,
                points,
                fraction,
            )
    for points in (1, 3):
        for fraction in (0.07, 0.6):
            case.call(
                f"inverter 1 dc to ac, first {points} points at {fraction}",
                curve_x,
                curve_y,
                1,
                inv.DC_TO_AC,
                points,
                fraction,
            )
    # A curve of more than three dimensions: numba compiles the function for it, a point of
    # the curve is then an array, and so is the result. (With a curve of another number of
    # dimensions for the load fractions the compilation fails.)
    xs = np.array([[[0.0, 0.5, 1.0]]])
    ys = np.array([0.8, 0.9, 0.95]).reshape(1, 1, 3)
    for tail in ((2,), (1,), (0,), (2, 2)):
        count = int(np.prod(tail))
        wide = np.ascontiguousarray(
            ys.reshape(1, 1, 3, *([1] * len(tail))) * np.arange(1.0, 1.0 + count).reshape(tail)
        )
        for fraction in (0.25, 0.5, -1.0, 2.0, math.nan):
            case.call(
                f"efficiencies of shape {(1, 1, 3, *tail)} at {_number(fraction)}",
                xs, wide, 0, inv.DC_TO_AC, 3, fraction,
            )  # fmt: skip
    pair = np.ascontiguousarray(ys.reshape(1, 1, 3, 1) * np.array([1.0, 2.0]))
    case.call("efficiencies of shape (1, 1, 3, 2), no points", xs, pair, 0, inv.DC_TO_AC, 0, 0.25)
    case.call("efficiencies of shape (1, 1, 3, 2), one point", xs, pair, 0, inv.DC_TO_AC, 1, 0.25)
    case.call(
        "efficiencies of shape (1, 1, 3, 2), load fractions of two dimensions",
        np.array([[0.0, 0.5, 1.0]]), pair, 0, inv.DC_TO_AC, 3, 0.25,
    )  # fmt: skip
    case.call(
        "efficiencies of two dimensions",
        xs, np.array([[0.8, 0.9, 0.95]]), 0, inv.DC_TO_AC, 3, 0.25,
    )  # fmt: skip
    # Spacings that are no powers of two: the weight is a division, and a product with the
    # reciprocal rounds the last bit of this result the other way.
    case.call(
        "efficiencies of shape (1, 1, 2, 1), points that are no binary fractions",
        np.array([[[0.6260443771679668, 0.7417844539227896]]]),
        np.array([[[[0.11414827718611564], [0.9315355025145797]]]]),
        0, inv.DC_TO_AC, 2, 0.7115424912580741,
    )  # fmt: skip
    # Load fractions of more than three dimensions as well. numba compiles the function if
    # the type of every return is the same array: the efficiencies need at least as many
    # dimensions as the load fractions.
    line = np.array([0.0, 1.0])
    for x_rank, y_rank in ((4, 4), (4, 5), (5, 5), (4, 6), (4, 3), (5, 4), (6, 5)):
        for fraction in (0.5, -1.0, 2.0):
            case.call(
                f"load fractions of {x_rank} and efficiencies of {y_rank} dimensions "
                f"at {_number(fraction)}",
                line.reshape((1, 1, 2) + (1,) * (x_rank - 3)).copy(),
                line.reshape((1, 1, 2) + (1,) * (y_rank - 3)).copy(),
                0, inv.DC_TO_AC, 2, fraction,
            )  # fmt: skip
    # A point of the load fractions with one element, several and none, against
    # efficiencies of several shapes.
    quarters = np.array([0.25, 0.75])
    for x_tail in ((1,), (2,), (0,), (1, 1), (1, 2), (0, 1)):
        for y_tail in ((2,), (2, 2), (0, 2), (3, 1, 2)):
            if len(y_tail) < len(x_tail):
                continue
            wide_x = np.ascontiguousarray(
                np.broadcast_to(
                    quarters.reshape((1, 1, 2) + (1,) * len(x_tail)), (1, 1, 2, *x_tail)
                )
            )
            count = int(np.prod(y_tail))
            wide_y = np.arange(2.0 * count).reshape((1, 1, 2, *y_tail)) / 7.0 + 0.1
            for fraction in (0.6, 0.1, 0.9):
                case.call(
                    f"load fractions of shape {(1, 1, 2, *x_tail)} and efficiencies of shape "
                    f"{(1, 1, 2, *y_tail)} at {fraction}",
                    wide_x, wide_y, 0, inv.DC_TO_AC, 2, fraction,
                )  # fmt: skip
    return case


def _interpolate_compiled_case() -> Case:
    case = Case(
        "models/inverter/interpolate_curve_points_compiled",
        interpolate_curve_points_compiled,
        "Efficiencies that compiled code makes and numpy cannot: without elements, with "
        "dimensions whose bytes numpy refuses. Where the function returns a point of the "
        "curve, the result has the shape of that point. Where it interpolates, numba makes "
        "a new array and checks the product of its dimensions in their order: (2**62, 4, "
        "0) is too big, (0, 2**62, 4) is not.",
    )
    for shape in (
        (1, 1, 1, 0, 2),
        (1, 1, 1, 0, 2**60),
        (1, 1, 2, 0, 2**60),
        (1, 1, 2, 2**60, 0),
        (0, 1, 1, 2**62, 4, 0),
        (1, 1, 2, 0, 2**62, 4),
    ):
        for points, fraction, what in (
            (1, 0.5, "one point"),
            (2, 0.5, "between the points"),
            (2, -1.0, "below the first point"),
            (2, 2.0, "above the last point"),
        ):
            case.call(f"shape {shape}, {what}", shape, points, fraction)
    return case


def _efficiency_at_case(fields: np.ndarray, curve_x: np.ndarray, curve_y: np.ndarray) -> Case:
    case = Case(
        "models/inverter/dc_to_ac_efficiency_at",
        inv.dc_to_ac_efficiency_at,
        "Without curve, and with a curve for slot energies from 0 to above the limit, slot "
        "durations and scales including 0, and an inverter without power. Then numbers of "
        "points that are no count: a negative one reads the first point only, and NaN, an "
        "infinity or 1e300 (-2**63 as an int of compiled code) walk the whole curve.",
    )
    for index, inverter in enumerate(INVERTERS[:5]):
        limit_wh = inverter.max_power_w
        energies = [0.0, 100.0, -50.0, -0.0, 0.06 * limit_wh, 0.25 * limit_wh, limit_wh]
        energies += [2.0 * limit_wh, math.nan, math.inf]
        if fields[index, inv.F_DC_TO_AC_POINTS] == 0.0:
            energies = energies[:2]  # without curve the energy does not count
        for hours, scale in ((1.0, 1.0), (0.25, 0.5), (0.25, 0.0), (0.0, 1.0)):
            full = index == 1 and scale * hours > 0.0
            for energy in _distinct(energies if full else energies[:2]):
                case.call(
                    f"inverter {index}, {_number(energy)} Wh, {hours} h, scale {scale}",
                    fields,
                    curve_x,
                    curve_y,
                    index,
                    energy,
                    hours,
                    scale,
                )
    # A number of points that is no count. The reference takes int() of the field and runs
    # range(1, points). A negative number above -2**63 gives no position. What has no 64
    # bit int (NaN, infinities, 1e300) is -2**63 in compiled code, and so is the float
    # -2**63 itself: range(1, -2**63) has 2**63 - 1 positions, so the loop walks along the
    # curve until the load fraction is not above a point (load_fraction <= fraction), far
    # before its end. (Above the last point it would leave the arrays: not recorded.)
    small = np.zeros((1, fields.shape[1]))
    small[0, inv.F_MAX_POWER_W] = 1.0
    small[0, inv.F_DC_TO_AC_EFFICIENCY] = 0.5
    xs = np.array([[[0.0, 0.5, 1.0], [0.0, 0.25, 1.0]]])
    ys = np.array([[[0.8, 0.9, 0.95], [0.7, 0.75, 0.85]]])
    for points in (-1.0, -5.0, math.nan, math.inf, -math.inf, 1e300, -(2.0**63)):
        changed = small.copy()
        changed[0, inv.F_DC_TO_AC_POINTS] = points
        for energy in (-1.0, 0.25, 0.75, 1.0):
            case.call(
                f"{_number(points)} points, {energy} Wh", changed, xs, ys, 0, energy, 1.0, 1.0
            )
    return case


def _charge_factor_case(fields: np.ndarray) -> Case:
    case = Case(
        "models/inverter/ac_charge_factor",
        inv.ac_charge_factor,
        "Charge levels and battery charge powers that hit every branch: no level, no "
        "battery, no AC charging, no limit, a limit above and below the level, a limit of 0 "
        "and a negative one.",
    )
    for index, inverter in enumerate(INVERTERS[:7]):
        if index == 5:
            continue  # like inverter 1
        # Without battery or AC charging the result is 0 whatever the other values are.
        early = inverter.battery_index is None or inverter.ac_to_dc_efficiency <= 0.0
        for max_charge_w in (2000.0,) if early else (0.0, -5.0, 2000.0, 5000.0, math.nan):
            for factor in (-0.5, 0.0, -0.0, 5e-324, 0.3, 1.0, math.nan):
                case.call(
                    f"inverter {index}, {_number(max_charge_w)} W, level {_number(factor)}",
                    fields,
                    max_charge_w,
                    index,
                    factor,
                )
    return case


def _charge_factor_inverter_case(fields: np.ndarray) -> Case:
    case = Case(
        "models/inverter/ac_charge_factor_inverter",
        ac_charge_factor_inverter,
        "An inverter of 2**63, which no signed int holds: OverflowError for fields of two "
        "dimensions. With fields of three or of one dimension numba cannot compile the "
        "function (TypingError), and that comes first.",
    )
    case.call("fields of two dimensions, inverter 2**63", fields, 2000.0, 63, 0.5)
    case.call("fields of three dimensions, inverter 2**63", np.ones((1, 1, 1)), 1.0, 63, 1.0)
    case.call("fields of one dimension, inverter 2**63", np.ones(1), 1.0, 63, 1.0)
    case.call("fields of three dimensions, inverter 1", np.ones((1, 1, 1)), 1.0, 0, 1.0)
    return case


def _solve_discharge_case(
    rng: np.random.Generator, fields: np.ndarray, curve_x: np.ndarray, curve_y: np.ndarray
) -> Case:
    case = Case(
        "models/inverter/solve_ac_for_dc_energy",
        inv.solve_ac_for_dc_energy,
        "DC energies, rated energies and bounds that hit every branch: nothing to convert, "
        "a solution on a clamped end and on each piece, a zero denominator, a bound below "
        "every solution (iteration), NaN, and a repeated load fraction (division by zero); "
        f"random values of numpy default_rng({SEED}).",
    )
    for index in (1, 3, 4, 5, 6, 7):
        points = int(fields[index, inv.F_DC_TO_AC_POINTS])
        rated = max(INVERTERS[index].max_power_w, 1000.0) * 0.25
        grid = [
            (0.0, rated, rated),
            (rated / 4.0, rated, rated),
            (rated / 4.0, rated, math.inf),
            (0.3 * rated, rated, rated),
            (5.0 * rated, rated, rated),
            (0.5 * rated, rated, 0.1 * rated),
        ]
        if index in (1, 5, 6):
            grid += [
                (-1.0, rated, rated),
                (100.0, 0.0, rated),
                (100.0, rated, 0.0),
                (100.0, -rated, rated),
                (1e-9, rated, rated),
                (5e-324, rated, rated),
                (0.01 * rated, rated, rated),
                (rated, rated, rated),
                (1.2 * rated, rated, rated),
                (0.5 * rated, rated, 1e-12),
                (math.nan, rated, rated),
                (0.5 * rated, math.nan, rated),
                (0.5 * rated, rated, math.nan),
                (math.inf, rated, rated),
                (0.5 * rated, math.inf, rated),
            ]
            for _ in range(8):
                dc_wh = float(rng.uniform(0.0, 1.5 * rated))
                bound = float(rng.choice(np.array([0.2, 0.6, 1.0, 2.0])) * rated)
                grid.append((dc_wh, rated, bound))
        for dc_wh, rated_wh, upper_ac_wh in grid:
            case.call(
                f"inverter {index}, dc {_number(dc_wh)}, rated {_number(rated_wh)}, "
                f"bound {_number(upper_ac_wh)}",
                curve_x,
                curve_y,
                index,
                points,
                dc_wh,
                rated_wh,
                upper_ac_wh,
            )
    # Without curve there are no points: the last point is then index -1, the last column.
    case.call(
        "inverter 9 without curve, no points", curve_x, curve_y, DEFAULTS, 0, 10.0, 100.0, 100.0
    )
    case.call(
        "inverter 9 without curve, no points, no bound",
        curve_x,
        curve_y,
        DEFAULTS,
        0,
        10.0,
        100.0,
        math.inf,
    )
    case.call("inverter 1, no points", curve_x, curve_y, 1, 0, 500.0, 2000.0, 2000.0)
    # Arrays of different width: index -1 is the last column of each array, not one column
    # for both (2 of 3 columns in curve_x, 3 of 4 in curve_y).
    narrow_x, wide_y = _unequal_width_curves()
    case.call("no points, curve_y wider than curve_x", narrow_x, wide_y, 0, 0, 7.0, 10.0, 10.0)
    case.call("no points, curve_x wider than curve_y", wide_y, narrow_x, 0, 0, 7.0, 10.0, 10.0)
    # A load above the last column: it counts as the last point where a curve fills the
    # whole width of the arrays, and is (0, 0) where a curve is shorter.
    for inverter in (1, 5, 6):
        case.call(
            f"inverter {inverter}, no points, load above the last column",
            curve_x,
            curve_y,
            inverter,
            0,
            5000.0,
            2000.0,
            math.inf,
        )
    return case


def _solve_charge_case(
    rng: np.random.Generator, fields: np.ndarray, curve_x: np.ndarray, curve_y: np.ndarray
) -> Case:
    case = Case(
        "models/inverter/solve_ac_for_charge_dc_energy",
        inv.solve_ac_for_charge_dc_energy,
        "DC energies and rated energies that hit every branch: nothing to convert, no rated "
        "energy, a solution on a clamped end, on a flat piece and on a sloped piece, a "
        "negative discriminant, NaN (iteration), and efficiencies of 0 or a "
        f"repeated load fraction (division by zero); random values of numpy "
        f"default_rng({SEED}).",
    )
    for index in (1, 4, 5, 6, 7, 8):
        points = int(fields[index, inv.F_AC_TO_DC_POINTS])
        rated = max(INVERTERS[index].max_power_w, 1000.0) * 0.25
        grid = [
            (0.0, rated),
            (100.0, 0.0),
            (0.01 * rated, rated),
            (0.3 * rated, rated),
            (0.6 * rated, rated),
            (10.0 * rated, rated),
        ]
        if index in (1, 5, 6):
            grid += [
                (-1.0, rated),
                (100.0, -rated),
                (1e-9, rated),
                (5e-324, rated),
                (0.1 * rated, rated),
                (rated, rated),
                (1.5 * rated, rated),
                (math.nan, rated),
                (0.5 * rated, math.nan),
                (math.inf, rated),
                (0.5 * rated, math.inf),
            ]
            grid += [(float(rng.uniform(0.0, 1.3 * rated)), rated) for _ in range(8)]
        for dc_wh, rated_wh in grid:
            case.call(
                f"inverter {index}, dc {_number(dc_wh)}, rated {_number(rated_wh)}",
                curve_x,
                curve_y,
                index,
                points,
                dc_wh,
                rated_wh,
            )
    # Without curve there are no points: the efficiency of the last column is 0.
    case.call("inverter 9 without curve, no points", curve_x, curve_y, DEFAULTS, 0, 10.0, 100.0)
    case.call("inverter 1, no points", curve_x, curve_y, 1, 0, 500.0, 2000.0)
    # Arrays of different width: index -1 is the last column of each array.
    narrow_x, wide_y = _unequal_width_curves()
    case.call("no points, curve_y wider than curve_x", narrow_x, wide_y, 0, 0, 7.0, 10.0)
    case.call("no points, curve_x wider than curve_y", wide_y, narrow_x, 0, 0, 7.0, 10.0)
    case.call("no points, no rated energy, curve_y wider", narrow_x, wide_y, 0, 0, 7.0, 0.0)
    return case


def _each_cases(rng: np.random.Generator) -> list[Case]:
    """Return the cases with random inputs on the rough curves."""
    inverters = _rough_inverters()
    fields, curve_x, curve_y = inv.pack_inverters(inverters)
    note = (
        f"{SWEEP} random inputs per call, of numpy default_rng({SEED}), on {ROUGH} curves "
        "that are not real: large steps and values that use all bits of a double."
    )
    interpolate = Case(
        "models/inverter/interpolate_curve_points_each", interpolate_curve_points_each, note
    )
    efficiency = Case(
        "models/inverter/dc_to_ac_efficiency_at_each", dc_to_ac_efficiency_at_each, note
    )
    factor = Case("models/inverter/ac_charge_factor_each", ac_charge_factor_each, note)
    discharge = Case(
        "models/inverter/solve_ac_for_dc_energy_each", solve_ac_for_dc_energy_each, note
    )
    charge = Case(
        "models/inverter/solve_ac_for_charge_dc_energy_each",
        solve_ac_for_charge_dc_energy_each,
        note,
    )
    for index, inverter in enumerate(inverters):
        rated = inverter.max_power_w * 0.25
        for kind, name in ((inv.DC_TO_AC, "dc to ac"), (inv.AC_TO_DC, "ac to dc")):
            points = int(fields[index, inv.F_DC_TO_AC_POINTS + kind])
            last = float(curve_x[index, kind, points - 1])
            interpolate.sweep(
                f"rough inverter {index} {name}",
                ("load_fraction",),
                curve_x,
                curve_y,
                index,
                kind,
                points,
                rng.uniform(0.0, 1.05 * last, SWEEP),
            )
        # The slot limit is one product per call: several durations and scales per inverter.
        for part in range(4):
            efficiency.sweep(
                f"rough inverter {index}, part {part}",
                ("ac_wh",),
                fields,
                curve_x,
                curve_y,
                index,
                rng.uniform(0.0, 0.5 * rated, SWEEP // 4),
                float(rng.uniform(0.2, 1.0)),
                float(rng.uniform(0.3, 1.0)),
            )
        factor.sweep(
            f"rough inverter {index}",
            ("max_charge_w", "factor"),
            fields,
            rng.uniform(500.0, 12000.0, SWEEP),
            index,
            rng.uniform(0.0, 1.0, SWEEP),
        )
        points = int(fields[index, inv.F_DC_TO_AC_POINTS])
        discharge.sweep(
            f"rough inverter {index}",
            ("dc_wh", "upper_ac_wh"),
            curve_x,
            curve_y,
            index,
            points,
            rng.uniform(0.0, 1.5 * rated, SWEEP),
            rated,
            rng.choice(np.array([0.3, 1.0, 2.0]), SWEEP) * rated,
        )
        points = int(fields[index, inv.F_AC_TO_DC_POINTS])
        charge.sweep(
            f"rough inverter {index}",
            ("dc_wh",),
            curve_x,
            curve_y,
            index,
            points,
            rng.uniform(0.0, 1.3 * rated, SWEEP),
            rated,
        )
    return [interpolate, efficiency, factor, discharge, charge]


def record() -> list[Case]:
    """Record the cases of the inverter model."""
    rng = np.random.default_rng(SEED)
    fields, curve_x, curve_y = inv.pack_inverters(INVERTERS)
    return [
        _pack_case(),
        _reference_case(),
        _interpolate_case(curve_x, curve_y, fields),
        _interpolate_compiled_case(),
        _efficiency_at_case(fields, curve_x, curve_y),
        _charge_factor_case(fields),
        _charge_factor_inverter_case(fields),
        _solve_discharge_case(rng, fields, curve_x, curve_y),
        _solve_charge_case(rng, fields, curve_x, curve_y),
        *_each_cases(rng),
    ]
