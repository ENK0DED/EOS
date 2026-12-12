"""Math functions as the reference computes them.

For each function the same inputs go through the three ways EOS code reaches the math
library, because they need not give the same bits:

- ``njit``: ``math.<f>`` inside a function compiled like the kernels (``njit`` of
  ``akkudoktoreos.devices.models.jit``), called once per value. numba returns NaN or
  infinity where CPython raises.
- ``math``: ``math.<f>`` of CPython. A value for which it raises is stored as NaN, and
  ``math_error`` holds which exception it raised (see ``MATH_ERRORS``). ``math_raised``
  holds the class and the message of the exceptions that were raised, by their code.
- ``numpy``: the numpy function on the whole array.

Each call is a sweep: one result per input.
"""

import math
from typing import Any, Callable

import numpy as np

from akkudoktoreos.devices.models.jit import njit
from parity.case import Case

POINTS = 2048
SEED = 20261212

# The exceptions of CPython's ``math`` functions, by their code in ``math_error``. Code 0
# is a value for which the function returned.
MATH_ERRORS = {
    1: (ValueError, "math domain error"),
    2: (OverflowError, "math range error"),
}


@njit
def _njit_exp(x: float) -> float:
    return math.exp(x)


@njit
def _njit_log(x: float) -> float:
    return math.log(x)


@njit
def _njit_sqrt(x: float) -> float:
    return math.sqrt(x)


@njit
def _njit_sin(x: float) -> float:
    return math.sin(x)


@njit
def _njit_cos(x: float) -> float:
    return math.cos(x)


@njit
def _njit_tanh(x: float) -> float:
    return math.tanh(x)


@njit
def _njit_pow(x: float, y: float) -> float:
    return math.pow(x, y)


def _math_error(error: Exception) -> int:
    """Return the code of an exception of a ``math`` function.

    Raises:
        ValueError: If it is not one of ``MATH_ERRORS``: the cases would not say what the
            Rust code has to raise.
    """
    for code, (kind, message) in MATH_ERRORS.items():
        if type(error) is kind and str(error) == message:
            return code
    raise ValueError(f"unexpected exception of a math function: {error!r}") from error


def _three_ways(
    compiled: Callable[..., float],
    plain: Callable[..., float],
    vectorized: Callable[..., np.ndarray],
    *columns: np.ndarray,
) -> dict[str, Any]:
    """Apply one math function in the three ways to the rows of ``columns``."""
    count = columns[0].shape[0]
    by_njit = np.zeros(count)
    by_math = np.zeros(count)
    errors = np.zeros(count, dtype=np.int8)
    raised: dict[int, dict[str, str]] = {}
    for index in range(count):
        values = [float(column[index]) for column in columns]
        by_njit[index] = compiled(*values)
        try:
            by_math[index] = plain(*values)
        except (ValueError, OverflowError, ZeroDivisionError) as error:
            by_math[index] = math.nan
            code = _math_error(error)
            errors[index] = code
            raised[code] = {"type": type(error).__name__, "message": str(error)}
    with np.errstate(all="ignore"):
        by_numpy = np.asarray(vectorized(*columns), dtype=np.float64)
    return {
        "njit": by_njit,
        "math": by_math,
        "math_error": errors,
        "math_raised": {str(code): raised[code] for code in sorted(raised)},
        "numpy": by_numpy,
    }


def exp(x: np.ndarray) -> dict[str, Any]:
    """Return ``exp`` of each value, computed in the three ways."""
    return _three_ways(_njit_exp, math.exp, np.exp, x)


def log(x: np.ndarray) -> dict[str, Any]:
    """Return the natural logarithm of each value, computed in the three ways."""
    return _three_ways(_njit_log, math.log, np.log, x)


def sqrt(x: np.ndarray) -> dict[str, Any]:
    """Return the square root of each value, computed in the three ways."""
    return _three_ways(_njit_sqrt, math.sqrt, np.sqrt, x)


def sin(x: np.ndarray) -> dict[str, Any]:
    """Return the sine of each value, computed in the three ways."""
    return _three_ways(_njit_sin, math.sin, np.sin, x)


def cos(x: np.ndarray) -> dict[str, Any]:
    """Return the cosine of each value, computed in the three ways."""
    return _three_ways(_njit_cos, math.cos, np.cos, x)


def tanh(x: np.ndarray) -> dict[str, Any]:
    """Return the hyperbolic tangent of each value, computed in the three ways."""
    return _three_ways(_njit_tanh, math.tanh, np.tanh, x)


def pow(x: np.ndarray, y: np.ndarray) -> dict[str, Any]:  # noqa: A001 - named like the function
    """Return ``x`` to the power ``y`` for each pair, computed in the three ways."""
    return _three_ways(_njit_pow, math.pow, np.power, x, y)


_SPECIAL = (
    0.0,
    -0.0,
    math.inf,
    -math.inf,
    math.nan,
    1.0,
    -1.0,
    0.5,
    -0.5,
    2.0,
    10.0,
    math.e,
    math.pi,
    -math.pi,
    math.pi / 2,
    math.pi / 4,
    3 * math.pi / 2,
    2 * math.pi,
    1e22,
    5e-324,
    2.225073858507201e-308,
    2.2250738585072014e-308,
    1.7976931348623157e308,
    -1.7976931348623157e308,
    709.782712893384,
    709.7827128933841,
    -745.1332191019411,
    -745.1332191019412,
    1e-8,
    1e-16,
    1.0000000000000002,
    0.9999999999999999,
)


def _unary_points(rng: np.random.Generator) -> np.ndarray:
    """Return the inputs of the functions of one argument: special values, then random ones."""
    special = np.array(_SPECIAL)
    sign = rng.choice(np.array([-1.0, 1.0]), 512)
    parts = [
        special,
        sign * np.exp2(rng.uniform(-60.0, 60.0, 512)),
        rng.uniform(-10.0, 10.0, 512),
        rng.uniform(-750.0, 750.0, 256),
        rng.uniform(0.0, 2.0, 256),
        rng.integers(-4096, 4096, 128) / 8.0,
        rng.uniform(-1e6, 1e6, 128),
    ]
    used = sum(part.shape[0] for part in parts)
    parts.append(rng.uniform(-1.0, 1.0, POINTS - used))
    return np.concatenate(parts)


def _pow_points(rng: np.random.Generator) -> tuple[np.ndarray, np.ndarray]:
    """Return the base and exponent inputs of ``pow``."""
    grid = np.array(
        (0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 2.0, -2.0, 3.0, -3.0, 1e-300, 1e300)
        + (math.inf, -math.inf, math.nan, 0.3333333333333333)
    )
    base = [np.repeat(grid, grid.shape[0])]
    exponent = [np.tile(grid, grid.shape[0])]
    base.append(np.exp2(rng.uniform(-20.0, 20.0, 1024)))
    exponent.append(rng.uniform(-30.0, 30.0, 1024))
    base.append(-np.exp2(rng.uniform(-4.0, 4.0, 256)))
    exponent.append(rng.integers(-40, 40, 256).astype(np.float64))
    base.append(1.0 + rng.uniform(-1e-3, 1e-3, 256))
    exponent.append(rng.uniform(-1e5, 1e5, 256))
    used = sum(part.shape[0] for part in base)
    base.append(rng.integers(0, 12, POINTS - used).astype(np.float64))
    exponent.append(rng.integers(-6, 12, POINTS - used).astype(np.float64))
    return np.concatenate(base), np.concatenate(exponent)


def record() -> list[Case]:
    """Record one case per math function."""
    rng = np.random.default_rng(SEED)
    x = _unary_points(rng)
    cases = []
    for function in (exp, log, sqrt, sin, cos, tanh):
        case = Case(
            f"libm/{function.__name__}",
            function,
            f"{POINTS} inputs: special values, then random values of numpy default_rng({SEED}). "
            "math_error: 1 where CPython raises ValueError('math domain error'), 2 where it "
            "raises OverflowError('math range error'); math_raised: the class and the message "
            "of the exceptions that were raised, by that code.",
        )
        case.sweep("all points", ("x",), x)
        cases.append(case)
    base, exponent = _pow_points(rng)
    case = Case(
        "libm/pow",
        pow,
        f"{POINTS} pairs: a grid of special values, then random pairs of numpy "
        f"default_rng({SEED}). math_error: 1 where CPython raises ValueError('math domain "
        "error'), 2 where it raises OverflowError('math range error'); math_raised: the class "
        "and the message of the exceptions that were raised, by that code.",
    )
    case.sweep("all points", ("x", "y"), base, exponent)
    cases.append(case)
    return cases
