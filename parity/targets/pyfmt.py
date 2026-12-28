"""Golden cases of the text Python writes for floats and shapes.

Messages of the reference hold numbers (``f"... got {value}."``, ``f"{heat:.1f} W"``,
``f"has shape {shape}"``). ``eos_numeric::pyfmt`` writes the same text; these cases prove it.
"""

import math

import numpy as np

from parity.case import Case

SEED = 20261225

SWEEP = 1200

NAN = math.nan
INF = math.inf

_SPECIAL = [
    0.0, -0.0, NAN, INF, -INF, 5e-324, -5e-324, 2.2250738585072014e-308, 1.7976931348623157e308,
    1.0, -1.0, 0.1, 0.5, 1.5, 2.5, 0.25, 0.35, 0.125, 0.05, -0.04, 1e-4, 1e-5, 9.999e-5, 0.00012345,
    1e15, 1e16, 9999999999999998.0, 1.2345678901234567e16, 123456789012345680.0, 1e22, 1e23,
    1.5e300, 99999.95, 123456.789, 1.0000000000000002, 2.0, 100.0, 1e2, 1e-7, 1.5e-7, 123456789.125,
]  # fmt: skip


def float_repr_each(values: np.ndarray) -> list[str]:
    """Return ``repr`` of each value as a Python float."""
    return [repr(float(value)) for value in values]


def float_fixed_each(values: np.ndarray, digits: int) -> list[str]:
    """Return each value in fixed notation with ``digits`` decimals."""
    return [f"{float(value):.{digits}f}" for value in values]


def float_general_each(values: np.ndarray) -> list[str]:
    """Return each value with six significant digits (``g``)."""
    return [f"{float(value):g}" for value in values]


def shape_text(shape: list[int]) -> str:
    """Return the text of the shape of an array with the given lengths."""
    return str(np.zeros(shape).shape)


def record() -> list[Case]:
    """Record the cases of ``eos_numeric::pyfmt``."""
    rng = np.random.default_rng(SEED)
    special = np.array(_SPECIAL)
    powers = np.array([10.0**exponent for exponent in range(-25, 26)])
    bits = rng.integers(0, 2**64, SWEEP, dtype=np.uint64).view(np.float64)
    magnitude = np.exp(rng.uniform(math.log(1e-9), math.log(1e19), SWEEP))
    signed = magnitude * rng.choice([-1.0, 1.0], SWEEP)
    whole = np.floor(np.exp(rng.uniform(0.0, math.log(1e18), SWEEP // 4)))
    short = np.round(rng.uniform(-1000.0, 1000.0, SWEEP // 4), 3)

    text = Case(
        "pyfmt/float_repr_each",
        float_repr_each,
        "repr of floats: special values, powers of ten from 1e-25 to 1e25 (the notation "
        f"changes at 1e-4 and 1e16), {SWEEP} random bit patterns, {SWEEP} random magnitudes "
        "from 1e-9 to 1e19 of both signs, numbers whose shortest text has two candidates "
        "at the same distance (Python takes the one with the even last digit), whole numbers "
        f"up to 1e18, numbers of three decimals. Seed {SEED}.",
    )
    text.call("special values", special)
    text.call("powers of ten", powers)
    text.call("powers of ten, the next float below", np.nextafter(powers, 0.0))
    text.call("random bit patterns", bits)
    text.call("random magnitudes", signed)
    # Between 2**49 and 2**52 a float holds eighths, quarters and halves: the shortest text
    # has two candidates at the same distance (x.25 is x.2 or x.3), Python takes the even one.
    eighths = rng.integers(2**52, 2**53, SWEEP // 2) / 8.0
    quarters = rng.integers(2**52, 2**53, SWEEP // 2) / 4.0
    text.call("ties of the last digit: eighths", eighths * rng.choice([-1.0, 1.0], SWEEP // 2))
    text.call("ties of the last digit: quarters", quarters)
    text.call("ties of the last digit: small", rng.integers(2**52, 2**53, SWEEP // 2) / 2.0**70)
    text.call("whole numbers", whole)
    text.call("three decimals", short)

    fixed = Case(
        "pyfmt/float_fixed_each",
        float_fixed_each,
        "Fixed notation with 0, 1, 2, 3 and 6 decimals: special values (halves of the exact "
        "value round to even, a negative value that rounds to zero keeps its sign, large "
        f"values are written out), {SWEEP // 4} random magnitudes from 1e-9 to 1e19, and "
        "ties of the last decimal that a float holds exactly (k/8, k/16).",
    )
    ties = np.concatenate([np.arange(-40, 41) / 8.0, np.arange(-40, 41) / 16.0])
    for digits in (0, 1, 2, 3, 6):
        fixed.call(f"{digits} decimals: special values", special, digits)
        fixed.call(f"{digits} decimals: random magnitudes", signed[: SWEEP // 4], digits)
        fixed.call(f"{digits} decimals: ties", ties, digits)
    fixed.call("1 decimal: three decimals", short, 1)

    general = Case(
        "pyfmt/float_general_each",
        float_general_each,
        "Six significant digits without trailing zeros: special values, powers of ten (the "
        "notation changes at 1e-4 and 1e6) and the next floats below, random magnitudes, "
        "ties of the last digit, numbers of three decimals.",
    )
    general.call("special values", special)
    general.call("powers of ten", powers)
    general.call("powers of ten, the next float below", np.nextafter(powers, 0.0))
    general.call("random magnitudes", signed[: SWEEP // 4])
    general.call("ties", np.concatenate([ties, np.arange(99990, 100011) * 10.0 + 5.0]))
    general.call("three decimals", short)

    shape = Case(
        "pyfmt/shape_text",
        shape_text,
        "The text of numpy shapes: no dimension, one (with its comma), two, three, empty.",
    )
    for lengths in ([], [3], [0], [2, 48], [0, 0], [3, 48, 1], [1, 2, 3, 4], [1234567]):
        shape.call(str(tuple(lengths)), lengths)
    return [text, fixed, general, shape]
