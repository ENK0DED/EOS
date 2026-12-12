"""Python, numba and numpy semantics that ``eos-numeric`` reproduces.

Each function here is a thin, named wrapper of one operation as EOS code uses it, so that
a case can name its source. Operations of compiled code run inside a function compiled
like the kernels (``njit`` of ``akkudoktoreos.devices.models.jit``).

A function that applies a scalar operation to each element of its arrays is recorded as a
sweep (``Case.sweep``): one result per element.
"""

import math
import operator
import warnings
from typing import Any, Optional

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


@njit
def _njit_floor(x: float) -> int:
    return math.floor(x)


@njit
def _njit_ceil(x: float) -> int:
    return math.ceil(x)


@njit
def _njit_round(x: float) -> int:
    return round(x)


@njit
def _njit_round_digits(x: float, ndigits: int) -> float:
    return round(x, ndigits)


@njit
def _njit_pow_int(x: float, n: int) -> float:
    return x**n


@njit
def _njit_pow_literals(x: float) -> tuple[float, float, float, float]:
    return x**2, x**3, x**-1, x**2.0


@njit
def _njit_reciprocal(x: float) -> float:
    return x**-1


@njit
def _njit_pow_float_literals(x: float) -> tuple[float, float, float, float, float, float, float]:
    return x**2.0, x**0.5, x**-1.0, x**3.0, x**1.5, x**-0.5, x**1.0


@njit
def _njit_pow_float(x: float, y: float) -> float:
    return x**y


@njit
def _njit_clip(x: np.ndarray, low: float, high: float) -> np.ndarray:
    return np.clip(x, low, high)


@njit
def _njit_searchsorted(a: np.ndarray, v: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    return np.searchsorted(a, v, side="left"), np.searchsorted(a, v, side="right")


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
    """Return ``values.sum(axis=axis)`` of a two-dimensional array."""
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


def python_pow_raises(x: float, y: float) -> float:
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


_NO_INT = (math.nan, math.inf, -math.inf, 1e30, -1e30, 9.223372036854775808e18)

# Digit counts of the round() cases: what the planner uses, the limits of each
# implementation (22 and 23 for numba, 9 for numpy, 323 and -308 for Python) and beyond.
_PYTHON_DIGITS: tuple[int, ...] = (1, 2, 15, 17, 22, 23, 300, 323, 324, 400, 65536)
_PYTHON_DIGITS += (-1, -2, -5, -22, -300, -308, -309, -400)
_NJIT_DIGITS: tuple[int, ...] = (0, 1, 2, 3, 6, 10, 15, 22, 23, 30, 300, 309, 400, 65536, 70000)
_NJIT_DIGITS += (-1, -2, -5, -22, -300, -400)
_NUMPY_DIGITS: tuple[int, ...] = (0, 1, 2, 3, 6, 8, 9, 10, 15, 22, 23, 300, 308, 309, 400)
_NUMPY_DIGITS += (-1, -2, -5, -22, -308, -400)

_OPERATIONS = {"/": operator.truediv, "//": operator.floordiv, "%": operator.mod}
_NJIT_OPERATIONS = {"/": _njit_true_div, "//": _njit_floor_div, "%": _njit_mod}


def python_zero_division(operation: str, a: Any, b: Any) -> Any:
    """Return ``a / b``, ``a // b`` or ``a % b`` of two Python floats or two Python ints."""
    return _OPERATIONS[operation](a, b)


def njit_zero_division(operation: str, a: Any, b: Any) -> Any:
    """Return ``a / b``, ``a // b`` or ``a % b`` of two floats or two ints in compiled code."""
    return _NJIT_OPERATIONS[operation](a, b)


def python_round_raises(x: float, ndigits: int) -> float:
    """Return ``round(x, ndigits)`` of a Python float."""
    return round(x, ndigits)


def njit_round(x: np.ndarray) -> np.ndarray:
    """Return ``round(x)`` of each float as compiled code computes it, an int."""
    return np.array([_njit_round(float(value)) for value in x], dtype=np.int64)


def njit_round_digits(x: np.ndarray, ndigits: int) -> np.ndarray:
    """Return ``round(x, ndigits)`` of each float as compiled code computes it."""
    return np.array([_njit_round_digits(float(value), ndigits) for value in x])


def numpy_round_digits(x: np.ndarray, ndigits: int) -> dict[str, np.ndarray]:
    """Return ``np.round(x, ndigits)`` and ``round(value, ndigits)`` of each numpy scalar."""
    with np.errstate(all="ignore"):
        return {
            "array": np.round(x, ndigits),
            "scalar": np.array([round(value, ndigits) for value in x]),
        }


def python_floor_ceil(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``math.floor`` and ``math.ceil`` of each Python float. They must fit 64 bits."""
    return {
        "floor": np.array([math.floor(float(value)) for value in x], dtype=np.int64),
        "ceil": np.array([math.ceil(float(value)) for value in x], dtype=np.int64),
    }


def python_floor_ceil_raises(function: str, x: float) -> int:
    """Return ``math.floor(x)`` or ``math.ceil(x)`` of a Python float."""
    return math.floor(x) if function == "floor" else math.ceil(x)


def njit_floor_ceil(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``math.floor`` and ``math.ceil`` of each float as compiled code computes them."""
    return {
        "floor": np.array([_njit_floor(float(value)) for value in x], dtype=np.int64),
        "ceil": np.array([_njit_ceil(float(value)) for value in x], dtype=np.int64),
    }


def numpy_power_forms(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return the square of each value in the forms numpy code writes it."""
    return {
        "array_operator": x**2,
        "array_operator_float": x**2.0,
        "power_function": np.power(x, 2.0),
        "power_function_numpy_exponent": np.power(x, np.float64(2.0)),
        "power_function_exponent_array": np.power(x, np.full(x.shape, 2.0)),
        "scalar_operator": np.array([value**2 for value in x]),
        "scalar_power_function": np.array([np.power(value, 2.0) for value in x]),
        "root_array_operator": x**0.5,
        "root_scalar_operator": np.array([value**0.5 for value in x]),
    }


def njit_pow_literals(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``x ** 2``, ``x ** 3``, ``x ** -1`` and ``x ** 2.0`` of compiled code."""
    rows = np.array([_njit_pow_literals(float(value)) for value in x])
    return {
        "square": rows[:, 0].copy(),
        "cube": rows[:, 1].copy(),
        "reciprocal": rows[:, 2].copy(),
        "float_two": rows[:, 3].copy(),
    }


def njit_pow_float_literals(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``x ** y`` of compiled code for exponents written as float constants."""
    rows = np.array([_njit_pow_float_literals(float(value)) for value in x])
    names = ("two", "half", "minus_one", "three", "one_and_half", "minus_half", "one")
    return {name: rows[:, column].copy() for column, name in enumerate(names)}


def njit_pow_int(x: np.ndarray, n: int) -> np.ndarray:
    """Return ``x ** n`` of each float for an int ``n`` in a variable, in compiled code."""
    return np.array([_njit_pow_int(float(value), n) for value in x])


def njit_pow_raises(form: str, x: float, n: int) -> float:
    """Return ``x ** n`` of compiled code for an exponent in one of three forms.

    Args:
        form: ``variable`` for an int in a variable, ``literal reciprocal`` for the
            constant ``-1``, ``float exponent`` for ``float(n)``.
        x: The base.
        n: The exponent.
    """
    if form == "variable":
        return _njit_pow_int(x, n)
    if form == "literal reciprocal":
        return _njit_reciprocal(x)
    return _njit_pow_float(x, float(n))


def numpy_max_min_prefixes(values: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``max`` and ``min`` of ``values[:n]`` for each ``n`` from 1 to the length."""
    lengths = range(1, values.shape[0] + 1)
    with np.errstate(invalid="ignore"):
        return {
            "max": np.array([values[:n].max() for n in lengths]),
            "min": np.array([values[:n].min() for n in lengths]),
        }


def numpy_max_min_strided(values: np.ndarray, step: int) -> dict[str, np.ndarray]:
    """Return ``max`` and ``min`` of the first ``n`` of every ``step``-th value, for each ``n``.

    ``values[::step]`` is a view whose elements are not next to each other in memory.
    """
    view = values[::step]
    lengths = range(1, view.shape[0] + 1)
    with np.errstate(invalid="ignore"):
        return {
            "max": np.array([view[:n].max() for n in lengths]),
            "min": np.array([view[:n].min() for n in lengths]),
        }


def numpy_max_min_axis(values: np.ndarray, axis: Optional[int]) -> dict[str, np.ndarray]:
    """Return ``values.max(axis=axis)`` and ``values.min(axis=axis)`` of two dimensions."""
    with np.errstate(invalid="ignore"):
        return {
            "max": np.asarray(values.max(axis=axis)),
            "min": np.asarray(values.min(axis=axis)),
        }


def njit_clip(x: np.ndarray, low: float, high: float) -> np.ndarray:
    """Return ``np.clip(x, low, high)`` with scalar bounds as compiled code computes it."""
    return np.asarray(_njit_clip(x, low, high))


def numpy_clip_arrays(x: np.ndarray, low: np.ndarray, high: np.ndarray) -> np.ndarray:
    """Return ``np.clip(x, low, high)`` with arrays as bounds."""
    return np.asarray(np.clip(x, low, high))


def numpy_searchsorted(a: np.ndarray, v: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``np.searchsorted(a, v)`` for both sides."""
    return {
        "left": np.searchsorted(a, v, side="left"),
        "right": np.searchsorted(a, v, side="right"),
    }


def njit_searchsorted(a: np.ndarray, v: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``np.searchsorted(a, v)`` for both sides as compiled code computes it."""
    left, right = _njit_searchsorted(a, v)
    return {"left": np.asarray(left), "right": np.asarray(right)}


def numpy_int32_types(values: np.ndarray) -> dict[str, Any]:
    """Return what operations of an int32 array give: not all of them stay int32."""
    return {
        "add": values + values,
        "times_int": values * 2,
        "floor_div": values // 2,
        "sum": values.sum(),
        "cumsum": values.cumsum(),
        "mean": values.mean(),
        "true_div": values / 2,
        "times_float": values * 2.5,
        "times_int64": values * np.int64(2),
    }


def numpy_int32_add_int(values: np.ndarray, number: int) -> np.ndarray:
    """Return ``values + number`` of an int32 array and a Python int."""
    return np.asarray(values + number)


def numpy_float32_types(values: np.ndarray) -> dict[str, Any]:
    """Return what products of float32 values give: float32 unless the other is a float64."""
    with np.errstate(over="ignore"):  # the largest float32 times 2.5 is infinity
        return {
            "times_float": values * 2.5,
            "times_float64": values * np.float64(2.5),
            "scalar_times_float": np.array([value * 2.5 for value in values]),
        }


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
        case.sweep("special pairs", ("a", "b"), a, b)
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
        case.sweep("pairs", ("a", "b"), int_a, int_b)
        if function_int is njit_floor_div_mod_int:
            # The quotient 2**63 does not fit: compiled code returns 0 for both results. A
            # Python int grows instead, which a case cannot hold.
            smallest = np.array([-(2**63), -(2**63)], dtype=np.int64)
            case.sweep("overflow", ("a", "b"), smallest, np.array([-1, 1], dtype=np.int64))
        cases.append(case)
    for function_float in (njit_floor_div_mod_float, python_floor_div_mod_float):
        case = Case(
            f"numeric/{function_float.__name__}",
            function_float,
            "Floats of both signs with signed zeros, infinities and NaN, no zero divisor; "
            f"random pairs of numpy default_rng({SEED}).",
        )
        case.sweep("pairs", ("a", "b"), float_a, float_b)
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
    case.sweep("in range", ("x",), in_range)
    case.sweep("not representable", ("x",), np.array(_NO_INT))
    cases.append(case)
    case = Case("numeric/python_int", python_int, "int() of Python floats truncates.")
    case.sweep("in range", ("x",), in_range)
    cases.append(case)
    case = Case(
        "numeric/python_round",
        python_round,
        "round() to an int rounds halves to the even neighbour.",
    )
    case.sweep("in range", ("x",), in_range)
    cases.append(case)
    case = Case(
        "numeric/njit_round",
        njit_round,
        "round() to an int in compiled code rounds halves to the even neighbour. The last "
        "call holds values without a 64 bit int: the result is what an x86-64 processor "
        "returns.",
    )
    case.sweep("in range", ("x",), in_range)
    case.sweep("not representable", ("x",), np.array(_NO_INT))
    cases.append(case)
    for function, text in (
        (python_floor_ceil, "math.floor() and math.ceil() of Python floats return ints."),
        (
            njit_floor_ceil,
            "math.floor() and math.ceil() in compiled code return 64 bit ints. The last call "
            "holds values without a 64 bit int: the result is what an x86-64 processor "
            "returns.",
        ),
    ):
        case = Case(f"numeric/{function.__name__}", function, text)
        case.sweep("in range", ("x",), in_range)
        if function is njit_floor_ceil:
            case.sweep("not representable", ("x",), np.array(_NO_INT))
        cases.append(case)
    case = Case(
        "numeric/python_floor_ceil_raises",
        python_floor_ceil_raises,
        "math.floor() and math.ceil() of Python floats raise for NaN and infinities.",
    )
    for name in ("floor", "ceil"):
        for value in (math.nan, math.inf, -math.inf, -0.0, 2.5, -2.5):
            case.call(f"{name} of {value!r}", name, value)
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
        "digit counts are those the planner uses (0, 3, 6, 10), then small and large counts "
        "and negative ones (tens, hundreds, ...).",
    )
    for ndigits in (0, 3, 6, 10):
        case.sweep(f"{ndigits} digits", ("x",), decimals, ndigits)
    wide = np.concatenate(
        [
            decimals,
            np.array(
                (1234.5678, 15.0, 25.0, 35.0, -15.0, 149.99999999999997, 150.0, 250.0, 1e22)
                + (5e22, 15e22, 1.2345678901234568e17, 4.9e299, 5e299, -1e300, 0.05, 5e-5)
            ),
        ]
    )
    for ndigits in _PYTHON_DIGITS:
        case.sweep(f"{ndigits} digits, wide values", ("x",), wide, ndigits)
    cases.append(case)
    case = Case(
        "numeric/python_round_raises",
        python_round_raises,
        "round() to decimals of a Python float raises if the rounded value is too large.",
    )
    case.call("overflow to the hundreds", 1.7976931348623157e308, -2)
    case.call("overflow", 1.5e308, -308)
    case.call("largest value, no decimals", 1.7976931348623157e308, 0)
    case.call("below the overflow", 1.4e308, -308)
    case.call("more digits than a float has", 1.0, 65536)
    case.call("more tens than a float has", -1.0, -400)
    cases.append(case)
    case = Case(
        "numeric/njit_round_digits",
        njit_round_digits,
        "round() to decimals in compiled code scales by a power of ten, rounds and scales "
        "back: not the correctly rounded decimal of Python (2.675 gives 2.68).",
    )
    for ndigits in _NJIT_DIGITS:
        case.sweep(f"{ndigits} digits", ("x",), wide, ndigits)
    cases.append(case)
    case = Case(
        "numeric/numpy_round_digits",
        numpy_round_digits,
        "np.round of an array and round() of a numpy scalar scale by a power of ten, round "
        "and scale back, with numpy's own powers of ten.",
    )
    for ndigits in _NUMPY_DIGITS:
        case.sweep(f"{ndigits} digits", ("x",), wide, ndigits)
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
        "if the array has one column). One array is in Fortran order, where the sum along "
        "axis 0 is the one in pairs of blocks.",
    )
    for rows, columns in ((3, 4), (5, 150), (150, 5), (12, 12), (1, 140), (140, 1), (2, 0)):
        values = _wide(rng, (rows, columns))
        case.call(f"{rows}x{columns} axis 0", values, 0)
        case.call(f"{rows}x{columns} axis 1", values, 1)
    zeros = np.full((3, 2), -0.0)
    case.call("negative zeros axis 0", zeros, 0)
    case.call("negative zeros axis 1", zeros, 1)
    # The same values in the other memory layout give another sum: [1, 0] and [0, 0].
    cancelling = np.zeros((8, 2))
    cancelling[:4, 0] = (1e16, 1.0, -1e16, 1.0)
    case.call("cancellation in C order axis 0", cancelling, 0)
    case.call("cancellation in Fortran order axis 0", np.asfortranarray(cancelling), 0)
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
        case.sweep(f"exponent {exponent}", ("x",), bases, exponent)
    cases.append(case)
    case = Case(
        "numeric/python_pow_raises",
        python_pow_raises,
        "Where ** of Python floats does not call pow(): it raises on overflow and for 0.0 "
        "with a negative finite exponent, and has its own results for NaN, infinities and "
        "bases of 1 and -1. (A negative base with a fractional exponent gives a complex "
        "number, which a case cannot hold.)",
    )
    case.call("overflow", 1e150, 3.0)
    case.call("overflow of a reciprocal", 5e-324, -1.0)
    case.call("zero with a negative exponent", 0.0, -1.0)
    case.call("negative zero with a negative exponent", -0.0, -2.0)
    case.call("underflow does not raise", 1e-200, 2.0)
    case.call("subnormal result", 1e-160, 2.0)
    case.call("infinity does not raise", math.inf, 2.0)
    for label, x, y in (
        ("zero to minus infinity", 0.0, -math.inf),
        ("negative zero to minus infinity", -0.0, -math.inf),
        ("zero to infinity", 0.0, math.inf),
        ("zero to zero", 0.0, 0.0),
        ("NaN to zero", math.nan, 0.0),
        ("NaN to one", math.nan, 1.0),
        ("one to NaN", 1.0, math.nan),
        ("two to NaN", 2.0, math.nan),
        ("minus one to infinity", -1.0, math.inf),
        ("minus one to minus infinity", -1.0, -math.inf),
        ("a half to infinity", 0.5, math.inf),
        ("two to minus infinity", 2.0, -math.inf),
        ("minus two to infinity", -2.0, math.inf),
        ("infinity to minus one", math.inf, -1.0),
        ("minus infinity to three", -math.inf, 3.0),
        ("minus infinity to two", -math.inf, 2.0),
        ("minus infinity to minus three", -math.inf, -3.0),
        ("minus infinity to a half", -math.inf, 0.5),
        ("negative base, odd exponent", -2.0, 3.0),
        ("negative base, even exponent", -2.0, 4.0),
        ("negative zero, odd exponent", -0.0, 3.0),
        ("negative zero, odd negative exponent", -0.0, -3.0),
        ("overflow of two", 2.0, 1024.0),
        ("overflow of a negative base", -2.0, 1025.0),
        ("largest power of two", 2.0, 1023.0),
        ("minus one to a large even exponent", -1.0, 1e300),
        ("one to infinity", 1.0, math.inf),
    ):
        case.call(label, x, y)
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

    # The values where pow() shows, for the forms that are pow() and those that are not.
    shows = np.array([*squares, *roots])
    case = Case(
        "numeric/numpy_power_forms",
        numpy_power_forms,
        "The square in the forms numpy code writes it. An array (also with np.power and a "
        "scalar exponent) is x * x, an exponent array and ** of a numpy scalar are pow(). "
        "The values are those where pow(x, 2) is not x * x or pow(x, 0.5) is not sqrt(x).",
    )
    case.sweep("values where pow shows", ("x",), shows)
    cases.append(case)
    case = Case(
        "numeric/njit_pow_literals",
        njit_pow_literals,
        "** in compiled code with a constant exponent: an int exponent is a chain of "
        "products (and its reciprocal), a float exponent is pow().",
    )
    case.sweep("values where pow shows", ("x",), shows)
    # Without zeros: their reciprocal raises, see the case njit_pow_raises.
    case.sweep("special values", ("x",), np.array([x for x in _FLOATS if x != 0.0]))
    cases.append(case)
    case = Case(
        "numeric/njit_pow_float_literals",
        njit_pow_float_literals,
        "** in compiled code with a float constant as exponent: the compiler replaces some "
        "pow() calls (2.0 is x * x), so the result is not always that of a float exponent "
        "in a variable.",
    )
    case.sweep("values where pow shows", ("x",), shows)
    case.sweep("special values", ("x",), np.array(_FLOATS))
    case.sweep("positive bases", ("x",), bases)
    cases.append(case)
    case = Case(
        "numeric/njit_pow_int",
        njit_pow_int,
        "** in compiled code with an int exponent in a variable: products by squaring, the "
        "reciprocal for a negative exponent, and pow() above an exponent of 65536.",
    )
    near_one = (1.0000001, 0.9999999, 1.00001, 0.5, 2.0, -1.5, 10.0)
    powers = np.array([*squares[:24], *roots[:8], *near_one, math.nan, math.inf, -math.inf])
    for exponent_int in (0, 1, 2, 3, 4, 5, 7, 10, 13, 64, -1, -2, -3, 65536, 65537, 70000, -70000):
        case.sweep(f"exponent {exponent_int}", ("x",), powers, exponent_int)
    cases.append(case)
    case = Case(
        "numeric/njit_pow_raises",
        njit_pow_raises,
        "** in compiled code with a negative int exponent divides 1.0 by the product, and "
        "that division raises for a product of 0. A float exponent is pow(), which returns "
        "infinity.",
    )
    for form, x, n in (
        ("variable", 0.0, -1),
        ("variable", -0.0, -2),
        ("variable", 0.0, 0),
        ("variable", 0.0, 3),
        ("variable", -0.0, 3),
        ("variable", 1e-200, -2),
        ("variable", 5e-324, -1),
        ("variable", 0.0, -70000),
        ("variable", 2.0, -70000),
        ("literal reciprocal", 0.0, -1),
        ("literal reciprocal", -0.0, -1),
        ("literal reciprocal", 4.0, -1),
        ("float exponent", 0.0, -1),
        ("float exponent", -0.0, -1),
    ):
        case.call(f"{form}: {x!r} ** {n}", form, x, n)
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
            "values.max() and values.min() of numpy return NaN if there is one. Of zeros of "
            "different sign they return the one numpy's vector code ends with, which "
            "depends on the positions of the zeros and on the length.",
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
        case.call("empty", np.zeros(0))
        for length in lengths:
            case.call(f"length {length}", _with_ties(rng, length))
            case.call(f"length {length}, negated", -_with_ties(rng, length))
        cases.append(case)
    return cases


def _zero_division_cases() -> list[Case]:
    cases = []
    for function, text in (
        (
            python_zero_division,
            "/, // and % of Python floats and of Python ints with a divisor of 0: each "
            "raises ZeroDivisionError with its own message.",
        ),
        (
            njit_zero_division,
            "/, // and % of floats and of ints in compiled code with a divisor of 0: each "
            "raises ZeroDivisionError with a message that is not Python's.",
        ),
    ):
        case = Case(f"numeric/{function.__name__}", function, text)
        for operation in _OPERATIONS:
            for kind, a, b, zero in (
                ("float", 7.5, 2.0, 0.0),
                ("float", -7.5, 2.0, -0.0),
                ("int", 7, 2, 0),
                ("int", -7, 2, 0),
            ):
                case.call(f"{kind} {a!r} {operation} {b!r}", operation, a, b)
                case.call(f"{kind} {a!r} {operation} {zero!r}", operation, a, zero)
        # Ints that no float holds: Python rounds the exact quotient once, compiled code
        # divides the two rounded floats.
        for a, b in (
            (9007199254740993, 3),
            (2**62 + 1, 2**61 - 1),
            (2**63 - 1, 2**63 - 2),
            (-(2**63), 3),
            (-(2**63), 2**63 - 1),
            (3, 2**62 + 1),
            (-(2**53) - 1, 2**53 + 3),
            (5, 2**63 - 1),
        ):
            case.call(f"large int {a!r} / {b!r}", "/", a, b)
        cases.append(case)
    return cases


def _zero_mixes(rng: np.random.Generator, shape: Any) -> list[tuple[str, np.ndarray]]:
    """Return arrays whose largest or smallest values are zeros of both signs, and NaN."""
    zeros = np.array([0.0, -0.0])
    below = np.array([0.0, -0.0, -1.0, -1.0])
    above = np.array([0.0, -0.0, 1.0, 1.0])
    with_nan = rng.choice(np.array([0.0, -0.0, 1.0, -1.0]), shape)
    with_nan.reshape(-1)[rng.integers(0, with_nan.size, 2)] = math.nan
    return [
        ("zeros", rng.choice(zeros, shape)),
        ("zeros and negative values", rng.choice(below, shape)),
        ("zeros and positive values", rng.choice(above, shape)),
        ("with NaN", with_nan),
    ]


def _max_min_layout_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    case = Case(
        "numeric/numpy_max_min_prefixes",
        numpy_max_min_prefixes,
        "max and min of every prefix of arrays of zeros of both signs: the sign of the "
        "result follows the lanes of numpy's vector code (4 doubles with AVX2, 8 vectors "
        "per step), so it depends on the positions and on the length. Values of numpy "
        f"default_rng({SEED + 1}).",
    )
    for repeat in range(3):
        for label, values in _zero_mixes(rng, 200):
            case.sweep(f"{label}, sample {repeat}", ("values",), values)
    case.sweep("with ties", ("values",), _with_ties(rng, 200))
    cases.append(case)

    case = Case(
        "numeric/numpy_max_min_strided",
        numpy_max_min_strided,
        "max and min of every prefix of a view of every second or third value: for values "
        "that are not next to each other in memory numpy uses another loop (8 running "
        "results) than for an array.",
    )
    for step in (2, 3):
        for label, values in _zero_mixes(rng, 150 * step):
            case.call(f"{label}, every {step}", values, step)
    cases.append(case)

    case = Case(
        "numeric/numpy_max_min_axis",
        numpy_max_min_axis,
        "max and min along an axis of two dimensions, and of all values (axis None). In C "
        "order: along the rows like a one-dimensional array, across the rows by "
        "np.maximum from the first row down (but like a one-dimensional array if there is "
        "one column). Arrays in Fortran order are the mirror image.",
    )
    for rows, columns in ((3, 4), (5, 40), (40, 5), (12, 12), (1, 40), (40, 1), (9, 70), (70, 9)):
        for label, values in _zero_mixes(rng, (rows, columns)):
            for axis in (0, 1, None):
                case.call(f"{rows}x{columns} {label}, axis {axis}", values, axis)
    for rows, columns in ((5, 40), (40, 5), (12, 12)):
        for label, values in _zero_mixes(rng, (rows, columns)):
            for axis in (0, 1, None):
                case.call(
                    f"{rows}x{columns} {label} in Fortran order, axis {axis}",
                    np.asfortranarray(values),
                    axis,
                )
    cases.append(case)
    return cases


def _clip_and_search_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    x = np.array([-0.0, 0.0, math.nan, -1.0, 2.0, 0.5, math.inf, -math.inf, 1.0, 5e-324])
    case = Case(
        "numeric/njit_clip",
        njit_clip,
        "np.clip of an array with scalar bounds in compiled code is min(max(x, low), high) "
        "of compiled code: a NaN bound is skipped, where numpy returns NaN.",
    )
    for label, low, high in (
        ("ordered", 0.0, 1.0),
        ("negative zero low", -0.0, 1.0),
        ("negative zero high", -1.0, -0.0),
        ("reversed", 1.0, 0.0),
        ("nan low", math.nan, 1.0),
        ("nan high", 0.0, math.nan),
        ("nan both", math.nan, math.nan),
        ("infinite", -math.inf, math.inf),
    ):
        case.call(label, x, low, high)
    cases.append(case)
    pool = np.array([-0.0, 0.0, 1.0, 2.0, -1.0, math.nan, math.inf])
    grid = np.array(np.meshgrid(pool, pool, pool, indexing="ij")).reshape(3, -1)
    case = Case(
        "numeric/numpy_clip_arrays",
        numpy_clip_arrays,
        "np.clip with arrays as bounds is np.minimum(np.maximum(x, low), high): of zeros of "
        "different sign the bound wins, and a NaN bound gives NaN for its element only.",
    )
    case.call("all triples", grid[0].copy(), grid[1].copy(), grid[2].copy())
    cases.append(case)

    for function, text in (
        (
            numpy_searchsorted,
            "np.searchsorted on a sorted array: NaN sorts after every number, zeros of both "
            "signs are equal.",
        ),
        (
            njit_searchsorted,
            "np.searchsorted in compiled code gives the positions of numpy.",
        ),
    ):
        search_rng = np.random.default_rng(SEED + 3)
        case = Case(f"numeric/{function.__name__}", function, text)
        nan = math.nan
        for label, sorted_values, wanted in (
            ("NaN at the end", [1.0, nan], [nan, 5.0, 1.0, 0.0]),
            ("numbers only", [1.0, 2.0, 3.0], [nan, 0.0, 1.0, 1.5, 3.0, 4.0]),
            ("several NaN", [1.0, nan, nan], [nan, 1.0, 2.0]),
            ("NaN only", [nan, nan], [nan, 1.0, math.inf]),
            ("zeros of both signs", [-0.0, 0.0], [0.0, -0.0, -1.0, 1.0]),
            ("infinities", [-math.inf, 0.0, math.inf], [-math.inf, math.inf, nan, 0.0]),
            ("empty", [], [1.0, nan]),
            ("one value", [2.0], [1.0, 2.0, 3.0, nan]),
        ):
            case.call(label, np.array(sorted_values, dtype=np.float64), np.array(wanted))
        for length in (2, 3, 7, 16, 33, 100):
            a = np.sort(_with_ties(search_rng, length))
            v = np.concatenate([_with_ties(search_rng, 40), np.array([nan, 0.0, -0.0])])
            case.call(f"length {length}", a, v)
        cases.append(case)
    _ = rng  # the cases above need no random values of their own
    return cases


def _narrow_type_cases() -> list[Case]:
    cases = []
    ints = np.array([1, -7, 2**31 - 1, -(2**31), 123456789, 2**30, 2**30, 3], dtype=np.int32)
    case = Case(
        "numeric/numpy_int32_types",
        numpy_int32_types,
        "An int32 array stays int32 (and wraps) with itself and with a Python int, but its "
        "sum and cumsum are int64, its mean and true division float64, and with a float or "
        "an int64 scalar it takes the type of the scalar.",
    )
    case.call("values around the limits", ints)
    cases.append(case)
    case = Case(
        "numeric/numpy_int32_add_int",
        numpy_int32_add_int,
        "An int32 array plus a Python int stays int32 and wraps; a Python int that does not "
        "fit int32 raises.",
    )
    for number in (5, -3, 2**31 - 1, -(2**31), 2**31, 2**40, -(2**31) - 1):
        case.call(f"plus {number}", ints, number)
    cases.append(case)
    floats = np.array([1.5, 0.1, -3.3, 16777217.0, 1e-40, 3.4028235e38], dtype=np.float32)
    case = Case(
        "numeric/numpy_float32_types",
        numpy_float32_types,
        "A float32 array or scalar times a Python float stays float32 (the product is "
        "rounded to float32); times a float64 scalar it is float64.",
    )
    case.call("values of several magnitudes", floats)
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
        # Cases added later draw from their own generator: the cases above keep their values.
        *_zero_division_cases(),
        *_max_min_layout_cases(np.random.default_rng(SEED + 1)),
        *_clip_and_search_cases(np.random.default_rng(SEED + 2)),
        *_narrow_type_cases(),
    ]
