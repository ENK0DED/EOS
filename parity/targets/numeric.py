"""Python, numba and numpy semantics that ``eos-numeric`` reproduces.

Each function here is a thin, named wrapper of one operation as EOS code uses it, so that
a case can name its source. Operations of compiled code run inside a function compiled
like the kernels (``njit`` of ``akkudoktoreos.devices.models.jit``).

A function that applies a scalar operation to each element of its arrays is recorded as a
sweep (``Case.sweep``): one result per element.
"""

import itertools
import math
import operator
import warnings
from typing import Any, Callable, Optional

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
def _njit_pow_float_literals(x: float) -> tuple[float, ...]:
    return x**2.0, x**0.5, x**-1.0, x**3.0, x**1.5, x**-0.5, x**1.0, x**0.0


# The compiler knows a module constant like a constant written at the operator.
_TWO_POW_62 = 2.0**62
_TWO_POW_63 = 2.0**63
_TWO_POW_MINUS_62 = 2.0**-62
_TWO_POW_MINUS_63 = 2.0**-63


@njit
def _njit_pow_float_bases(y: float) -> tuple[float, ...]:
    return (
        2.0**y,
        4.0**y,
        8.0**y,
        0.5**y,
        0.25**y,
        1.0**y,
        10.0**y,
        3.0**y,
        _TWO_POW_62**y,
        _TWO_POW_63**y,
        _TWO_POW_MINUS_62**y,
        _TWO_POW_MINUS_63**y,
    )


@njit
def _njit_pow_one_then(x: float, y: float) -> float:
    return (x**1.0) ** y


@njit
def _njit_select_smaller(a: float, b: float) -> float:
    return a if a < b else b


@njit
def _njit_divmod(a: Any, b: Any) -> Any:
    return divmod(a, b)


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


@njit
def _njit_range(start: int, stop: int, limit: int) -> tuple[int, int, int]:
    count = 0
    first = 0
    last = 0
    for position in range(start, stop):
        if count == 0:
            first = position
        count += 1
        last = position
        if count >= limit:
            break
    return count, first, last


def njit_range(start: np.ndarray, stop: np.ndarray, limit: int) -> np.ndarray:
    """Return how ``range(start, stop)`` runs in compiled code, for each pair.

    Returns:
        One row per pair: the number of positions the loop took before it ended or reached
        ``limit``, the first and the last of them (0 and 0 for no position).
    """
    return np.array(
        [_njit_range(int(a), int(b), limit) for a, b in zip(start, stop, strict=True)],
        dtype=np.int64,
    )


def numpy_zeros_rank(rank: int, first: int) -> int:
    """Return the number of elements of ``np.zeros`` for ``rank`` dimensions.

    Args:
        rank: The number of dimensions.
        first: The length of the first dimension; the others have the length 1.

    Returns:
        The number of elements of the array.
    """
    return int(np.zeros((first,) + (1,) * (rank - 1)).size)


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


def numpy_add_reduceat(values: np.ndarray, indices: list[int]) -> np.ndarray:
    """Return ``np.add.reduceat(values, indices)``."""
    return np.add.reduceat(values, indices)


def numpy_reduce_axis(values: np.ndarray, axis: int, ufunc: str) -> np.ndarray:
    """Return ``np.<ufunc>.reduce(values, axis=axis)`` of a float64 array, in the layout it has."""
    with np.errstate(invalid="ignore"):
        return getattr(np, ufunc).reduce(values, axis=axis)


def numpy_partition(values: np.ndarray, kth: list[int]) -> np.ndarray:
    """Return ``np.partition(values, kth)``."""
    return np.partition(values, kth)


def numpy_argsort_stable(values: np.ndarray) -> np.ndarray:
    """Return ``np.argsort(values, kind="stable")``."""
    return np.argsort(values, kind="stable")


def numpy_argsort(values: np.ndarray, dtype: str) -> np.ndarray:
    """Return ``np.argsort(values.astype(dtype))``, numpy's default kind ("quicksort").

    ``dtype`` "str" makes an object array of the texts ``f"k{v:08d}"`` of int values.
    """
    if dtype == "str":
        return np.argsort(np.array([f"k{int(v):08d}" for v in values], dtype=object))
    return np.argsort(values.astype(dtype))


def _argsort_keys(values: np.ndarray, dtype: str) -> list[Any]:
    """Return the values ``numpy_argsort`` sorts for ``values`` and ``dtype``."""
    if dtype == "str":
        return [f"k{int(v):08d}" for v in values]
    return list(values.astype(dtype))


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


# The constant exponents of the case njit_pow_float_literals, in the order of the compiled
# function.
_POW_EXPONENTS = ("two", "half", "minus_one", "three", "one_and_half", "minus_half", "one", "zero")


def njit_pow_float_literals(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``x ** y`` of compiled code for exponents written as float constants."""
    rows = np.array([_njit_pow_float_literals(float(value)) for value in x])
    return {name: rows[:, column].copy() for column, name in enumerate(_POW_EXPONENTS)}


# The constant bases of the case njit_pow_float_bases, in the order of the compiled function.
_POW_BASES: dict[str, float] = {
    "two": 2.0,
    "four": 4.0,
    "eight": 8.0,
    "half": 0.5,
    "quarter": 0.25,
    "one": 1.0,
    "ten": 10.0,
    "three": 3.0,
    "two_pow_62": _TWO_POW_62,
    "two_pow_63": _TWO_POW_63,
    "two_pow_minus_62": _TWO_POW_MINUS_62,
    "two_pow_minus_63": _TWO_POW_MINUS_63,
}


def njit_pow_float_bases(y: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``base ** y`` of compiled code for bases written as float constants."""
    rows = np.array([_njit_pow_float_bases(float(value)) for value in y])
    return {name: rows[:, column].copy() for column, name in enumerate(_POW_BASES)}


def _bits(values: Any) -> np.ndarray:
    """Return the 64 bits of each float, which tell one NaN from another."""
    return np.array(values, dtype=np.float64).view(np.uint64)


def njit_pow_bits(v: np.ndarray) -> dict[str, np.ndarray]:
    """Return the bits of ``v ** c`` and ``c ** v`` of compiled code for float constants."""
    exponents = np.array([_njit_pow_float_literals(float(value)) for value in v])
    bases = np.array([_njit_pow_float_bases(float(value)) for value in v])
    result = {
        f"exponent_{name}": _bits(exponents[:, column])
        for column, name in enumerate(_POW_EXPONENTS)
    }
    for column, name in enumerate(_POW_BASES):
        result[f"base_{name}"] = _bits(bases[:, column])
    return result


def njit_pow_one_then(x: np.ndarray, y: float) -> np.ndarray:
    """Return ``(x ** 1.0) ** y`` of compiled code, with ``y`` in a variable."""
    return np.array([_njit_pow_one_then(float(value), y) for value in x])


def njit_select_smaller(a: np.ndarray, b: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``a if a < b else b`` and ``min(a, b)`` of each pair in compiled code."""
    pairs = list(zip(a.tolist(), b.tolist(), strict=True))
    return {
        "select": np.array([_njit_select_smaller(x, y) for x, y in pairs]),
        "min": np.array([_njit_min(x, y) for x, y in pairs]),
    }


def python_divmod(a: Any, b: Any) -> Any:
    """Return ``divmod(a, b)`` of two Python floats or two Python ints."""
    return divmod(a, b)


def njit_divmod(a: Any, b: Any) -> Any:
    """Return ``divmod(a, b)`` of two floats or two ints in compiled code."""
    return _njit_divmod(a, b)


def numpy_sum_converted(values: np.ndarray) -> float:
    """Return ``values.sum(dtype=np.float64)`` of an array of another element type."""
    return float(values.sum(dtype=np.float64))


def numpy_mean_converted(values: np.ndarray) -> float:
    """Return ``np.mean`` of an int array, which numpy computes in float64."""
    return float(np.mean(values))


def numpy_sum_axis_converted(values: np.ndarray, axis: Optional[int]) -> np.ndarray:
    """Return ``values.sum(axis=axis, dtype=np.float64)`` of two dimensions of float32."""
    return np.asarray(values.sum(axis=axis, dtype=np.float64))


def numpy_sum_converted_nd(values: np.ndarray) -> dict[str, float]:
    """Return the float64 sum and mean of an array of another type, in the layout it has."""
    return {
        "sum": float(values.sum(dtype=np.float64)),
        "mean": float(values.mean(dtype=np.float64)),
    }


def numpy_sum_nd(values: np.ndarray) -> dict[str, float]:
    """Return ``values.sum()`` and ``values.mean()`` of a float64 array, in the layout it has."""
    return {"sum": float(values.sum()), "mean": float(values.mean())}


def numpy_linspace_arrays(start: np.ndarray, stop: np.ndarray, num: int) -> np.ndarray:
    """Return ``np.linspace(start, stop, num)`` with arrays as ends."""
    return np.linspace(start, stop, num)


def numpy_power_broadcast(x: np.ndarray) -> dict[str, np.ndarray]:
    """Return the square of each value for exponents of several shapes.

    Which loop of numpy runs depends on how the exponent reaches it, not on its type.
    """
    one = np.array([2.0])
    return {
        "one_element_exponent": np.power(x, one),
        "zero_dimension_exponent": np.power(x, np.array(2.0)),
        "broadcast_view_exponent": np.power(x, np.broadcast_to(one, x.shape)),
        "zero_dimension_base": np.array([np.power(np.array(value), 2.0) for value in x]),
        "full_exponent": np.power(x, np.full(x.shape, 2.0)),
        "one_element_each": np.array([np.power(x[i : i + 1], one)[0] for i in range(x.shape[0])]),
        "base_broadcast": np.array([np.power(np.array([v]), np.array([2.0, 2.0]))[0] for v in x]),
    }


def numpy_clip_broadcast(x: np.ndarray, low: float, high: float) -> dict[str, np.ndarray]:
    """Return ``np.clip(x, low, high)`` for bounds of several shapes.

    Which loop of numpy runs depends on how the bounds reach it, not on their type.
    """
    one_low, one_high = np.array([low]), np.array([high])
    full_low, full_high = np.full(x.shape, low), np.full(x.shape, high)
    count = range(x.shape[0])
    return {
        "one_element_bounds": np.clip(x, one_low, one_high),
        "zero_dimension_bounds": np.clip(x, np.array(low), np.array(high)),
        "numpy_scalar_bounds": np.clip(x, np.float64(low), np.float64(high)),
        "scalar_x": np.array([np.clip(value, low, high) for value in x]),
        "full_bounds": np.clip(x, full_low, full_high),
        "scalar_low_full_high": np.clip(x, low, full_high),
        "full_low_scalar_high": np.clip(x, full_low, high),
        "one_element_each": np.array([np.clip(x[i : i + 1], one_low, one_high)[0] for i in count]),
    }


def numpy_uint8_types(values: np.ndarray) -> dict[str, Any]:
    """Return what operations of a uint8 array give: its sums are uint64."""
    return {
        "sum": values.sum(),
        "sum_axis1": values.sum(axis=1),
        "cumsum": values.cumsum(),
        "mean": values.mean(),
        "add": values + values,
        "times_int": values * 2,
    }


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
    case = Case(
        "numeric/njit_range",
        njit_range,
        "range(start, stop) in compiled code takes stop - start positions, and none if that "
        "difference is not positive. The difference is taken in 64 bits: where it does not "
        "fit, it wraps. So range(1, -2**63) takes 2**63 - 1 positions from 1 on, "
        "range(-1, 2**63 - 1) takes none, and range(2**63 - 1, -2**63 + 1) takes two: its "
        "second position wraps to -2**63. The loops stop after 5 positions.",
    )
    low, high = -(2**63), 2**63 - 1
    pairs = np.array(
        [
            (1, 4), (1, 1), (5, 3), (0, 0), (-3, 2), (0, high), (1, high), (low, low + 3),
            (1, low), (2, low), (0, low), (1, low + 1), (1, low + 2), (7, low + 5),
            (high, low), (-1, high), (-2, high), (-1, high - 1), (low, high), (low, 0),
            (low, -1), (low, -2), (low + 1, high), (high, low + 1), (high - 1, low + 1),
        ],
        dtype=np.int64,
    )  # fmt: skip
    # Copies: the columns of one array would be recorded as views with a step.
    case.call("pairs up to the ends of 64 bits", pairs[:, 0].copy(), pairs[:, 1].copy(), 5)
    cases.append(case)
    case = Case(
        "numeric/numpy_zeros_rank",
        numpy_zeros_rank,
        "np.zeros of 64, 65 and 66 dimensions: numpy has no array of more than 64, and says "
        "so before it looks at a length (a negative one, 0).",
    )
    for rank, first in ((64, 1), (65, 1), (66, 1), (65, -1), (65, 0), (64, -1), (64, 0)):
        case.call(f"{rank} dimensions, the first of length {first}", rank, first)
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


def _interp_any_points_cases() -> Case:
    """Record np.interp for points numpy does not require to be valid.

    numpy checks neither that the points increase nor that they are free of NaN. The result
    is then what its interval search finds: a linear search up to four points, else a search
    around the interval of the value before and a bisection. So the cases cover every length
    from 1 to 8, long arrays, and values of x in an order that moves the guess.
    """
    rng = np.random.default_rng(SEED + 1)  # its own generator: the other cases keep theirs
    case = Case(
        "numeric/numpy_interp_any_points",
        numpy_interp,
        "np.interp with sample points numpy does not check: unsorted, repeated, NaN and "
        "infinite points and values, lengths 1 to 8 and long arrays, x in random order "
        f"(the search starts at the interval of the x before); numpy default_rng({SEED + 1}).",
    )
    special = np.array([math.nan, math.inf, -math.inf, 0.0, -0.0])

    def x_for(xp: np.ndarray, count: int) -> np.ndarray:
        finite = xp[np.isfinite(xp)]
        low, high = (finite.min(), finite.max()) if finite.size else (-1.0, 1.0)
        x = np.concatenate([special, xp, rng.uniform(low - 0.5, high + 0.5, count)])
        rng.shuffle(x)
        return x

    for count in (1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 17, 33, 100, 257):
        # Unsorted points.
        xp = rng.uniform(-3.0, 3.0, count)
        case.call(f"unsorted, {count} points", x_for(xp, 64), xp, rng.uniform(-50.0, 50.0, count))
        # Increasing points with repetitions.
        xp = np.sort(rng.integers(0, max(2, count // 2), count).astype(np.float64))
        case.call(f"repeated, {count} points", x_for(xp, 64), xp, rng.uniform(-50.0, 50.0, count))
        # Decreasing points.
        xp = -np.cumsum(rng.uniform(0.01, 2.0, count))
        case.call(f"decreasing, {count} points", x_for(xp, 32), xp, rng.uniform(-5.0, 5.0, count))
        # NaN and infinite points at random places of increasing and of unsorted points.
        for kind in ("increasing", "unsorted"):
            for value in (math.nan, math.inf, -math.inf):
                xp = rng.uniform(-3.0, 3.0, count)
                if kind == "increasing":
                    xp = np.sort(xp)
                places = rng.integers(0, count, 1 + count // 8)
                xp[places] = value
                fp = rng.uniform(-50.0, 50.0, count)
                case.call(f"{kind} with {value} in xp, {count} points", x_for(xp, 48), xp, fp)
        # NaN and infinite values at increasing points: the result of the other end.
        for value in (math.nan, math.inf, -math.inf):
            xp = np.cumsum(rng.uniform(0.01, 2.0, count)) - 3.0
            fp = rng.uniform(-50.0, 50.0, count)
            fp[rng.integers(0, count, 1 + count // 4)] = value
            case.call(f"{value} in fp, {count} points", x_for(xp, 48), xp, fp)
        # Every special value at the first and at the last place.
        for value in (math.nan, math.inf, -math.inf):
            for place in sorted({0, count - 1}):
                xp = np.sort(rng.uniform(-3.0, 3.0, count))
                xp[place] = value
                fp = rng.uniform(-50.0, 50.0, count)
                case.call(f"{value} at {place} of {count} points", x_for(xp, 24), xp, fp)
    # More points than values of x (numpy then computes each slope on demand).
    for count in (5, 9, 40):
        xp = rng.uniform(-3.0, 3.0, count)
        xp[rng.integers(0, count)] = math.nan
        case.call(
            f"few values, {count} points", rng.uniform(-3.5, 3.5, 3), xp, rng.uniform(-1, 1, count)
        )
    # Efficiency curves whose fractions are not sorted, as the storage model passes them,
    # at the 101 fractions of its table. With four points numpy searches every value from
    # the left: one call for all values gives what a call per value gives. From five points
    # on the search starts at the interval of the value before, and on the curve of seven
    # points some values differ between the two (checked here).
    fractions = np.linspace(0.0, 1.0, 101)
    xp = np.array([0.0, 0.75, 0.25, 1.0])
    fp = np.array([1.0, 1.0, 0.5, 0.5])
    case.call("unsorted efficiency curve", fractions, xp, fp)
    xp7 = np.array([0.22, 0.23, 0.45, 0.85, 0.95, 0.8, 0.85])
    fp7 = np.array([0.63, 0.87, 0.54, 0.53, 0.68, 0.97, 0.55])
    for points, values, depends in ((xp, fp, False), (xp7, fp7, True)):
        each = np.array([np.interp(fraction, points, values) for fraction in fractions])
        if bool(np.any(each != np.interp(fractions, points, values))) != depends:
            raise RuntimeError(f"np.interp over {len(points)} points: the search is not as said")
    case.call("unsorted efficiency curve of seven points", fractions, xp7, fp7)
    case.call("first point NaN", np.linspace(0.0, 1.0, 101), np.array([math.nan, 1.0]), fp[:2])
    # Infinite distances between points: 0 * inf and inf - inf in the slope.
    xp = np.array([-math.inf, 0.0, 1.0, math.inf])
    fp = np.array([1.0, 2.0, 2.0, 3.0])
    case.call("infinite end points", np.array([-1e300, -1.0, 0.0, 0.5, 1.0, 2.0, 1e300]), xp, fp)
    xp = np.array([-math.inf, -math.inf, 0.0, math.inf, math.inf])
    fp = np.array([1.0, 1.0, 2.0, 3.0, 3.0])
    case.call("repeated infinite points", np.array([-1.0, 0.0, 1.0, -math.inf, math.inf]), xp, fp)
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
        # The step underflows to 0: numpy divides the index first.
        (0.0, 5e-324, 4),
        (0.0, 1e-323, 4),
        (-5e-324, 5e-324, 7),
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


def _adversary(n: int, sort: Callable[[int, Callable[[int, int], bool]], None]) -> list[int]:
    """Return McIlroy's adversarial input for a quicksort (``A Killer Adversary``, 1999).

    ``sort(n, less)`` sorts ``n`` positions with ``less``; every value starts as "gas",
    larger than all others, and one of two gas values compared becomes the next smallest.
    The last position stays above all values (for a NaN) if ``sort`` is ``_std_sort``.
    """
    gas = n
    values = [gas] * n
    state = {"solid": 0, "candidate": 0}

    def less(x: int, y: int) -> bool:
        if values[x] == gas and values[y] == gas:
            frozen = x if x == state["candidate"] else y
            values[frozen] = state["solid"]
            state["solid"] += 1
        if values[x] == gas:
            state["candidate"] = x
        elif values[y] == gas:
            state["candidate"] = y
        return values[x] < values[y]

    sort(n, less)
    return values


class _Compared:
    """A position whose ``<`` asks the adversary, for numpy's sort of objects."""

    def __init__(self, position: int, less: Callable[[int, int], bool]) -> None:
        self.position = position
        self.less = less

    def __lt__(self, other: "_Compared") -> bool:
        return self.less(self.position, other.position)

    def __gt__(self, other: "_Compared") -> bool:
        return self.less(other.position, self.position)


def _numpy_object_sort(n: int, less: Callable[[int, int], bool]) -> None:
    np.argsort(np.array([_Compared(i, less) for i in range(n)], dtype=object))


def _std_sort(n: int, less: Callable[[int, int], bool]) -> None:
    """Sort positions with the steps of libstdc++'s ``std::sort``, to drive the adversary.

    The last position is a NaN, larger than every other value. Only the comparisons
    matter here: the recorded results are numpy's.
    """
    nan = n - 1
    arg = list(range(n))

    def lt(a: int, b: int) -> bool:
        if a == nan or b == nan:
            return a != nan
        return less(a, b)

    def introsort(first: int, last: int, depth: int) -> None:
        while last - first > 16:
            if depth == 0:
                arg[first:last] = sorted(arg[first:last], key=_KeyBy(lt))
                return
            depth -= 1
            mid = first + (last - first) // 2
            a, b, c = first + 1, mid, last - 1
            if lt(arg[a], arg[b]):
                m = b if lt(arg[b], arg[c]) else (c if lt(arg[a], arg[c]) else a)
            else:
                m = a if lt(arg[a], arg[c]) else (c if lt(arg[b], arg[c]) else b)
            arg[first], arg[m] = arg[m], arg[first]
            lo, hi = first + 1, last
            while True:
                while lt(arg[lo], arg[first]):
                    lo += 1
                hi -= 1
                while lt(arg[first], arg[hi]):
                    hi -= 1
                if lo >= hi:
                    break
                arg[lo], arg[hi] = arg[hi], arg[lo]
                lo += 1
            introsort(lo, last, depth)
            last = lo

    introsort(0, n, 2 * (n.bit_length() - 1))


class _KeyBy:
    """``functools.cmp_to_key`` of a ``less``."""

    def __init__(self, less: Callable[[int, int], bool]) -> None:
        self.less = less

    def __call__(self, position: int) -> "_KeyOf":
        return _KeyOf(position, self.less)


class _KeyOf:
    def __init__(self, position: int, less: Callable[[int, int], bool]) -> None:
        self.position = position
        self.less = less

    def __lt__(self, other: "_KeyOf") -> bool:
        return self.less(self.position, other.position)


def _argsort_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "numeric/numpy_argsort",
        numpy_argsort,
        "np.argsort with the default kind on an x86-64 processor with AVX2 (numpy's X86_V3 "
        "target): int64 and float64 through x86-simd-sort (bitonic networks up to 256 "
        "values, std::sort past 2 log2(n) levels, std::sort with NaN last for NaN), "
        "datetime64 and bool through numpy's introsort, an object array of str through "
        "the generic introsort. Equal values end where each sort leaves them. Adversarial "
        "inputs (McIlroy) reach the heap sorts of numpy and of std::sort; numpy "
        f"default_rng({SEED + 12}).",
    )
    lengths = (2, 3, 5, 8, 16, 17, 31, 40, 64, 65, 129, 256, 257, 300, 513, 1000)
    for dtype in ("int64", "float64", "datetime64[ns]", "bool", "str"):
        for length in lengths:
            for distinct in (2, 3, 10):
                case.call(
                    f"{dtype}, {length} values of {distinct} kinds",
                    rng.integers(0, distinct, length),
                    dtype,
                )
            mostly = np.where(rng.random(length) < 0.9, 0, rng.integers(-5, 5, length))
            case.call(f"{dtype}, {length} values, nine in ten equal", mostly, dtype)
        swapped = np.sort(rng.integers(0, 10, 300))
        swapped[[100, 101]] = swapped[[101, 100]]
        case.call(f"{dtype}, 300 sorted values with ties, two swapped", swapped, dtype)
        case.call(f"{dtype}, 300 sorted values with ties", np.sort(swapped), dtype)
        # The swap above exchanges equal values; this one exchanges the two values at the
        # boundary of two runs next to the middle, as the sort sees them.
        ordered = np.sort(swapped)
        keys = _argsort_keys(ordered, dtype)
        boundaries = [i for i in range(len(keys) - 1) if keys[i] < keys[i + 1]]
        boundary = min(boundaries, key=lambda i: abs(i - 150))
        crossed = ordered.copy()
        crossed[[boundary, boundary + 1]] = crossed[[boundary + 1, boundary]]
        turned = _argsort_keys(crossed, dtype)
        if not turned[boundary] > turned[boundary + 1]:
            raise ValueError(f"the swap at {boundary} of {dtype} keys is no inversion")
        case.call(
            f"{dtype}, 300 sorted values with ties, two of different runs at {boundary} swapped",
            crossed,
            dtype,
        )
    for length in (17, 40, 300):
        zeros = rng.choice(np.array([0.0, -0.0, 1.0]), length)
        case.call(f"float64, {length} zeros of both signs and ones", zeros, "float64")
        nans = rng.choice(np.array([0.0, 1.0, 2.0, math.nan]), length)
        case.call(f"float64, {length} values with NaN", nans, "float64")
    for length in (5, 40, 300):
        top = rng.choice(np.array([np.iinfo(np.int64).max, 1, -(2**63)]), length)
        case.call(f"int64, {length} values with the largest int64", top, "int64")
        inf = rng.choice(np.array([math.inf, 1.0, -math.inf]), length)
        case.call(f"float64, {length} values with infinities", inf, "float64")
    for length in (100, 600):
        values = _adversary(length, _numpy_object_sort)
        for dtype in ("datetime64[ns]", "str"):
            for tie in (1, 2):
                case.call(
                    f"{dtype}, McIlroy's input of {length} for numpy's sort, halved {tie - 1} times",
                    np.array(values) // tie,
                    dtype,
                )
        values = _adversary(length, _std_sort)
        for tie in (1, 2, 4):
            adversarial = np.array(values, dtype=float) // tie
            adversarial[-1] = math.nan
            case.call(
                f"float64, McIlroy's input of {length} for std::sort, a NaN, ties of {tie}",
                adversarial,
                "float64",
            )
    return [case]


def _partition_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "numeric/numpy_partition",
        numpy_partition,
        "np.partition with two or more kth (as np.median and np.quantile call it) moves "
        "the values like numpy's introselect: which of two equal zeros ends at a kth "
        "follows its swaps.",
    )
    case.call("empty", np.zeros(0), [0, -1])
    case.call("one value", np.array([-0.0]), [0, -1])
    case.call("kth out of bounds", np.array([1.0, 2.0]), [0, 2])
    case.call("negative kth out of bounds", np.array([1.0, 2.0]), [0, -3])
    case.call("zeros of both signs", np.array([0.0, -0.0, 0.0, -0.0]), [1, 2, -1])
    case.call(
        "NaN and infinities", np.array([math.nan, 1.0, -math.inf, math.inf, -0.0]), [1, 2, -1]
    )
    for length in (2, 3, 4, 5, 6, 7, 8, 9, 10, 15, 16, 17, 31, 64, 129, 300, 1000):
        middle = length // 2
        previous = int(rng.integers(0, length - 1))
        patterns = {
            "median": [middle - 1, middle, -1] if length % 2 == 0 else [middle, -1],
            "quantile": sorted({0, length - 1, previous, previous + 1}),
            "several": [int(i) for i in rng.integers(-length, length, 4)],
        }
        for label, kth in patterns.items():
            case.call(f"length {length}, {label} kth", _with_ties(rng, length), kth)
    for length in (17, 300, 1000):
        ramp = np.arange(length, dtype=np.float64)
        for label, values in (
            ("ascending", ramp),
            ("descending", ramp[::-1].copy()),
            ("organ pipe", np.concatenate((ramp[: length // 2], ramp[length // 2 :: -1]))[:length]),
            ("all -0.0 and 0.0 alternating", np.where(ramp % 2 == 0, 0.0, -0.0)),
        ):
            case.call(f"{label}, length {length}", values, [length // 2 - 1, length // 2, -1])
    return [case]


def _reduceat_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "numeric/numpy_add_reduceat",
        numpy_add_reduceat,
        "np.add.reduceat copies the first value of each segment and adds the pairwise sum "
        "of the others to it; a segment that does not end after its start is its first "
        "value.",
    )
    case.call("no indices", np.array([1.0, 2.0]), [])
    case.call("zeros of both signs", np.array([-0.0, -0.0, 0.0, -0.0, -0.0]), [0, 2, 3])
    case.call("NaN and infinities", np.array([math.nan, 1.0, math.inf, -math.inf, 2.0]), [0, 1, 2])
    case.call("indices not increasing", np.array([1.0, 2.0, 4.0, 8.0]), [2, 1, 1, 3])
    case.call("index out of bounds", np.array([1.0, 2.0, 3.0]), [0, 5])
    case.call("negative index", np.array([1.0, 2.0, 3.0]), [0, -1])
    case.call("empty values", np.zeros(0), [0])
    for length in (8, 9, 17, 130, 300, 1000):
        values = rng.standard_normal(length) * 10.0 ** rng.integers(-12, 13, length)
        segments = sorted({0, *(int(i) for i in rng.integers(0, length, 4))})
        case.call(f"length {length}, {len(segments)} segments", values, segments)
        case.call(f"length {length}, one segment", values, [0])
    return [case]


def _reduce_axis_cases(rng: np.random.Generator) -> list[Case]:
    case = Case(
        "numeric/numpy_reduce_axis",
        numpy_reduce_axis,
        "add, maximum, minimum, fmax and fmin reduced along one axis of two-dimensional "
        "float64 arrays in C and Fortran order, views with a step of either sign and their "
        "transposes. numpy walks the axis with the smaller stride innermost: reduced there, "
        "each result is the reduction of a one-dimensional array (pairwise for add, the "
        "vector or the strided loop for the others); reduced in the outer axis, the rows are "
        "combined one after the other, for add from 0.0. An axis of one element is dropped. "
        "The values hold 1e16, 1 and -1e16 (whose sum shows the order), zeros of both signs "
        "and NaN.",
    )
    ordered = np.array([1e16, 1.0, -1e16] + [1.0] * 9)
    signed = np.array([-0.0, 0.0, -0.0, -0.0, 0.0, 0.0, -0.0, 0.0, -0.0, 0.0, 0.0, -0.0])
    holes = np.array([np.nan, 1.0, np.nan, -0.0, 2.0, np.nan, np.nan, 0.0, 3.0, np.nan, 1.0, 0.0])
    bases = {
        "ordered": np.tile(ordered, (12, 1)).T.copy(),
        "signed": np.add.outer(signed, np.zeros(12)) * np.sign(rng.standard_normal((12, 12))),
        "holes": np.add.outer(holes, np.zeros(12)),
        "rough": rng.standard_normal((12, 12)) * 10.0 ** rng.integers(-8, 9, (12, 12)),
    }
    bases["holes"][:, 3] = np.nan
    bases["holes"][7, :] = np.nan
    views: dict[str, Callable[[np.ndarray], np.ndarray]] = {
        "C order": lambda a: a,
        "Fortran order": np.asfortranarray,
        "transposed": lambda a: a.T,
        "every second row": lambda a: a[::2],
        "rows reversed": lambda a: a[::-1],
        "every second column": lambda a: a[:, ::2],
        "every third row, transposed": lambda a: a[::3].T,
        "one row": lambda a: a[3:4],
        "one column": lambda a: a[:, 5:6],
        "one row, transposed": lambda a: a[3:4].T,
        "8 x 3": lambda a: a[:8, :3],
        "8 x 3, transposed": lambda a: a[:8, :3].T,
        "6 x 2 of Fortran order": lambda a: np.asfortranarray(a[:6, :2]),
        # Zero strides decide nothing in numpy's order of the axes: axis 1 stays inner.
        "the first row broadcast": lambda a: np.broadcast_to(a[:1], a.shape),
        "the first column broadcast": lambda a: np.broadcast_to(a[:, :1], a.shape),
    }
    for (base, values), (view, make) in itertools.product(bases.items(), views.items()):
        array = make(values)
        for axis in (0, 1):
            for ufunc in ("add", "maximum", "minimum", "fmax", "fmin"):
                case.call(f"{base}, {view}, axis {axis}, {ufunc}", array, axis, ufunc)
    zeros = np.where(rng.random((80, 7)) < 0.5, -0.0, 0.0)
    for view, array in (
        ("C order", zeros),
        ("Fortran order", np.asfortranarray(zeros)),
        ("every second row of Fortran order", np.asfortranarray(zeros)[::2]),
    ):
        for axis, ufunc in itertools.product((0, 1), ("maximum", "minimum", "fmax", "fmin")):
            case.call(f"80 x 7 zeros, {view}, axis {axis}, {ufunc}", array, axis, ufunc)
    row = np.broadcast_to([1e16, 1.0, -1e16, 1.0, 1.0, 1.0, 1.0, 1.0], (2, 8))
    case.call("a row of 8 broadcast to 2 rows, axis 1, add", row, 1, "add")
    case.call("a row of 8 broadcast to 2 rows, transposed, axis 0, add", row.T, 0, "add")
    # numpy's strided loop keeps eight running results: of zeros of different sign they
    # keep the first; combining them, the first value and the rest take the second.
    for length in (9, 17, 25):
        for place in range(length):
            row = np.zeros(length)
            row[place] = -0.0
            for view, array in (
                ("a view of step 2", np.repeat(np.tile(row, (2, 1)), 2, axis=1)[:, ::2]),
                ("reversed", np.tile(row[::-1], (2, 1))[:, ::-1]),
            ):
                for ufunc in ("fmax", "fmin"):
                    label = f"two rows of {length} zeros, -0.0 at {place}, {view}, {ufunc}"
                    case.call(label, array, 1, ufunc)
    for label, empty in (("no rows", np.zeros((0, 3))), ("no columns", np.zeros((3, 0)))):
        for ufunc in ("add", "maximum", "fmax"):
            case.call(f"{label}, axis 0, {ufunc}", empty, 0, ufunc)
    # numpy raises for an empty reduced axis before it looks at the kept one.
    for shape in ((0, 0), (0, 3), (3, 0)):
        for axis in (0, 1):
            for ufunc in ("add", "maximum", "minimum", "fmax", "fmin"):
                case.call(f"shape {shape}, axis {axis}, {ufunc}", np.zeros(shape), axis, ufunc)
    return [case]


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


def _signalling_nans() -> np.ndarray:
    """Return signalling NaNs of both signs and a quiet one, which only an array can hold."""
    bits = (0x7FF0000000000001, 0xFFF0000000000001, 0x7FF4000000000000, 0x7FF8000000000000)
    return np.array(bits, dtype=np.uint64).view(np.float64).copy()


def _compiler_pow_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    # Search inputs where the replaced call shows, like the squares and roots above.
    candidates = (np.abs(_wide(rng, 200_000)) + 1e-12).tolist()
    reciprocals = [x for x in candidates if x**-1.0 != 1.0 / x][:48]
    if len(reciprocals) < 48:
        raise ValueError("pow(x, -1) of this C library is 1 / x: the case shows nothing")
    case = Case(
        "numeric/njit_pow_float_literals_replaced",
        njit_pow_float_literals,
        "** in compiled code with a float constant as exponent, for the bases where the "
        "calls that the compiler replaces differ from pow(): x ** -1.0 is 1.0 / x, and "
        "x ** 0.0 is 1.0 also for a signalling NaN.",
    )
    case.sweep("values where the reciprocal shows", ("x",), np.array(reciprocals))
    case.sweep("signalling NaN", ("x",), _signalling_nans())
    cases.append(case)

    # Exponents up to 16: Python raises where 2**62 to a larger one overflows.
    exponents = rng.uniform(-16.0, 16.0, 400_000).tolist()
    shows: list[float] = []
    for name, log2 in (
        ("two", 1),
        ("four", 2),
        ("eight", 3),
        ("half", -1),
        ("quarter", -2),
        ("two_pow_62", 62),
        ("two_pow_minus_62", -62),
    ):
        base = _POW_BASES[name]
        found = [y for y in exponents if base**y != math.exp2(log2 * y)][:24]
        if len(found) < 24:
            raise ValueError(f"pow({base}, y) of this C library is exp2: the case shows nothing")
        shows.extend(found)
    case = Case(
        "numeric/njit_pow_float_bases",
        njit_pow_float_bases,
        "** in compiled code with a float constant as base: the compiler replaces pow() "
        "for the base 1.0 (the result is 1.0) and for powers of two from 2**-62 to 2**62 "
        "(exp2(n * y)); other bases, 2**63 and 2**-63 among them, are pow(). The exponents "
        f"are those where pow() and exp2() differ, of numpy default_rng({SEED + 4}).",
    )
    case.sweep("exponents where exp2 shows", ("y",), np.array(shows))
    case.sweep("signalling NaN", ("y",), _signalling_nans())
    case.sweep("special exponents", ("y",), np.array(_FLOATS))
    case.sweep("whole exponents", ("y",), np.arange(-70.0, 71.0, 7.0))
    cases.append(case)

    # The comparison of a case takes every NaN for every other one. These two cases tell
    # them apart: by the bits, and by a result that depends on the kind of NaN.
    nans = (
        0x7FF8000000000000,
        0xFFF8000000000000,
        0x7FF0000000000001,
        0xFFF0000000000001,
        0x7FF8000000000123,
        0xFFF4000000000456,
    )
    others = np.array([0.0, -0.0, math.inf, -math.inf, 1.0, -1.0, 2.5, -2.5, 0.5, 5e-324])
    case = Case(
        "numeric/njit_pow_bits",
        njit_pow_bits,
        "The bits of ** in compiled code with a float constant as exponent and as base, "
        "for NaNs of both signs, quiet and signalling, with and without a payload. x ** 1.0 "
        "is x itself (a signalling NaN stays one), and 0.5 ** y is exp2(-y), which turns "
        "the sign of a NaN around; the other powers of two are exp2(y * n), which keeps it.",
    )
    case.sweep("NaNs", ("v",), np.array(nans, dtype=np.uint64).view(np.float64).copy())
    case.sweep("zeros, infinities and other values", ("v",), others)
    cases.append(case)
    case = Case(
        "numeric/njit_pow_one_then",
        njit_pow_one_then,
        "(x ** 1.0) ** y in compiled code with y in a variable: x ** 1.0 is x itself, so a "
        "signalling NaN reaches the second power, which is NaN also for y = 0.0. pow(x, 1.0) "
        "would make the NaN quiet, and a quiet NaN to the power of 0.0 is 1.0.",
    )
    for y in (0.0, -0.0, 1.0, 2.5):
        case.sweep(f"exponent {y!r}", ("x",), np.concatenate([_signalling_nans(), others]), y)
    cases.append(case)

    a, b = _pairs(_FLOATS)
    case = Case(
        "numeric/njit_select_smaller",
        njit_select_smaller,
        "The conditional expression a if a < b else b of compiled code next to min(a, b): "
        "for equal values (zeros of both signs) and for a NaN the expression returns b, "
        "min returns a.",
    )
    case.sweep("special pairs", ("a", "b"), a, b)
    cases.append(case)
    return cases


def _divmod_cases() -> list[Case]:
    cases = []
    for function, text in (
        (
            python_divmod,
            "divmod of Python floats and of Python ints: the results of // and %, and for a "
            "divisor of 0 a message of its own for floats.",
        ),
        (
            njit_divmod,
            "divmod of floats and of ints in compiled code: the results of // and %, and for "
            "a divisor of 0 messages that are neither Python's nor those of // in compiled "
            "code.",
        ),
    ):
        case = Case(f"numeric/{function.__name__}", function, text)
        pairs: list[tuple[Any, Any]] = [
            (7.5, 2.0),
            (-7.5, 2.0),
            (7.5, -2.0),
            (1.0, 0.1),
            (6.0, -3.0),
            (-0.0, 3.0),
            (5.0, math.inf),
            (-5.0, math.inf),
            (math.inf, 2.0),
            (math.nan, 1.0),
            (1.0, 0.0),
            (1.0, -0.0),
            (0.0, 0.0),
            (7, 2),
            (-7, 2),
            (7, -2),
            (0, 5),
            (2**63 - 1, -3),
            (1, 0),
            (0, 0),
        ]
        if function is njit_divmod:
            # The quotient 2**63 does not fit: compiled code returns (0, 0).
            pairs.append((-(2**63), -1))
        for a, b in pairs:
            case.call(f"{type(a).__name__} divmod({a!r}, {b!r})", a, b)
        cases.append(case)
    return cases


def _pooled(rng: np.random.Generator, shape: Any, dtype: Any) -> np.ndarray:
    """Return random draws from 16 values of very different magnitude.

    The order of a sum shows in them like in random values, and a case file stays small.
    """
    if np.dtype(dtype).kind == "f":
        pool = (rng.standard_normal(16) * 2.0 ** rng.integers(-20, 20, 16)).astype(dtype)
    else:
        pool = (rng.integers(-(2**62), 2**62, 16) >> rng.integers(0, 60, 16)).astype(dtype)
    return np.asarray(rng.choice(pool, shape))


def _chunked(rng: np.random.Generator, length: int, dtype: Any) -> np.ndarray:
    """Return pooled values whose sum in chunks of 8192 is not their sum in one piece.

    Up to 8192 values there is one chunk, and the two chunks of 16384 values are the two
    halves of the sum in one piece: those lengths cannot show it.
    """
    for _ in range(100):
        values = _pooled(rng, length, dtype)
        whole = float(values.astype(np.float64).sum())
        if length <= 8192 or length == 16384 or whole != numpy_sum_converted(values):
            return values
    raise ValueError(f"{np.dtype(dtype).name}, length {length}: the chunks do not show")


def _converted_sum_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    lengths = {
        np.float32: (0, 1, 9, 300, 8191, 8192, 8193, 8200, 9000, 16384, 16385, 20000),
        np.int64: (0, 9, 8192, 8193, 9000, 20000),
    }
    case = Case(
        "numeric/numpy_sum_converted",
        numpy_sum_converted,
        "A sum that converts its input to float64 (float32 and int64 arrays with "
        "dtype=np.float64) goes through numpy's buffer: in pairs of blocks within chunks of "
        "8192 values, the chunks from left to right. Lengths around the chunk size; values "
        f"of numpy default_rng({SEED + 5}).",
    )
    for dtype in (np.float32, np.int64):
        for length in lengths[dtype]:
            case.call(f"{dtype.__name__}, length {length}", _chunked(rng, length, dtype))
    # 1e16 and -1e16 fall into the first chunk and cancel there; in one pairwise sum over
    # all values the 1.0 is lost.
    cancelling = np.zeros(9000, dtype=np.float32)
    cancelling[[5085, 7710, 8943]] = (1e16, -1e16, 1.0)
    case.call("float32, cancellation within the first chunk", cancelling)
    case.call("float32, negative zero", np.array([-0.0], dtype=np.float32))
    cases.append(case)
    case = Case(
        "numeric/numpy_mean_converted",
        numpy_mean_converted,
        "np.mean of an int64 array converts to float64 on the way: the buffered sum of "
        "numpy_sum_converted divided by the length.",
    )
    for length in (1, 3, 300, 8193, 9000, 20000):
        case.call(f"length {length}", _chunked(rng, length, np.int64))
    case.call("cancellation within the first chunk", cancelling.astype(np.int64))
    cases.append(case)
    case = Case(
        "numeric/numpy_sum_axis_converted",
        numpy_sum_axis_converted,
        "Sums of two dimensions of float32 with dtype=np.float64, in C order. Along the "
        "rows each row is summed in chunks of 8192 values that start again in every row; "
        "across the rows numpy adds row by row as without a conversion, but an array of "
        "one column in chunks; without an axis all values in chunks.",
    )
    # A result along an axis is as long as the other axis: wide arrays along the rows only.
    # The last entry names the axes whose sum must differ from that of float64 values.
    shapes: tuple[tuple[int, int, tuple[Optional[int], ...], tuple[Optional[int], ...]], ...] = (
        (2, 8200, (1, None), (1, None)),
        (3, 9000, (1,), (1,)),
        (5, 3000, (1, None), (None,)),
        (9000, 3, (0, None), (None,)),
        (9000, 1, (0, None), (0, None)),
        (300, 3, (0, 1, None), ()),
        (2, 0, (0, 1, None), ()),
    )
    for rows, columns, axes, shows in shapes:
        for _ in range(100):
            values = _pooled(rng, (rows, columns), np.float32)
            wide = values.astype(np.float64)
            if all(
                not np.array_equal(wide.sum(axis=axis), numpy_sum_axis_converted(values, axis))
                for axis in shows
            ):
                break
        else:
            raise ValueError(f"{rows}x{columns}: the chunks do not show")
        for axis in axes:
            case.call(f"{rows}x{columns} axis {axis}", values, axis)
    cases.append(case)
    return cases


# Views that numpy sums without an axis, by label: the element type, the shape of the
# array the view is taken of, the view, and whether its sum must differ from that of a
# copy in C order. numpy walks the memory, the axis with the smallest stride innermost,
# and joins axes that one stride walks. The sum differs if several strides are left
# after that (numpy then adds in chunks of rows), or if one stride walks the elements in
# another order than the index (Fortran order).
_View = Callable[[np.ndarray], np.ndarray]
_SUM_VIEWS: tuple[tuple[str, Any, tuple[int, ...], _View, bool], ...] = (
    ("float32, every second of 6001 columns", np.float32, (5, 6001), lambda a: a[:, ::2], True),
    (
        "float32, rows backwards, every third column",
        np.float32,
        (3, 9001),
        lambda a: a[::-1, ::3],
        True,
    ),
    ("float32, transposed, every second row", np.float32, (4000, 6), lambda a: a[::2].T, True),
    (
        "int64, three dimensions, every second row",
        np.int64,
        (4, 30, 200),
        lambda a: a[:, ::2],
        True,
    ),
    ("float32, rows longer than the buffer", np.float32, (3, 20000), lambda a: a[::2, ::2], True),
    (
        "float32, one row three times",
        np.float32,
        (5000,),
        lambda a: np.broadcast_to(a, (3, 5000)),
        True,
    ),
    ("uint64, columns backwards", np.uint64, (3, 4000), lambda a: a[:, ::-1], True),
    ("float32, Fortran order", np.float32, (3, 5000), np.asfortranarray, True),
    (
        "float32, four dimensions, transposed, with steps",
        np.float32,
        (6, 5, 40, 30),
        lambda a: a.transpose(2, 0, 3, 1)[::-2, :, ::3],
        True,
    ),
    (
        "int64, an axis of one element that is broadcast",
        np.int64,
        (120, 120),
        lambda a: np.broadcast_to(a[:, None, ::2], (120, 4, 60)),
        True,
    ),
    (
        "float32, three dimensions in Fortran order, every second plane",
        np.float32,
        (8, 50, 60),
        lambda a: np.asfortranarray(a)[::2],
        True,
    ),
    # One stride in the order of the index: the stride of the columns arrives at the next
    # row after 3000 of them.
    ("float32, every second of 6000 columns", np.float32, (5, 6000), lambda a: a[:, ::2], False),
    ("float32, C order", np.float32, (3, 5000), lambda a: a, False),
    ("int64, one dimension, every third value", np.int64, (27000,), lambda a: a[::3], False),
)

_FLOAT64_SUM_VIEWS: tuple[tuple[str, tuple[int, ...], _View, bool], ...] = (
    ("every second row, rows of 4095", (6, 4095), lambda a: a[::2], True),
    ("every second row, rows of 4096", (6, 4096), lambda a: a[::2], True),
    ("every second row, rows of 4097", (6, 4097), lambda a: a[::2], True),
    ("every second of 10001 columns", (3, 10001), lambda a: a[:, ::2], True),
    ("transposed, every second row", (4000, 6), lambda a: a[::2].T, True),
    ("three dimensions, every second row", (4, 30, 200), lambda a: a[:, ::2], True),
    ("one row three times", (5000,), lambda a: np.broadcast_to(a, (3, 5000)), True),
    ("Fortran order", (3, 5000), np.asfortranarray, True),
    (
        "four dimensions, transposed, with steps",
        (6, 5, 40, 30),
        lambda a: a.transpose(2, 0, 3, 1)[::-2, :, ::3],
        True,
    ),
    (
        "an axis of one element that is broadcast",
        (120, 120),
        lambda a: np.broadcast_to(a[:, None, ::2], (120, 4, 60)),
        True,
    ),
    (
        "three dimensions in Fortran order, planes backwards, every second column",
        (8, 50, 60),
        lambda a: np.asfortranarray(a)[::-1, :, ::2],
        True,
    ),
    ("every second of 10000 columns", (3, 10000), lambda a: a[:, ::2], False),
    ("one dimension, every third value", (27000,), lambda a: a[::3], False),
)


def _call_without_elements(case: Case, label: str, values: np.ndarray) -> None:
    """Record the sum and the mean of an array without elements.

    numpy warns about the mean of nothing (it is NaN); the warning is not shown.
    """
    if values.size:
        raise ValueError(f"{label}: the array has elements")
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", RuntimeWarning)
        case.call(label, values)


def _layout_sum_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    # The values of the arrays with an axis of one element, apart from those of the
    # other calls.
    channels = np.random.default_rng(SEED + 8)
    case = Case(
        "numeric/numpy_sum_converted_nd",
        numpy_sum_converted_nd,
        "Sums and means with dtype=np.float64 of float32, int64 and uint64 arrays of "
        "several dimensions without an axis, in layouts whose sum is not that of a copy in "
        "C order. numpy walks the memory, the axis with the smallest stride innermost, and "
        "joins axes that one stride walks. Fortran order is then one stride over the "
        "elements in another order than the index. Where several strides are left (gaps "
        "between the rows or columns, a transposed view of such, a broadcast row) numpy "
        "fills its buffer with whole rows, so the chunks of its sum are not the 8192 "
        "values of an array that one stride walks. The first three calls hold three values "
        "whose sum depends on the chunks: for float32 and int64 2**60 and -2**60 cancel "
        "before the 1 is added only if rows 0 and 1 are one chunk; the uint64 values "
        "2**60, 128 and 128 are all positive and round, each 128 is lost when it is added "
        "to 2**60 on its own and kept when the two are added first. The other calls hold "
        f"values of numpy default_rng({SEED + 7}) whose sum differs from that of a copy in "
        'C order, except for "float32, every second of 6000 columns", "float32, C order" '
        'and "int64, one dimension, every third value", which one stride walks in the '
        "order of the index, and for the calls that follow them: arrays without elements "
        "(sum 0.0, mean NaN) and an axis of one element whose stride numpy does not read "
        "(the sum of this one is that of the copy with and without that stride).",
    )
    # 2**60 and -2**60 cancel before the 1 is added only if rows 0 and 1 are one chunk.
    # 2**60 + 128 is halfway to the next float64 and rounds back to 2**60.
    for dtype, places, triple, what in (
        (np.float32, (4276, 4506, 4600), (2**60, -(2**60), 1), "cancel"),
        (np.int64, (9470, 9207, 9959), (2**60, -(2**60), 1), "cancel"),
        (np.uint64, (7217, 4095, 712), (2**60, 128, 128), "round"),
    ):
        gapped = np.zeros((6, 4095), dtype=dtype)[::2]
        gapped.flat[list(places)] = triple
        if numpy_sum_converted_nd(gapped) == numpy_sum_converted_nd(gapped.copy()):
            raise ValueError(f"{dtype.__name__}: the gaps between the rows do not show")
        case.call(f"{dtype.__name__}, every second row, three values that {what}", gapped)
    for label, dtype, shape, view, gapped_layout in _SUM_VIEWS:
        for _ in range(100):
            values = view(_pooled(rng, shape, dtype))
            copy = np.ascontiguousarray(values)
            differs = numpy_sum_converted_nd(values)["sum"] != numpy_sum_converted_nd(copy)["sum"]
            if differs == gapped_layout:
                break
        else:
            raise ValueError(f"{label}: the sum is not as the layout says")
        case.call(label, values)
    for label, empty in (
        ("float32, no rows", np.zeros((0, 5), dtype=np.float32)),
        ("int64, no columns, every second row", np.zeros((6, 0), dtype=np.int64)[::2]),
        ("uint64, three dimensions, none in the middle", np.zeros((2, 0, 3), dtype=np.uint64)),
    ):
        _call_without_elements(case, label, empty)
    # One of two channels: 3000 columns, 16 bytes apart, arrive at the next row.
    case.call(
        "float32, an axis of one element with a stride of its own",
        _pooled(channels, (3, 3000, 2), np.float32)[:, :, 1:],
    )
    cases.append(case)
    case = Case(
        "numeric/numpy_sum_nd",
        numpy_sum_nd,
        "Sums and means of float64 arrays of several dimensions without an axis, in layouts "
        "whose sum is not that of a copy in C order. numpy walks the memory, the axis with "
        "the smallest stride innermost, and joins axes that one stride walks. Fortran order "
        "is then one stride over the elements in another order than the index. Where "
        "several strides are left (gaps between the rows or columns, a transposed view of "
        "such, a broadcast row), numpy copies through its buffer if the rows that are left "
        "are short (up to 4096 values), in chunks of whole rows, and adds row by row "
        f"otherwise. Values of numpy default_rng({SEED + 7}) whose sum differs from that of "
        'a copy in C order, except for "every second of 10000 columns" and "one dimension, '
        'every third value", which one stride walks in the order of the index. The call '
        '"two rows with a gap, added as one chunk" holds two rows with a gap: a chunk of '
        "both rows fills the buffer as well as one row does for one stride, and numpy takes "
        "the larger chunk, so the sum is that of the copy and not the sum row by row. The "
        'call "windows of three values that overlap" holds two axes of one stride: numpy '
        "keeps the order of the axes and adds window after window. The calls after it: "
        "arrays without elements (sum 0.0, mean NaN), and an axis of one element whose "
        "stride numpy does not read. Without that stride one stride walks the 9000 values "
        "and their sum is that of the copy; with it they would be added in chunks of 8192, "
        "which gives another sum.",
    )
    for label, shape, view, gapped_layout in _FLOAT64_SUM_VIEWS:
        for _ in range(100):
            values = view(_pooled(rng, shape, np.float64))
            copy = np.ascontiguousarray(values)
            differs = numpy_sum_nd(values)["sum"] != numpy_sum_nd(copy)["sum"]
            if differs == gapped_layout:
                break
        else:
            raise ValueError(f"{label}: the sum is not as the layout says")
        case.call(label, values)
    for _ in range(100):
        values = _pooled(rng, (4, 100), np.float64)[::2]
        row_by_row = float(values[0].sum()) + float(values[1].sum())
        if numpy_sum_nd(values)["sum"] != row_by_row:
            break
    else:
        raise ValueError("two rows with a gap: the sum is the sum row by row")
    case.call("two rows with a gap, added as one chunk", values)
    for _ in range(100):
        values = np.lib.stride_tricks.sliding_window_view(_pooled(rng, (300,), np.float64), 3)
        if numpy_sum_nd(values)["sum"] != float(np.ascontiguousarray(values.T).sum()):
            break
    else:
        raise ValueError("windows that overlap: the sum is that of the transposed copy")
    case.call("windows of three values that overlap", values)
    for label, empty in (
        ("no rows", np.zeros((0, 5))),
        ("no columns, every second row", np.zeros((6, 0))[::2]),
        ("three dimensions, none in the middle", np.zeros((2, 0, 3))),
    ):
        _call_without_elements(case, label, empty)
    # One of two channels: 3000 columns, 16 bytes apart, arrive at the next row. The
    # stride of the channel (8 bytes) is the smallest one and belongs to no step.
    for _ in range(100):
        values = _pooled(channels, (3, 3000, 2), np.float64)[:, :, 1:]
        flat = np.ascontiguousarray(values).reshape(-1)
        chunked = float(flat[:8192].sum()) + float(flat[8192:].sum())
        if numpy_sum_nd(values)["sum"] != chunked:
            break
    else:
        raise ValueError("an axis of one element: the sum is that of chunks of 8192")
    if values.strides != (48000, 16, 8) or numpy_sum_nd(values)["sum"] != float(flat.sum()):
        raise ValueError("an axis of one element: the layout is not the one described")
    case.call("an axis of one element with a stride of its own", values)
    cases.append(case)
    return cases


def _broadcast_loop_cases(rng: np.random.Generator) -> list[Case]:
    cases = []
    candidates = (np.abs(_wide(rng, 200_000)) + 1e-12).tolist()
    squares = [x for x in candidates if x**2.0 != x * x][:48]
    if len(squares) < 48:
        raise ValueError("pow() of this C library is x * x: the case shows nothing")
    case = Case(
        "numeric/numpy_power_broadcast",
        numpy_power_broadcast,
        "np.power takes its loop for a scalar exponent (x * x for 2) whenever the exponent "
        "reaches the loop as a constant: an array of one element next to a longer base, an "
        "array without a dimension, a broadcast view. An exponent array of the length of "
        "the base, one element each, and a base broadcast against the exponents are "
        "pow(). The values are those where pow(x, 2) is not x * x.",
    )
    case.sweep("values where pow shows", ("x",), np.array(squares))
    cases.append(case)
    x = np.array([-0.0, 0.0, math.nan, -1.0, 2.0, 0.5, math.inf, -math.inf, 1.0, 5e-324])
    case = Case(
        "numeric/numpy_clip_broadcast",
        numpy_clip_broadcast,
        "np.clip takes its loop for constant bounds (a zero keeps its sign) only if both "
        "bounds reach the loop as constants: arrays of one element next to a longer x, "
        "arrays without a dimension, numpy scalars. With one bound of the length of x, or "
        "one element each, it is np.minimum(np.maximum(x, low), high), where the bound "
        "wins over a zero of the other sign.",
    )
    for label, low, high in (
        ("ordered", 0.0, 1.0),
        ("negative zero low", -0.0, 1.0),
        ("negative zero high", -1.0, -0.0),
        ("positive zero high", -1.0, 0.0),
        ("reversed", 1.0, 0.0),
        ("nan low", math.nan, 1.0),
        ("nan high", 0.0, math.nan),
    ):
        case.call(label, x, low, high)
    cases.append(case)
    case = Case(
        "numeric/numpy_linspace_arrays",
        numpy_linspace_arrays,
        "np.linspace with arrays as ends: one column per pair of ends. If the step of any "
        "column is 0 (equal ends or an underflow), numpy computes all columns by dividing "
        "the index first, which changes the last bit of the other columns. An end of one "
        "element is broadcast to the columns of the other end; ends of other lengths that "
        "differ raise, with the shape of the stop first and a space at the end of the "
        "message.",
    )
    for label, start, stop, num in (
        ("no step is zero", [0.0, 0.0], [10.0, 7.0], 4),
        ("one column underflows", [0.0, 0.0], [10.0, 5e-324], 4),
        ("one column has equal ends", [0.0, 1.0], [10.0, 1.0], 4),
        ("three columns, 50 values", [-3.3, 0.1, 1234.5], [7.7, 0.9, 98765.4321], 50),
        ("three columns, one constant", [-3.3, 0.1, 5.0], [7.7, 0.9, 5.0], 50),
        ("the stop is set", [-9.02484578545664, 3.047382231759755], [9.983522301301427, -5.3], 5),
        ("two values", [0.0, 2.0], [1.0, -1.0], 2),
        ("one value", [0.5, 2.0], [1.0, -1.0], 1),
        ("no value", [0.5, 2.0], [1.0, -1.0], 0),
        # Ends of different lengths: the end of one element is that of every column.
        ("one start for two stops", [0.0], [1.0, 2.0], 3),
        ("two starts for one stop", [0.0, 1.0], [1.0], 4),
        ("one start for two stops, one step is zero", [5e-324], [10.0, 5e-324], 4),
        ("one start and one stop", [0.25], [7.7], 4),
        ("one start for no stop", [0.25], [], 4),
        # Ends that cannot be broadcast: numpy names the stop first.
        ("two starts for three stops", [0.0, 1.0], [1.0, 2.0, 3.0], 3),
        ("three starts for two stops", [0.0, 1.0, 2.0], [1.0, 2.0], 3),
    ):
        case.call(label, np.array(start), np.array(stop), num)
    cases.append(case)
    masks = rng.integers(0, 2, (6, 300)).astype(np.uint8)
    masks[0] = 255
    case = Case(
        "numeric/numpy_uint8_types",
        numpy_uint8_types,
        "A uint8 array (the validity masks of optimization/search/actions.py) stays uint8 "
        "and wraps with itself and with a Python int, but its sum and cumsum are uint64 "
        "and its mean is float64.",
    )
    case.call("masks of 0 and 1 and a row of 255", masks)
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
        _interp_any_points_cases(),
        *_sum_cases(rng),
        *_linspace_and_clip_cases(),
        *_python_sum_and_pow_cases(rng),
        *_reduction_and_order_cases(rng),
        # Cases added later draw from their own generator: the cases above keep their values.
        *_zero_division_cases(),
        *_max_min_layout_cases(np.random.default_rng(SEED + 1)),
        *_clip_and_search_cases(np.random.default_rng(SEED + 2)),
        *_narrow_type_cases(),
        *_compiler_pow_cases(np.random.default_rng(SEED + 4)),
        *_divmod_cases(),
        *_converted_sum_cases(np.random.default_rng(SEED + 5)),
        *_broadcast_loop_cases(np.random.default_rng(SEED + 6)),
        *_layout_sum_cases(np.random.default_rng(SEED + 7)),
        *_partition_cases(np.random.default_rng(SEED + 9)),
        *_reduceat_cases(np.random.default_rng(SEED + 10)),
        *_reduce_axis_cases(np.random.default_rng(SEED + 11)),
        *_argsort_cases(np.random.default_rng(SEED + 12)),
    ]
