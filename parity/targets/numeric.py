"""Python, numba and numpy semantics that ``eos-numeric`` reproduces.

Each function here is a thin, named wrapper of one operation as EOS code uses it, so that
a case can name its source. Operations of compiled code run inside a function compiled
like the kernels (``njit`` of ``akkudoktoreos.devices.models.jit``).
"""

import math
import warnings
from typing import Any

import numpy as np

from akkudoktoreos.devices.models.jit import njit
from parity.case import Case

SEED = 20261213


@njit
def _njit_min(a: float, b: float) -> float:
    return min(a, b)


@njit
def _njit_max(a: float, b: float) -> float:
    return max(a, b)


@njit
def _njit_true_div(a: float, b: float) -> float:
    return a / b


@njit
def _njit_floor_div(a: Any, b: Any) -> Any:
    return a // b


@njit
def _njit_mod(a: Any, b: Any) -> Any:
    return a % b


@njit
def _njit_int(x: float) -> int:
    return int(x)


@njit
def _njit_array_sum(values: np.ndarray) -> tuple[float, float]:
    return values.sum(), np.sum(values)


@njit
def _njit_array_max(values: np.ndarray) -> float:
    return values.max()


@njit
def _njit_array_min(values: np.ndarray) -> float:
    return values.min()


@njit
def _njit_argsort(values: np.ndarray) -> np.ndarray:
    return np.argsort(values, kind="mergesort")


def njit_min_max(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``min(a, b)`` and ``max(a, b)`` of each pair as compiled code computes them."""
    return {
        "min": np.array([_njit_min(float(x), float(y)) for x, y in zip(a, b, strict=True)]),
        "max": np.array([_njit_max(float(x), float(y)) for x, y in zip(a, b, strict=True)]),
    }


def python_min_max(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return the builtins ``min(a, b)`` and ``max(a, b)`` of each pair of floats."""
    return {
        "min": np.array([min(float(x), float(y)) for x, y in zip(a, b, strict=True)]),
        "max": np.array([max(float(x), float(y)) for x, y in zip(a, b, strict=True)]),
    }


def njit_true_div(a: float, b: float) -> float:
    """Return ``a / b`` of floats as compiled code computes it."""
    return _njit_true_div(a, b)


def python_true_div(a: float, b: float) -> float:
    """Return ``a / b`` of Python floats."""
    return a / b


def numpy_true_div(a: float, b: float) -> float:
    """Return ``a / b`` of numpy float64 scalars, which does not raise."""
    with np.errstate(all="ignore"):
        return float(np.float64(a) / np.float64(b))


def njit_floor_div_mod_int(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``a // b`` and ``a % b`` of each pair of ints as compiled code computes them."""
    pairs = [(int(x), int(y)) for x, y in zip(a, b, strict=True)]
    return {
        "floor_div": np.array([_njit_floor_div(x, y) for x, y in pairs], dtype=np.int64),
        "mod": np.array([_njit_mod(x, y) for x, y in pairs], dtype=np.int64),
    }


def python_floor_div_mod_int(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``a // b`` and ``a % b`` of each pair of Python ints."""
    pairs = [(int(x), int(y)) for x, y in zip(a, b, strict=True)]
    return {
        "floor_div": np.array([x // y for x, y in pairs], dtype=np.int64),
        "mod": np.array([x % y for x, y in pairs], dtype=np.int64),
    }


def njit_floor_div_mod_float(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``a // b`` and ``a % b`` of each pair of floats as compiled code computes them."""
    pairs = [(float(x), float(y)) for x, y in zip(a, b, strict=True)]
    return {
        "floor_div": np.array([_njit_floor_div(x, y) for x, y in pairs]),
        "mod": np.array([_njit_mod(x, y) for x, y in pairs]),
    }


def python_floor_div_mod_float(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``a // b`` and ``a % b`` of each pair of Python floats."""
    pairs = [(float(x), float(y)) for x, y in zip(a, b, strict=True)]
    return {
        "floor_div": np.array([x // y for x, y in pairs]),
        "mod": np.array([x % y for x, y in pairs]),
    }


def njit_int(x: np.ndarray) -> np.ndarray:
    """Return ``int(x)`` of each float as compiled code computes it."""
    return np.array([_njit_int(float(value)) for value in x], dtype=np.int64)


def python_int(x: np.ndarray) -> np.ndarray:
    """Return ``int(x)`` of each Python float. The values must fit 64 bits."""
    return np.array([int(float(value)) for value in x], dtype=np.int64)


def python_round(x: np.ndarray) -> np.ndarray:
    """Return ``round(x)`` of each Python float, an int."""
    return np.array([round(float(value)) for value in x], dtype=np.int64)


def python_round_digits(x: np.ndarray, ndigits: int) -> np.ndarray:
    """Return ``round(x, ndigits)`` of each Python float, a float."""
    return np.array([round(float(value), ndigits) for value in x])


def numpy_interp(x: np.ndarray, xp: np.ndarray, fp: np.ndarray) -> np.ndarray:
    """Return ``np.interp(x, xp, fp)``."""
    return np.asarray(np.interp(x, xp, fp))


def numpy_sum(values: np.ndarray) -> float:
    """Return ``np.sum`` of a one-dimensional array."""
    with np.errstate(invalid="ignore"):  # numpy warns about inf - inf
        return float(np.sum(values))


def numpy_mean(values: np.ndarray) -> float:
    """Return ``np.mean`` of a one-dimensional array."""
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")  # numpy warns about the mean of an empty array
        return float(np.mean(values))


def numpy_sum_axis(values: np.ndarray, axis: int) -> np.ndarray:
    """Return ``values.sum(axis=axis)`` of a two-dimensional array in C order."""
    return np.asarray(values.sum(axis=axis))


def numpy_linspace(start: float, stop: float, num: int) -> np.ndarray:
    """Return ``np.linspace(start, stop, num)``."""
    return np.linspace(start, stop, num)


def numpy_clip(x: np.ndarray, low: float, high: float) -> np.ndarray:
    """Return ``np.clip(x, low, high)`` with scalar bounds."""
    return np.asarray(np.clip(x, low, high))


def numpy_clip_scalar(x: float, low: float, high: float) -> float:
    """Return ``float(np.clip(x, low, high))`` of a scalar."""
    return float(np.clip(x, low, high))


def python_sum(values: list[float]) -> float:
    """Return ``float(sum(values))`` of Python floats."""
    return float(sum(values))


def python_sum_numpy_scalars(values: np.ndarray) -> float:
    """Return ``float(sum(values))`` of the ``np.float64`` elements of an array."""
    return float(sum(values))


def python_pow(x: np.ndarray, y: float) -> np.ndarray:
    """Return ``x ** y`` of each Python float in ``x``."""
    return np.array([value**y for value in x.tolist()])


def python_pow_scalar(x: float, y: float) -> float:
    """Return ``x ** y`` of two Python floats."""
    result: float = x**y
    return result


def numpy_pow(x: np.ndarray, y: float) -> np.ndarray:
    """Return ``x ** y`` of an array and a Python float."""
    with np.errstate(over="ignore"):
        return np.asarray(x**y)


def njit_array_sum(values: np.ndarray) -> dict[str, float]:
    """Return ``values.sum()`` and ``np.sum(values)`` as compiled code computes them."""
    method, function = _njit_array_sum(values)
    return {"method": method, "function": function}


def njit_array_max_min(values: np.ndarray) -> dict[str, float]:
    """Return ``values.max()`` and ``values.min()`` as compiled code computes them."""
    return {"max": _njit_array_max(values), "min": _njit_array_min(values)}


def numpy_max_min(values: np.ndarray) -> dict[str, float]:
    """Return ``values.max()`` and ``values.min()`` of numpy."""
    with np.errstate(invalid="ignore"):  # numpy warns about NaN on some paths
        return {"max": float(values.max()), "min": float(values.min())}


def numpy_maximum_minimum(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``np.maximum(a, b)`` and ``np.minimum(a, b)``."""
    with np.errstate(invalid="ignore"):
        return {"maximum": np.maximum(a, b), "minimum": np.minimum(a, b)}


def numpy_argsort_stable(values: np.ndarray) -> np.ndarray:
    """Return ``np.argsort(values, kind="stable")``."""
    return np.argsort(values, kind="stable")


def njit_argsort_mergesort(values: np.ndarray) -> np.ndarray:
    """Return ``np.argsort(values, kind="mergesort")`` as compiled code computes it."""
    return np.asarray(_njit_argsort(values))


_FLOATS = (
    math.nan,
    -math.inf,
    -1.5,
    -5e-324,
    -0.0,
    0.0,
    5e-324,
    1.5,
    math.inf,
)


def _pairs(values: tuple[float, ...]) -> tuple[np.ndarray, np.ndarray]:
    """Return all ordered pairs of ``values`` as two arrays."""
    array = np.array(values)
    return np.repeat(array, array.shape[0]), np.tile(array, array.shape[0])


def _min_max_cases() -> list[Case]:
    a, b = _pairs(_FLOATS)
    cases = []
    for function in (njit_min_max, python_min_max):
        case = Case(
            f"numeric/{function.__name__}",
            function,
            "All ordered pairs of NaN, infinities, signed zeros, subnormals and plain values.",
        )
        case.call("special pairs", a, b)
        cases.append(case)
    return cases


def _true_div_cases() -> list[Case]:
    cases = []
    for function in (njit_true_div, python_true_div, numpy_true_div):
        case = Case(
            f"numeric/{function.__name__}",
            function,
            "Division of floats, with zero divisors: Python floats and compiled code raise, "
            "numpy scalars return infinity or NaN.",
        )
        for label, a, b in (
            ("plain", 7.5, 2.0),
            ("zero by one", 0.0, 1.0),
            ("one by zero", 1.0, 0.0),
            ("one by negative zero", 1.0, -0.0),
            ("zero by zero", 0.0, 0.0),
            ("negative by zero", -3.0, 0.0),
            ("nan by zero", math.nan, 0.0),
            ("one by nan", 1.0, math.nan),
            ("one by infinity", 1.0, math.inf),
        ):
            case.call(label, a, b)
        cases.append(case)
    return cases


def _floor_div_cases(rng: np.random.Generator) -> list[Case]:
    small = np.array([n for n in range(-9, 10)], dtype=np.int64)
    divisors = small[small != 0]
    int_a = np.concatenate(
        [
            np.repeat(small, divisors.shape[0]),
            np.array([2**62 + 1, -(2**62) - 1, 2**63 - 1, -(2**63) + 1, 2**63 - 1, -(2**63)]),
            rng.integers(-(10**12), 10**12, 64),
        ]
    ).astype(np.int64)
    int_b = np.concatenate(
        [
            np.tile(divisors, small.shape[0]),
            np.array([3, -3, -1, 1, 2**63 - 1, 2]),
            rng.integers(1, 10**6, 64) * rng.choice(np.array([-1, 1]), 64),
        ]
    ).astype(np.int64)
    values = (7.5, -7.5, 2.0, -2.0, 0.5, -0.5, 0.3, -0.3, 1e300, -1e300, 1e-300, -1e-300)
    float_a, float_b = _pairs(values)
    extra_a = np.array([0.0, -0.0, 0.0, -0.0, math.inf, -math.inf, 5.0, -5.0, math.nan, 5.0])
    extra_b = np.array([2.0, 2.0, -2.0, -2.0, 2.0, 2.0, math.inf, math.inf, 2.0, math.nan])
    float_a = np.concatenate([float_a, extra_a, rng.uniform(-1e6, 1e6, 256)])
    float_b = np.concatenate(
        [float_b, extra_b, rng.uniform(0.001, 1000.0, 256) * rng.choice(np.array([-1.0, 1.0]), 256)]
    )
    cases = []
    for function_int in (njit_floor_div_mod_int, python_floor_div_mod_int):
        case = Case(
            f"numeric/{function_int.__name__}",
            function_int,
            f"Ints of both signs, no zero divisor; random pairs of numpy default_rng({SEED}).",
        )
        case.call("pairs", int_a, int_b)
        cases.append(case)
    for function_float in (njit_floor_div_mod_float, python_floor_div_mod_float):
        case = Case(
            f"numeric/{function_float.__name__}",
            function_float,
            "Floats of both signs with signed zeros, infinities and NaN, no zero divisor; "
            f"random pairs of numpy default_rng({SEED}).",
        )
        case.call("pairs", float_a, float_b)
        cases.append(case)
    return cases


def _int_and_round_cases(rng: np.random.Generator) -> list[Case]:
    in_range = np.concatenate(
        [
            np.array(
                (0.0, -0.0, 0.5, -0.5, 0.9999999999999999, -0.9999999999999999, 1.0, 2.7, -2.7)
                + (1.5, 2.5, 3.5, -1.5, -2.5, 4503599627370496.5, 9007199254740993.0)
                + (9.223372036854775e18, -9.223372036854775808e18, 1e-320, 123456.5, 123457.5)
            ),
            rng.uniform(-1e6, 1e6, 64),
            rng.integers(-1000, 1000, 64) + 0.5,
        ]
    )
    cases = []
    case = Case(
        "numeric/njit_int",
        njit_int,
        "int() in compiled code truncates. The last call holds values without a 64 bit int "
        "(NaN, infinities, too large): the result is what an x86-64 processor returns.",
    )
    case.call("in range", in_range)
    case.call(
        "not representable",
        np.array([math.nan, math.inf, -math.inf, 1e30, -1e30, 9.223372036854775808e18]),
    )
    cases.append(case)
    case = Case("numeric/python_int", python_int, "int() of Python floats truncates.")
    case.call("in range", in_range)
    cases.append(case)
    case = Case(
        "numeric/python_round",
        python_round,
        "round() to an int rounds halves to the even neighbour.",
    )
    case.call("in range", in_range)
    cases.append(case)
    decimals = np.concatenate(
        [
            np.array(
                (0.0, -0.0, 0.5, 1.5, 2.5, -0.5, 0.125, 0.375, 2.675, 1.005, -1e-9, 2.5e-7)
                + (1e300, 5e-324, 0.1, 0.15, 0.25, 0.35, 123456.7890125, math.inf, math.nan)
                + tuple(j / 10.0 for j in range(1, 11))
            ),
            rng.uniform(-100.0, 100.0, 128),
            rng.integers(-(10**9), 10**9, 64) / 2.0**12,
        ]
    )
    case = Case(
        "numeric/python_round_digits",
        python_round_digits,
        "round() to decimals returns the float nearest to the correctly rounded decimal. The "
        "digit counts are those the planner uses (0, 3, 6, 10).",
    )
    for ndigits in (0, 3, 6, 10):
        case.call(f"{ndigits} digits", decimals, ndigits)
    cases.append(case)
    return cases


def _interp_cases(rng: np.random.Generator) -> Case:
    case = Case(
        "numeric/numpy_interp",
        numpy_interp,
        "np.interp with increasing sample points: inside, outside, on the points, NaN and "
        f"infinities; random values of numpy default_rng({SEED}).",
    )
    for count in (1, 2, 3, 4, 5, 9, 33, 200):
        xp = np.cumsum(rng.uniform(0.01, 2.0, count)) - 3.0
        fp = rng.uniform(-50.0, 50.0, count)
        x = np.concatenate(
            [
                np.array([math.nan, math.inf, -math.inf, xp[0] - 1.0, xp[-1] + 1.0, 0.0, -0.0]),
                xp,
                np.nextafter(xp, math.inf),
                np.nextafter(xp, -math.inf),
                rng.uniform(xp[0] - 0.5, xp[-1] + 0.5, 96),
            ]
        )
        case.call(f"{count} points", x, xp, fp)
    # More sample points than values: numpy then computes each slope on demand.
    xp = np.linspace(0.0, 1.0, 21)
    fp = rng.uniform(0.8, 1.0, 21)
    case.call("few values", np.array([0.06, 0.5, 0.999]), xp, fp)
    # Repeated sample points (a step) and infinite values.
    xp = np.array([0.0, 1.0, 1.0, 2.0, 3.0])
    fp = np.array([0.0, 1.0, 5.0, 6.0, 7.0])
    case.call("repeated point", np.array([0.5, 1.0, 1.5, 0.9999999999999999, 2.0]), xp, fp)
    xp = np.array([0.0, 1.0, 2.0, 3.0])
    fp = np.array([1.0, math.inf, math.inf, 2.0])
    case.call("infinite values", np.array([0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0]), xp, fp)
    return case


def _wide(rng: np.random.Generator, shape: Any) -> np.ndarray:
    """Return random values of very different magnitude, so that the order of a sum shows."""
    return rng.standard_normal(shape) * 10.0 ** rng.integers(-8, 8, shape)


def _sum_cases(rng: np.random.Generator) -> list[Case]:
    lengths = (0, 1, 2, 7, 8, 9, 15, 16, 17, 127, 128, 129, 136, 137, 255, 256, 257, 300)
    cases = []
    case = Case(
        "numeric/numpy_sum",
        numpy_sum,
        "np.sum of one dimension adds in pairs of blocks, not from left to right. Lengths "
        f"around the block sizes; random values of numpy default_rng({SEED}).",
    )
    for length in lengths:
        case.call(f"length {length}", _wide(rng, length))
    case.call("negative zero", np.array([-0.0]))
    case.call("negative zeros", np.full(12, -0.0))
    case.call("with infinity", np.array([1.0, math.inf, 2.0, -3.0]))
    case.call("with opposite infinities", np.array([1.0, math.inf, 2.0, -math.inf]))
    cases.append(case)
    case = Case(
        "numeric/numpy_mean",
        numpy_mean,
        "np.mean is np.sum divided by the length. An empty array gives NaN.",
    )
    for length in (0, 1, 3, 24, 96, 300):
        case.call(f"length {length}", _wide(rng, length))
    cases.append(case)
    case = Case(
        "numeric/numpy_sum_axis",
        numpy_sum_axis,
        "Sums along an axis of a two-dimensional array in C order: along the rows numpy adds "
        "in pairs of blocks, across the rows from the first row down (but in pairs of blocks "
        "if the array has one column).",
    )
    for rows, columns in ((3, 4), (5, 150), (150, 5), (12, 12), (1, 140), (140, 1), (2, 0)):
        values = _wide(rng, (rows, columns))
        case.call(f"{rows}x{columns} axis 0", values, 0)
        case.call(f"{rows}x{columns} axis 1", values, 1)
    zeros = np.full((3, 2), -0.0)
    case.call("negative zeros axis 0", zeros, 0)
    case.call("negative zeros axis 1", zeros, 1)
    cases.append(case)
    return cases


def _linspace_and_clip_cases() -> list[Case]:
    cases = []
    case = Case(
        "numeric/numpy_linspace",
        numpy_linspace,
        "np.linspace: index times step plus start, the last value is the stop itself.",
    )
    for start, stop, num in (
        (0.0, 1.0, 101),
        (0.0, 1.0, 11),
        (0.0, 1.0, 2),
        (0.0, 1.0, 1),
        (0.0, 1.0, 0),
        (0.1, 0.9, 7),
        (-3.3, 7.7, 64),
        (5.0, 5.0, 4),
        (2.0, -1.0, 13),
        (1e-320, 3e-320, 5),
        (1234.5, 98765.4321, 50),
        (800.0, 12000.0, 41),
        # Here index times step plus start misses the stop: the last value must be set.
        (-9.02484578545664, 9.983522301301427, 5),
        (3.047382231759755, -5.309795966603521, 19),
    ):
        case.call(f"{start!r} to {stop!r} in {num}", start, stop, num)
    cases.append(case)
    x = np.array([-0.0, 0.0, math.nan, -1.0, 2.0, 0.5, math.inf, -math.inf, 1.0, 5e-324])
    bounds = (
        ("ordered", 0.0, 1.0),
        ("negative zero low", -0.0, 1.0),
        ("negative zero high", -1.0, -0.0),
        ("reversed", 1.0, 0.0),
        ("nan low", math.nan, 1.0),
        ("nan high", 0.0, math.nan),
        ("infinite", -math.inf, math.inf),
    )
    case = Case(
        "numeric/numpy_clip",
        numpy_clip,
        "np.clip of an array with scalar bounds, with signed zeros, NaN and reversed bounds.",
    )
    for label, low, high in bounds:
        case.call(label, x, low, high)
    cases.append(case)
    case = Case(
        "numeric/numpy_clip_scalar",
        numpy_clip_scalar,
        "np.clip of a scalar with scalar bounds.",
    )
    for label, low, high in bounds:
        for value in (-0.0, 0.0, math.nan, -1.0, 2.0, 0.5):
            case.call(f"{label}, {value!r}", value, low, high)
    cases.append(case)
    return cases


def _python_sum_and_pow_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    case = Case(
        "numeric/python_sum",
        python_sum,
        "The builtin sum() of Python floats keeps a correction term since Python 3.12 "
        "(Neumaier), so it is not the sum from left to right.",
    )
    for length in (0, 1, 2, 3, 10, 50, 200):
        case.call(f"length {length}", _wide(rng, length).tolist())
    case.call("ten times 0.1", [0.1] * 10)
    case.call("negative zero", [-0.0])
    case.call("cancellation", [1.0, 1e100, 1.0, -1e100])
    case.call("overflow in between", [1e308, 1e308, -1e308])
    case.call("with infinity", [1.0, math.inf, 2.0])
    case.call("with opposite infinities", [math.inf, 1.0, -math.inf])
    case.call("with NaN", [1.0, math.nan, 2.0])
    cases.append(case)
    case = Case(
        "numeric/python_sum_numpy_scalars",
        python_sum_numpy_scalars,
        "The builtin sum() of numpy scalars (the elements of an array) adds from left to "
        "right, without the correction of Python floats.",
    )
    for length in (0, 1, 2, 3, 10, 100, 1000):
        case.call(f"length {length}", _wide(rng, length))
    case.call("ten times 0.1", np.full(10, 0.1))
    case.call("negative zero", np.array([-0.0]))
    case.call("cancellation", np.array([1.0, 1e100, 1.0, -1e100]))
    cases.append(case)

    # pow() is right for most values. Search those where it shows: the first 48 where
    # x ** 2 is not x * x and the first 48 where x ** 0.5 is not sqrt(x).
    candidates = (np.abs(_wide(rng, 200_000)) + 1e-12).tolist()
    squares = [x for x in candidates if x**2.0 != x * x][:48]
    roots = [x for x in candidates if x**0.5 != math.sqrt(x)][:48]
    if len(squares) < 48 or len(roots) < 48:
        raise ValueError("pow() of this C library is x * x and sqrt(x): the case shows nothing")
    bases = np.array([1e-100, 0.5, 1.0, 2.0, 3.0, 10.0, 1e100, *squares, *roots, *candidates[:200]])
    exponents = (2.0, 0.5, 3.0, -1.0, 1.5, 0.0, 1.0)
    case = Case(
        "numeric/python_pow",
        python_pow,
        "** of Python floats is pow() of the C library, also for the exponents 2 and 0.5: "
        "some results differ from x * x and from sqrt(x). Positive bases.",
    )
    for exponent in exponents:
        case.call(f"exponent {exponent}", bases, exponent)
    cases.append(case)
    case = Case(
        "numeric/python_pow_raises",
        python_pow_scalar,
        "Where ** of Python floats does not return a float: it raises on overflow and for "
        "0.0 with a negative exponent. (A negative base with a fractional exponent gives a "
        "complex number, which a case cannot hold.)",
    )
    case.call("overflow", 1e150, 3.0)
    case.call("overflow of a reciprocal", 5e-324, -1.0)
    case.call("zero with a negative exponent", 0.0, -1.0)
    case.call("negative zero with a negative exponent", -0.0, -2.0)
    case.call("underflow does not raise", 1e-200, 2.0)
    case.call("infinity does not raise", math.inf, 2.0)
    cases.append(case)
    case = Case(
        "numeric/numpy_pow",
        numpy_pow,
        "** of a numpy array and a scalar is x * x for the exponent 2, sqrt(x) for 0.5 and "
        "1 / x for -1, and pow() for other exponents. Positive bases.",
    )
    for exponent in exponents:
        case.call(f"exponent {exponent}", bases, exponent)
    cases.append(case)
    return cases


def _with_ties(rng: np.random.Generator, length: int) -> np.ndarray:
    """Return values with many ties, zeros of both signs and sometimes NaN."""
    values = np.round(rng.standard_normal(length) * 1.5, 0)
    zeros = values == 0
    values[zeros] = rng.choice(np.array([0.0, -0.0]), int(zeros.sum()))
    if length and rng.integers(0, 3) == 0:
        values[rng.integers(0, length, 2)] = math.nan
    return values


def _reduction_and_order_cases(rng: np.random.Generator) -> list[Case]:
    lengths = (1, 2, 3, 4, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 129, 300, 1000)
    cases = []
    case = Case(
        "numeric/njit_array_sum",
        njit_array_sum,
        "In compiled code values.sum() and np.sum(values) add from left to right, starting "
        "at 0.0. That is not the sum of numpy outside of compiled code.",
    )
    for length in (0, *lengths):
        case.call(f"length {length}", _wide(rng, length))
    case.call("negative zero", np.array([-0.0]))
    cases.append(case)

    zeros = (
        ("zeros, positive first", np.array([0.0, -0.0])),
        ("zeros, negative first", np.array([-0.0, 0.0])),
        ("NaN first", np.array([math.nan, 1.0, 2.0])),
        ("NaN last", np.array([1.0, 2.0, math.nan])),
        ("infinities", np.array([math.inf, -math.inf, math.inf, -math.inf])),
    )
    for name, function, text in (
        (
            "numeric/njit_array_max_min",
            njit_array_max_min,
            "In compiled code values.max() and values.min() return the first of equal "
            "values (the first of two zeros of different sign) and NaN if there is one.",
        ),
        (
            "numeric/numpy_max_min",
            numpy_max_min,
            "values.max() and values.min() of numpy return the last of two zeros of "
            "different sign and NaN if there is one.",
        ),
    ):
        case = Case(name, function, text)
        for label, values in zeros:
            case.call(label, values)
        for length in lengths:
            for repeat in range(3):
                case.call(f"length {length}, sample {repeat}", _with_ties(rng, length))
        cases.append(case)

    case = Case(
        "numeric/numpy_maximum_minimum",
        numpy_maximum_minimum,
        "np.maximum and np.minimum return NaN if either value is NaN, and of two zeros of "
        "different sign the second one.",
    )
    a, b = _pairs(_FLOATS)
    case.call("special values", a, b)
    for length in (0, *lengths):
        case.call(f"length {length}", _with_ties(rng, length), _with_ties(rng, length))
    cases.append(case)

    for name, argsort, text in (
        (
            "numeric/numpy_argsort_stable",
            numpy_argsort_stable,
            'np.argsort(kind="stable") keeps the order of equal values, takes zeros of both '
            "signs as equal and puts NaN last.",
        ),
        (
            "numeric/njit_argsort_mergesort",
            njit_argsort_mergesort,
            'np.argsort(kind="mergesort") in compiled code gives the order of numpy\'s '
            "stable sort.",
        ),
    ):
        case = Case(name, argsort, text)
        case.call("empty", np.empty(0))
        for length in lengths:
            case.call(f"length {length}", _with_ties(rng, length))
            case.call(f"length {length}, negated", -_with_ties(rng, length))
        cases.append(case)
    return cases


def record() -> list[Case]:
    """Record the cases of the numeric semantics."""
    rng = np.random.default_rng(SEED)
    return [
        *_min_max_cases(),
        *_true_div_cases(),
        *_floor_div_cases(rng),
        *_int_and_round_cases(rng),
        _interp_cases(rng),
        *_sum_cases(rng),
        *_linspace_and_clip_cases(),
        *_python_sum_and_pow_cases(rng),
        *_reduction_and_order_cases(rng),
    ]
