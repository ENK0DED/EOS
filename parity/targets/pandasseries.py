"""Golden cases of ``pandas.Series`` as the reference uses it (``rust/crates/eos-pandas``).

pandas 3.1.1 with numpy 2.4.6, without bottleneck, numexpr and pyarrow, as the reference
environment holds it. A case holds no pandas object, so every recorded function takes and
returns the plain forms of ``parity/pandascodec.py`` and does one pandas call in between.

The inputs are the kinds of data the reference feeds pandas: float64 values with NaN in
the middle and at the ends, all NaN, empty, one value, duplicate and unsorted labels,
values of very different magnitude (to pin the order of a sum), negative zero, infinities,
int64 and bool values, and labels of int64, str and datetime64 dtype. Random values come
from ``np.random.default_rng([SEED, stream])`` and use all bits of a double.
"""

import operator
from collections.abc import Callable
from typing import Any, Optional

import numpy as np
import pandas as pd

from parity.case import Case
from parity.pandascodec import decode, encode, series

SEED = 20261212

_OPERATORS: dict[str, Callable[[Any, Any], Any]] = {
    "+": operator.add,
    "-": operator.sub,
    "*": operator.mul,
    "/": operator.truediv,
    "<": operator.lt,
    "<=": operator.le,
    ">": operator.gt,
    ">=": operator.ge,
    "==": operator.eq,
    "!=": operator.ne,
    "&": operator.and_,
    "|": operator.or_,
}

_DTYPES: dict[str, Any] = {"float": float, "int": int, "bool": bool, "object": object, "str": str}


def _rng(stream: int) -> np.random.Generator:
    """Return the generator of one group of cases."""
    return np.random.default_rng([SEED, stream])


def _rough(rng: np.random.Generator, n: int, spread: int = 12) -> np.ndarray:
    """Return ``n`` floats with full mantissas and magnitudes from 1e-spread to 1e+spread."""
    return rng.standard_normal(n) * 10.0 ** rng.integers(-spread, spread + 1, n)


def _times(n: int, step_s: int = 900, start: str = "2026-03-29T00:00:00") -> pd.DatetimeIndex:
    """Return ``n`` zone-free nanosecond times ``step_s`` seconds apart."""
    first = np.datetime64(start, "ns")
    return pd.DatetimeIndex(first + np.arange(n) * np.timedelta64(step_s, "s"))


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def series_new(
    data: list[Any], index: Any = None, dtype: Optional[str] = None, name: Any = None
) -> Any:
    """Return ``pd.Series(data, index, dtype, name)``."""
    return encode(pd.Series(data, index=decode(index), dtype=dtype, name=name))


def series_sum(series: dict[str, Any], skipna: bool = True, min_count: int = 0) -> Any:
    """Return ``Series.sum(skipna, min_count)``."""
    return decode(series).sum(skipna=skipna, min_count=min_count)


def series_mean(series: dict[str, Any], skipna: bool = True) -> Any:
    """Return ``Series.mean(skipna)``."""
    return decode(series).mean(skipna=skipna)


def series_median(series: dict[str, Any], skipna: bool = True) -> Any:
    """Return ``Series.median(skipna)``."""
    return decode(series).median(skipna=skipna)


def series_quantile(series: dict[str, Any], q: float) -> Any:
    """Return ``Series.quantile(q)``; numpy warns of ``inf - inf`` between infinities."""
    with np.errstate(invalid="ignore"):
        return decode(series).quantile(q)


def series_var(series: dict[str, Any], ddof: int = 1, skipna: bool = True) -> Any:
    """Return ``Series.var(ddof, skipna)``."""
    return decode(series).var(ddof=ddof, skipna=skipna)


def series_std(series: dict[str, Any], ddof: int = 1, skipna: bool = True) -> Any:
    """Return ``Series.std(ddof, skipna)``."""
    return decode(series).std(ddof=ddof, skipna=skipna)


def series_max(series: dict[str, Any], skipna: bool = True) -> Any:
    """Return ``Series.max(skipna)``."""
    return decode(series).max(skipna=skipna)


def series_min(series: dict[str, Any], skipna: bool = True) -> Any:
    """Return ``Series.min(skipna)``."""
    return decode(series).min(skipna=skipna)


def series_count(series: dict[str, Any]) -> Any:
    """Return ``Series.count()``."""
    return decode(series).count()


def series_nunique(series: dict[str, Any], dropna: bool = True) -> Any:
    """Return ``Series.nunique(dropna)``."""
    return decode(series).nunique(dropna=dropna)


def series_all(series: dict[str, Any], skipna: bool = True) -> Any:
    """Return ``Series.all(skipna)``."""
    return decode(series).all(skipna=skipna)


def series_any(series: dict[str, Any], skipna: bool = True) -> Any:
    """Return ``Series.any(skipna)``."""
    return decode(series).any(skipna=skipna)


def series_loc(series: dict[str, Any], key: Any) -> Any:
    """Return ``Series.loc[key]`` of a label or a list of labels."""
    return encode(decode(series).loc[decode(key)])


def series_iloc(series: dict[str, Any], key: Any) -> Any:
    """Return ``Series.iloc[key]``; ``{"slice": [start, stop, step]}`` stands for a slice."""
    if isinstance(key, dict):
        key = slice(*key["slice"])
    return encode(decode(series).iloc[key])


def series_filter(series: dict[str, Any], mask: Any) -> Any:
    """Return ``series[mask]`` of a bool array or a bool Series."""
    return encode(decode(series)[decode(mask)])


def series_reindex(
    series: dict[str, Any],
    labels: Any,
    fill_value: Any = None,
    method: Optional[str] = None,
) -> Any:
    """Return ``Series.reindex(labels, fill_value, method)`` of a list or an Index."""
    return encode(decode(series).reindex(decode(labels), fill_value=fill_value, method=method))


def series_binary(left: dict[str, Any], op: str, right: Any) -> Any:
    """Return ``left <op> right`` of a Series and a Series or a number.

    One object passed as both operands (``s + s``) is decoded once, so that pandas gets
    one Series, as the reference does.
    """
    target = decode(left)
    return encode(_OPERATORS[op](target, target if right is left else decode(right)))


def series_where(series: dict[str, Any], cond: Any, other: Any = None) -> Any:
    """Return ``Series.where(cond, other)``; ``other=None`` stands for the default NaN."""
    target = decode(series)
    if other is None:
        return encode(target.where(decode(cond)))
    return encode(target.where(decode(cond), decode(other)))


def series_clip(series: dict[str, Any], lower: Any = None, upper: Any = None) -> Any:
    """Return ``Series.clip(lower, upper)``."""
    return encode(decode(series).clip(lower=lower, upper=upper))


def series_abs(series: dict[str, Any]) -> Any:
    """Return ``Series.abs()``."""
    return encode(decode(series).abs())


def series_isna(series: dict[str, Any]) -> Any:
    """Return ``Series.isna()``."""
    return encode(decode(series).isna())


def series_notna(series: dict[str, Any]) -> Any:
    """Return ``Series.notna()``."""
    return encode(decode(series).notna())


def series_fillna(series: dict[str, Any], value: Any) -> Any:
    """Return ``Series.fillna(value)``."""
    return encode(decode(series).fillna(value))


def series_ffill(series: dict[str, Any]) -> Any:
    """Return ``Series.ffill()``."""
    return encode(decode(series).ffill())


def series_bfill(series: dict[str, Any]) -> Any:
    """Return ``Series.bfill()``."""
    return encode(decode(series).bfill())


def series_dropna(series: dict[str, Any]) -> Any:
    """Return ``Series.dropna()``."""
    return encode(decode(series).dropna())


def series_interpolate(series: dict[str, Any], method: str) -> Any:
    """Return ``Series.interpolate(method)``."""
    return encode(decode(series).interpolate(method=method))


def series_diff(series: dict[str, Any], periods: int = 1) -> Any:
    """Return ``Series.diff(periods)``."""
    return encode(decode(series).diff(periods))


def series_shift(series: dict[str, Any], periods: int = 1) -> Any:
    """Return ``Series.shift(periods)``."""
    return encode(decode(series).shift(periods))


def series_to_numeric(series: dict[str, Any]) -> Any:
    """Return ``pd.to_numeric(series, errors="coerce")``."""
    return encode(pd.to_numeric(decode(series), errors="coerce"))


def series_astype(series: dict[str, Any], dtype: str) -> Any:
    """Return ``Series.astype(dtype)`` of ``float``, ``int``, ``bool`` or ``object``."""
    return encode(decode(series).astype(_DTYPES[dtype]))


def series_sort_index(series: dict[str, Any], ascending: bool = True) -> Any:
    """Return ``Series.sort_index(ascending)``."""
    return encode(decode(series).sort_index(ascending=ascending))


def series_sort_values(series: dict[str, Any], ascending: bool = True) -> Any:
    """Return ``Series.sort_values(ascending)``."""
    return encode(decode(series).sort_values(ascending=ascending))


def series_duplicated(series: dict[str, Any], keep: Any = "first") -> Any:
    """Return ``Series.duplicated(keep)``."""
    return encode(decode(series).duplicated(keep=keep))


def series_drop_duplicates(series: dict[str, Any], keep: Any = "first") -> Any:
    """Return ``Series.drop_duplicates(keep)``."""
    return encode(decode(series).drop_duplicates(keep=keep))


def index_equals(index: dict[str, Any], other: dict[str, Any]) -> Any:
    """Return ``Index.equals(other)``, a Python bool or ``np.bool_`` as pandas gives it."""
    return decode(index).equals(decode(other))


def index_duplicated(index: dict[str, Any], keep: Any = "first") -> Any:
    """Return ``Index.duplicated(keep)`` (an array)."""
    return decode(index).duplicated(keep=keep)


def series_take(series: dict[str, Any], positions: list[int]) -> Any:
    """Return ``Series.take(positions)``."""
    return encode(decode(series).take(positions))


def index_take(index: dict[str, Any], positions: list[int]) -> Any:
    """Return ``Index.take(positions)``."""
    return encode(decode(index).take(positions))


def index_union(index: dict[str, Any], other: dict[str, Any], sort: bool | None = None) -> Any:
    """Return ``Index.union(other, sort)``."""
    return encode(decode(index).union(decode(other), sort=sort))


def index_intersection(index: dict[str, Any], other: dict[str, Any]) -> Any:
    """Return ``Index.intersection(other)``."""
    return encode(decode(index).intersection(decode(other)))


def index_getitem(index: dict[str, Any], key: Any) -> Any:
    """Return ``index[key]`` of a position or a list of bools."""
    return encode(decode(index)[key])


def index_range(start: int, stop: int, step: int) -> Any:
    """Return ``pd.RangeIndex(start, stop, step)``."""
    return encode(pd.RangeIndex(start, stop, step))


def numpy_quantile(values: list[float], q: float) -> Any:
    """Return ``np.quantile(values, q)`` of float64 values, as nanops computes with it."""
    return np.quantile(np.array(values, dtype="float64"), q)


def series_isin(series: dict[str, Any], values: list[Any]) -> Any:
    """Return ``Series.isin(values)``."""
    return encode(decode(series).isin(values))


def series_to_numpy(series: dict[str, Any], dtype: Optional[str] = None) -> Any:
    """Return ``Series.to_numpy(dtype)``; ``dtype`` names ``float`` and the others."""
    return decode(series).to_numpy(dtype=None if dtype is None else _DTYPES[dtype])


def series_to_dict(series: dict[str, Any]) -> Any:
    """Return ``Series.to_dict()`` as a list of its items (a case holds string keys only)."""
    return [list(item) for item in decode(series).to_dict().items()]


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------
def _reduction_inputs() -> list[tuple[str, dict[str, Any]]]:
    """Return the labelled Series every reduction is recorded on."""
    rng = _rng(1)
    nan = np.nan
    big = _rough(rng, 300)
    big[[0, 17, 150, 299]] = nan
    ordered = np.zeros(300)
    ordered[[3, 140, 260]] = [1e16, 1.0, -1e16]
    rough_int = rng.integers(-(2**40), 2**40, 60)
    inputs = [
        ("rough float64 of 300, NaN at both ends and inside", series(big)),
        ("float64 of 300 where the order of the sum shows", series(ordered)),
        ("rough float64 of 7", series(_rough(rng, 7))),
        ("rough float64 of 129", series(_rough(rng, 129), index=_times(129))),
        ("NaN at both ends and inside", series([nan, 1.5, nan, -2.25, 4.0, nan])),
        ("all NaN", series([nan, nan, nan])),
        ("empty float64", series([], dtype="float64")),
        ("one value", series([2.5])),
        ("one NaN", series([nan])),
        ("negative zero", series([-0.0])),
        ("two negative zeros", series([-0.0, -0.0])),
        ("zeros of both signs", series([0.0, -0.0])),
        ("zeros of both signs reversed", series([-0.0, 0.0, -0.0, -0.0, -1.0, -1.0])),
        ("infinity and a number", series([np.inf, 1.0])),
        ("infinities of both signs", series([np.inf, -np.inf])),
        ("infinity at the top", series([1.0, 2.0, np.inf])),
        ("NaN and infinity", series([nan, -np.inf, 3.0])),
        ("magnitudes 1e16, 1, -1e16", series([1e16, 1.0, -1e16, 1.0])),
        ("duplicate unsorted labels", series([3.0, 1.0, 2.0, 5.0], index=[3, 1, 3, 2])),
        ("str labels", series([0.5, nan, 0.25], index=["b", "a", "c"])),
        ("rough int64", series(rough_int)),
        ("int64 that wraps", series([2**62, 2**62, 2**62], dtype="int64")),
        ("int64 of one", series([7])),
        ("empty int64", series([], dtype="int64")),
        ("bool", series([True, False, True, True])),
        ("bool all false", series([False, False])),
    ]
    return inputs


def _call_views(case: Case) -> None:
    """Call max or min on views whose step is not 1: numpy reduces them another way."""
    signs = [0.0, 0.0, -1.0, -0.0, 0.0, -1.0, -0.0, -0.0, -1.0]
    case.call("zeros of both signs, a view of step 2", series(signs, stride=2))
    rng = _rng(7)
    for step in (2, 3, -1, -2):
        for n in (9, 13, 17, 31, 100):
            for draw in range(4):
                values = rng.choice([0.0, -0.0, 1.0, -1.0], size=n)
                label = f"zeros of both signs, {n} in a view of step {step}, draw {draw}"
                case.call(label, series(values, stride=step))
    # A negative step reads the values in their order with the strided loop too.
    for label, signs in [
        (
            "for max",
            [-1.0, -1.0, -0.0, -1.0, -1.0, -0.0, -1.0, 0.0, -1.0, -0.0, -1.0, -0.0, -0.0]
            + [-1.0] * 5,
        ),
        ("for min", [-0.0, 0.0, -0.0, -0.0, -0.0, 0.0, 0.0, 0.0, 1.0, 1.0]),
    ]:
        for step in (-1, -2):
            case.call(f"zeros {label}, a view of step {step}", series(signs, stride=step))
    # pandas replaces NaN in a copy: numpy's loop for values next to each other.
    for label, with_nan in [
        ("for max", [0.0, -1.0, -0.0, 0.0, np.nan, -0.0, -0.0, -1.0, -1.0]),
        ("for min", [-0.0, 1.0, -0.0, -0.0, -0.0, 0.0, np.nan, 1.0, 1.0, 1.0]),
    ]:
        view = series(with_nan, stride=2)
        case.call(f"a view with NaN {label}", view)
        case.call(f"a view with NaN {label}, skipna=False", view, skipna=False)
    case.call("int64, a view of step 2", series([3, -1, 4, 1, -5], stride=2))
    case.call("a broadcast value, stride 0", series([-0.0] * 6, stride=0))


def _record_reductions() -> list[Case]:
    """Record the reductions of every input."""
    inputs = _reduction_inputs()
    cases = []
    simple = [
        (series_sum, "the pairwise sum with NaN replaced by 0, the dtype of the result"),
        (series_mean, "the sum over the count present"),
        (series_median, "np.nanmedian"),
        (series_max, "NaN replaced by -inf, numpy's max of all positions"),
        (series_min, "NaN replaced by +inf, numpy's min of all positions"),
        (series_count, "the values present, np.int64"),
        (series_nunique, "distinct values, a Python int"),
        (series_all, "NaN as True"),
        (series_any, "NaN as False"),
    ]
    for function, what in simple:
        name = function.__name__
        case = Case(
            f"pandas/series/{name}",
            function,
            f"Series.{name.removeprefix('series_')} ({what}) of the inputs of every kind.",
        )
        for label, value in inputs:
            case.call(label, value)
        if name in ("series_sum", "series_mean", "series_median", "series_max", "series_min"):
            for label, value in inputs[:6]:
                case.call(label + ", skipna=False", value, skipna=False)
        if name == "series_nunique":
            for label, value in inputs[:6]:
                case.call(label + ", dropna=False", value, dropna=False)
            none_and_nan = series([None, np.nan, None, 1.0], dtype=object)
            case.call("object None and NaN", none_and_nan)
            case.call("object None and NaN, dropna=False", none_and_nan, dropna=False)
        if name in ("series_all", "series_any"):
            # Object and str: missing values filled with True (all) or False (any) with
            # skipna, then numpy's object cast to bool, Python's truth of each value.
            for label, value in (
                ("object True and None", series([True, None], dtype=object)),
                ("object None and None", series([None, None], dtype=object)),
                ("object 0, None and NaN", series([0, None, np.nan], dtype=object)),
                ("object '', 'a' and None", series(["", "a", None], dtype=object)),
                ("object 1, 'a', 2.5", series([1, "a", 2.5], dtype=object)),
                ("object False and 0.0", series([False, 0.0], dtype=object)),
                ("empty object", series([], dtype=object)),
                ("str '1' and None", series(["1", None])),
                ("str '' and 'a'", series(["", "a"])),
                ("str None", series([None], dtype="str")),
                ("empty str", series([], dtype="str")),
            ):
                case.call(label, value)
                case.call(label + ", skipna=False", value, skipna=False)
            filled = pd.Series([True, None], dtype=object).fillna(False)
            case.call("object True and None, fillna(False)", encode(filled))
        if name in ("series_max", "series_min"):
            _call_views(case)
        if name == "series_mean":
            # int64 converts to float64 before the pairwise sum: summed as int64 the
            # magnitudes cancel exactly and the 1 is kept, as floats the order shows.
            counts = np.zeros(9000, dtype="int64")
            counts[[5085, 7710, 8943]] = [10**16, -(10**16), 1]
            case.call("int64 of 9000, magnitudes 1e16, -1e16, 1", series(counts))
        cases.append(case)
    case = cases[0]
    for min_count in (1, 3, 299):
        for label, value in inputs[:8]:
            case.call(f"{label}, min_count={min_count}", value, min_count=min_count)
    case.call("int64 of one, min_count=2", inputs[22][1], min_count=2)
    for function, name in ((series_var, "var"), (series_std, "std")):
        case = Case(
            f"pandas/series/series_{name}",
            function,
            f"Series.{name}: the sum of squared differences from the mean, pairwise, "
            "over count - ddof, for every input and ddof 0, 1 and 2.",
        )
        for label, value in inputs:
            for ddof in (1, 0, 2):
                case.call(f"{label}, ddof={ddof}", value, ddof=ddof)
        for label, value in inputs[:6]:
            case.call(label + ", skipna=False", value, skipna=False)
        cases.append(case)
    case = Case(
        "pandas/series/series_quantile",
        series_quantile,
        "Series.quantile with numpy's linear method over the values present, at the ends, "
        "in the middle, at rough q, and q outside [0, 1].",
    )
    rng = _rng(2)
    qs = [0.0, 0.25, 0.5, 0.75, 0.9, 1.0, 1 / 3, *rng.random(6).tolist()]
    for label, value in inputs:
        if value["dtype"] == "bool":
            continue
        for q in qs:
            case.call(f"{label}, q={q!r}", value, q)
    case.call("q below 0", inputs[4][1], -0.1)
    case.call("q above 1", inputs[4][1], 1.5)
    case.call("q NaN", inputs[4][1], np.nan)
    cases.append(case)
    return cases


def _record_selection() -> list[Case]:
    """Record construction and selection."""
    nan = np.nan
    cases = []
    case = Case(
        "pandas/series/series_new",
        series_new,
        "pd.Series of lists: the dtype pandas infers, the default RangeIndex, unequal lengths.",
    )
    for label, data in [
        ("floats", [1.5, 2.0]),
        ("ints", [1, 2, 3]),
        ("ints and None", [1, None]),
        ("floats and None", [1.5, None, 2.0]),
        ("only None", [None]),
        ("nothing", []),
        ("bools", [True, False]),
        ("bools and None", [True, None]),
        ("strings", ["a", "b"]),
        ("strings and None", ["a", None]),
        ("ints and floats", [1, 2.5]),
        ("int and string", [1, "a"]),
        ("int and bool", [1, True]),
    ]:
        case.call(label, data)
    case.call("with an index and a name", [1.0, 2.0], index=series([10, 20])["values"], name="x")
    case.call("float dtype of ints", [1, 2], dtype="float64")
    case.call("values shorter than the index", [1.0, 2.0], index=series([1, 2, 3])["values"])
    cases.append(case)

    labelled = series([1.5, nan, 2.0, 4.0], index=[10, 20, 30, 40], name="p")
    duplicated = series([1.0, 2.0, 3.0, 4.0], index=[1, 2, 1, 3])
    text = series([0.1, 0.2, 0.3], index=["a", "b", "c"], name="t")
    ranged = series(np.arange(6.0))
    integers = series([5, 6, 7], index=[0, 1, 2])
    case = Case(
        "pandas/series/series_loc",
        series_loc,
        "Series.loc of one label (the value, or a Series for a repeated label) and of a "
        "list of labels; KeyError for missing labels.",
    )
    case.call("int label", labelled, 30)
    case.call("float label that equals an int", labelled, 30.0)
    case.call("label of a NaN value", labelled, 20)
    case.call("missing int label", labelled, 5)
    case.call("missing float label", labelled, 5.5)
    case.call("repeated label", duplicated, 1)
    case.call("str label", text, "b")
    case.call("missing str label", text, "z")
    case.call("missing str label with control characters", text, "z\x1c\x00\u200b'")
    case.call("int label of a RangeIndex", ranged, 3)
    case.call("int64 value", integers, 1)
    case.call("list of labels", labelled, [40, 10])
    case.call("list with a repeated label", duplicated, [3, 1])
    case.call("list of RangeIndex labels", ranged, [1, 2])
    case.call("list of RangeIndex labels apart", ranged, [4, 0])
    case.call("list with a missing label", labelled, [10, 5])
    case.call("list of missing labels", labelled, [5, 6])
    case.call("list of str labels", text, ["c", "a"])
    case.call("list of missing str labels", text, ["x"])
    named = series([1.0, 2.0], index=pd.RangeIndex(2, name="idx"))
    case.call("list of missing labels of a named index", named, [7, 8])
    case.call("list of a missing label twice, named index", named, [7, 7])
    case.call("list of a missing label twice", series([1.0, 2.0]), [7, 7])
    case.call("list of a label and a missing label twice", series([1.0, 2.0]), [0, 7, 7])
    repeated = series([1.0, 2.0, 3.0], index=pd.Index([1, 1, 2], name="ix"))
    case.call("none of the labels, the index repeats", repeated, [9, 9])
    case.call("none of the strings, the index repeats", series([1.0, 2.0], index=["a", "a"]), ["z"])
    cases.append(case)

    case = Case(
        "pandas/series/series_iloc",
        series_iloc,
        "Series.iloc of a position, a list of positions and a slice; a RangeIndex stays one "
        "where the positions make a range.",
    )
    case.call("position", labelled, 2)
    case.call("negative position", labelled, -1)
    case.call("position out of range", labelled, 4)
    case.call("negative position out of range", labelled, -5)
    case.call("list", labelled, [3, 0])
    case.call("list out of range", labelled, [0, 9])
    case.call("range positions of a RangeIndex", ranged, [0, 2, 4])
    case.call("one position of a RangeIndex", ranged, [3])
    case.call("no position of a RangeIndex", ranged, [])
    case.call("unequal steps of a RangeIndex", ranged, [0, 1, 3])
    case.call("repeated position of a RangeIndex", ranged, [1, 1])
    case.call("descending positions of a RangeIndex", ranged, [4, 2, 0])
    case.call("slice", labelled, {"slice": [1, 3, None]})
    case.call("slice of the last", labelled, {"slice": [-2, None, None]})
    case.call("slice of a RangeIndex", ranged, {"slice": [1, 5, 2]})
    case.call("reversed slice of a RangeIndex", ranged, {"slice": [None, None, -2]})
    case.call("empty slice of a RangeIndex", ranged, {"slice": [4, 2, None]})
    case.call(
        "slice of datetimes", series([1.0, 2.0, 3.0], index=_times(3)), {"slice": [1, None, None]}
    )
    hourly = series(np.arange(6.0), index=pd.date_range("2026-03-04", periods=6, freq="h"))
    for key in ([-2, None, None], [None, None, 2], [None, None, -1], [4, 1, -2], [3, 3, None]):
        case.call(f"hourly DatetimeIndex, slice {key}", hourly, {"slice": key})
    case.call("hourly DatetimeIndex, positions in steps", hourly, [0, 2, 4])
    case.call("hourly DatetimeIndex, uneven positions", hourly, [0, 1, 3])
    cases.append(case)

    descending = encode(pd.RangeIndex(6, 0, -2))
    stored = encode(pd.Index([0, 2, 0, 2, 5]))
    case = Case(
        "pandas/series/series_take",
        series_take,
        "Series.take of positions; IndexError for a position past the end.",
    )
    case.call("positions", labelled, [3, 0, 0])
    hourly = series(np.arange(6.0), index=pd.date_range("2026-03-04", periods=6, freq="15min"))
    for positions in ([4, 2, 0], [0, 2, 4], [1, 2, 3], [2], [], [0, 1, 3]):
        case.call(f"15min DatetimeIndex at {positions}", hourly, positions)
    case.call("no positions", labelled, [])
    case.call(
        "past the end of a RangeIndex(6, 0, -2)",
        series([0, 1, 2], index=pd.RangeIndex(6, 0, -2)),
        [3],
    )
    case.call("past the end", labelled, [0, 4])
    cases.append(case)

    case = Case(
        "pandas/series/index_take",
        index_take,
        "Index.take: a RangeIndex stays one where the labels make a range; IndexError with the "
        "first position past the end.",
    )
    case.call("RangeIndex(6, 0, -2), last", descending, [2])
    case.call("RangeIndex(6, 0, -2), past the end", descending, [3])
    case.call("Index, positions", stored, [4, 1])
    case.call("Index, past the end", stored, [1, 7, 5])
    case.call("RangeIndex at the int64 end", encode(pd.RangeIndex(2**63 - 3, 2**63 - 1)), [1, 0])
    # Index.take keeps or infers the freq of a DatetimeIndex as Series.take does.
    five = encode(pd.date_range("2026-03-04", periods=5, freq="h", unit="ns"))
    for positions in ([0, 2, 4], [3, 2, 1], [1], [], [0, 1, 3]):
        case.call(f"hourly DatetimeIndex at {positions}", five, positions)
    case.call("hourly DatetimeIndex, past the end", five, [0, 5])
    cases.append(case)

    union = Case(
        "pandas/series/index_union",
        index_union,
        "Index.union with sort None, False and True: RangeIndex._union where it finds a "
        "range, else the labels of self and those of other it lacks, sorted unless sort=False; "
        "the name both share.",
    )
    intersection = Case(
        "pandas/series/index_intersection",
        index_intersection,
        "Index.intersection: RangeIndex._intersection of two ranges (reversed if both "
        "descend), else the labels of self that other holds, in the order of self.",
    )
    pairs = [
        ("overlapping ranges", pd.RangeIndex(0, 6), pd.RangeIndex(3, 9)),
        # The intersection keeps the stop as the range holds it: (4, 5, 6), not (4, 6, 6).
        (
            "ranges whose stops are not past the last",
            pd.RangeIndex(0, 5, 2),
            pd.RangeIndex(1, 10, 3),
        ),
        ("ranges of step 3 and 2, uneven stops", pd.RangeIndex(1, 8, 3), pd.RangeIndex(0, 9, 2)),
        # sort=True turns a descending range around, also one of one label.
        (
            "an empty range and a descending one of one label",
            pd.RangeIndex(-5, -9, 1),
            pd.RangeIndex(-3, -6, -3),
        ),
        (
            "a descending range of one label and an empty one",
            pd.RangeIndex(-3, -6, -3),
            pd.RangeIndex(0),
        ),
        ("disjoint ranges", pd.RangeIndex(0, 3), pd.RangeIndex(5, 8)),
        ("adjacent ranges", pd.RangeIndex(0, 3), pd.RangeIndex(3, 6)),
        ("a range in another", pd.RangeIndex(0, 10), pd.RangeIndex(2, 5)),
        ("ranges of step 2 and 3", pd.RangeIndex(0, 20, 2), pd.RangeIndex(0, 20, 3)),
        ("interleaved ranges of step 2", pd.RangeIndex(0, 10, 2), pd.RangeIndex(1, 11, 2)),
        ("descending ranges", pd.RangeIndex(10, 0, -2), pd.RangeIndex(8, -2, -2)),
        ("a descending and an ascending range", pd.RangeIndex(10, 0, -1), pd.RangeIndex(5, 15)),
        ("equal ranges, other names", pd.RangeIndex(4, name="a"), pd.RangeIndex(4, name="b")),
        ("an empty range", pd.RangeIndex(0), pd.RangeIndex(2, 5, name="k")),
        ("a range and int labels", pd.RangeIndex(0, 4), pd.Index([2, 7, 3])),
        ("int labels and a range", pd.Index([9, 1, 4]), pd.RangeIndex(0, 3)),
        ("unsorted int labels", pd.Index([5, 1, 3], name="k"), pd.Index([4, 1, 9], name="k")),
        ("increasing int labels", pd.Index([1, 3, 5]), pd.Index([2, 3, 6])),
        ("float labels", pd.Index([0.5, -0.0, 2.0]), pd.Index([2.0, 1.5])),
        ("str labels", pd.Index(["b", "a"], name="s"), pd.Index(["c", "a"], name="t")),
        ("equal str labels", pd.Index(["b", "a"]), pd.Index(["b", "a"])),
        ("an empty Index", pd.Index([], dtype="int64"), pd.Index([3, 1])),
        # Times that differ need the offsets of part 2 (`freq`); equal ones do not.
        ("equal times", _times(4), _times(4)),
    ]
    for label, left_labels, right_labels in pairs:
        left, right = encode(left_labels), encode(right_labels)
        for sort in (None, False, True):
            union.call(f"{label}, sort={sort}", left, right, sort)
        intersection.call(label, left, right)
        intersection.call(label + ", reversed", right, left)
    cases.extend([union, intersection])

    case = Case(
        "pandas/series/index_getitem",
        index_getitem,
        "index[position] and index[mask]: IndexError past the end and for a mask of another "
        "length (pandas' text for a RangeIndex, numpy's for an Index).",
    )
    case.call("RangeIndex(6, 0, -2) at 2", descending, 2)
    case.call("RangeIndex(6, 0, -2) at 3", descending, 3)
    case.call("Index at 4", stored, 4)
    case.call("Index at 5", stored, 5)
    case.call("RangeIndex at the int64 end", encode(pd.RangeIndex(2**63 - 3, 2**63 - 1)), 1)
    case.call("RangeIndex(6, 0, -2), mask", descending, [True, False, True])
    case.call("RangeIndex(6, 0, -2), short mask", descending, [True])
    case.call("Index, mask", stored, [False, True, True, False, True])
    case.call("Index, short mask", stored, [True])
    for label, labels in [
        ("str", pd.Index(["a", "b", "c"])),
        ("DatetimeIndex", _times(3)),
        ("object", pd.Index([1, "b", None], dtype=object)),
        ("float", pd.Index([0.5, 1.5, 2.5])),
    ]:
        case.call(f"{label} Index, short mask", encode(labels), [True])
    cases.append(case)

    case = Case(
        "pandas/series/index_range",
        index_range,
        "pd.RangeIndex(start, stop, step): ValueError for the step 0.",
    )
    case.call("ascending", 0, 5, 2)
    case.call("descending", 5, -1, -3)
    case.call("step 0", 0, 2, 0)
    case.call("the whole int64 range", -(2**63), 2**63 - 1, 2**62)
    cases.append(case)

    case = Case(
        "pandas/series/numpy_quantile",
        numpy_quantile,
        "np.quantile of float64 values without NaN, as nanops calls it; ValueError for q "
        "outside [0, 1] or NaN, then IndexError for no values.",
    )
    case.call("one value", [2.5], 0.5)
    case.call("three values", [3.0, -1.0, 2.0], 0.25)
    case.call("no values", [], 0.5)
    # q is checked first: ValueError for q outside [0, 1] and for NaN.
    for q in (-1.0, 1.1, np.nan, 0.0, 1.0, -0.0):
        case.call(f"two values, q={q}", [1.0, 2.0], q)
    case.call("no values, q=2", [], 2.0)
    cases.append(case)

    case = Case(
        "pandas/series/series_filter",
        series_filter,
        "series[mask] of a bool array and of a bool Series with the same labels.",
    )
    case.call("mask array", labelled, np.array([True, False, False, True]))
    case.call("mask of a RangeIndex", ranged, np.array([False, True, True, False, True, False]))
    case.call(
        "mask of a RangeIndex in steps", ranged, np.array([True, False, True, False, True, False])
    )
    case.call("all false", labelled, np.zeros(4, dtype=bool))
    case.call("mask too short", labelled, np.array([True, False]))
    hourly = series(np.arange(6.0), index=pd.date_range("2026-03-04", periods=6, freq="h"))
    case.call("hourly, all true (freq kept)", hourly, np.ones(6, dtype=bool))
    case.call("hourly, one run (freq kept)", hourly, np.array([0, 1, 1, 1, 0, 0], dtype=bool))
    case.call("hourly, two runs (no freq)", hourly, np.array([1, 0, 1, 0, 0, 0], dtype=bool))
    mask = pd.Series([False, True, True, False], index=[10, 20, 30, 40])
    case.call("mask Series", labelled, encode(mask))
    cases.append(case)

    case = Case(
        "pandas/series/series_reindex",
        series_reindex,
        "Series.reindex to lists and Indexes: missing labels become NaN (int64 becomes "
        "float64, bool object), fill values, method bfill and ffill, duplicate labels.",
    )
    case.call("list with missing labels", labelled, [40, 5, 10])
    case.call("same labels", labelled, [10, 20, 30, 40])
    case.call(
        "Index with a name",
        labelled,
        {"class": "Index", "name": "new", "dtype": "int64", "values": np.array([30, 99])},
    )
    case.call("empty list", labelled, [])
    case.call("int64 with a missing label", integers, [0, 5])
    case.call("int64 with a fill value", integers, [0, 5], fill_value=0)
    case.call("int64 with a float fill value", integers, [0, 5], fill_value=0.5)
    case.call("bool with a missing label", series([True, False]), [1, 2])
    case.call("bool with a bool fill value", series([True, False]), [1, 2], fill_value=False)
    case.call("str with a missing label", series(["a", "b"]), [1, 2])
    case.call("str labels", text, ["c", "q", "a"])
    case.call("duplicate labels", duplicated, [1, 2])
    case.call("duplicate labels, same labels", duplicated, [1, 2, 1, 3])
    case.call("RangeIndex to a range", ranged, [0, 1, 2])
    # An empty Index (not a list) takes RangeIndex._shallow_copy of no labels.
    case.call(
        "RangeIndex to an empty int64 Index",
        series([1.0, 2.0]),
        encode(pd.Index([], dtype="int64")),
    )
    case.call("RangeIndex to one label at the int64 end", series([1.0, 2.0]), [2**63 - 1])
    hourly = series([1.0, 2.0, 3.0], index=[0, 10, 20])
    case.call("bfill", hourly, [-5, 0, 5, 10, 15, 25], method="bfill")
    case.call("ffill", hourly, [-5, 0, 5, 10, 15, 25], method="ffill")
    case.call("bfill of an unsorted index", series([1.0, 2.0], index=[5, 1]), [3], method="bfill")
    case.call(
        "datetimes",
        series([1.0, 2.0, 3.0], index=_times(3)),
        {"class": "DatetimeIndex", "name": None, "freq": None, **_plain_times(_times(5, 450))},
    )
    numbers = series([0.0, 1.0, 2.0], index=[1, 2, 3])
    for labels, method in [
        (["a", "b", "f"], "bfill"),
        (["a", "b", "f"], "ffill"),
        (["f", "b", "a"], "bfill"),
    ]:
        case.call(f"{method} of int labels to str labels {labels}", numbers, labels, method=method)
    case.call(
        "bfill of str labels to int labels",
        series([0.0, 1.0, 2.0], index=["a", "b", "c"]),
        [1, 2],
        method="bfill",
    )
    case.call(
        "ffill of decreasing int labels to str labels",
        series([0.0, 1.0, 2.0], index=[3, 2, 1]),
        ["a", "b"],
        method="ffill",
    )
    case.call(
        "ffill of float labels to str labels",
        series([0.0, 1.0], index=[1.0, 2.0]),
        ["a"],
        method="ffill",
    )
    letters = series(["a", "b"])
    case.call("str with the fill 0, reordered", letters, [1, 0], fill_value=0)
    case.call("str with the fill 1.5", letters, [0, 5], fill_value=1.5)
    case.call("str with the fill True", letters, [0, 5], fill_value=True)
    case.call("str with the fill 'z'", letters, [0, 5], fill_value="z")
    case.call("str with the fill 0, same labels", letters, [0, 1], fill_value=0)
    cases.append(case)
    return cases


def _plain_times(index: pd.DatetimeIndex) -> dict[str, Any]:
    """Return the plain column of a DatetimeIndex."""
    return {"dtype": str(index.dtype), "values": index.to_numpy().view(np.int64).copy()}


def _record_elementwise() -> list[Case]:
    """Record arithmetic, where, clip and the other element-wise methods."""
    rng = _rng(3)
    nan = np.nan
    cases = []
    a = series(_rough(rng, 6), index=[1, 2, 3, 4, 5, 6], name="a")
    b = series(_rough(rng, 6), index=[1, 2, 3, 4, 5, 6], name="b")
    shifted = series(_rough(rng, 4), index=[5, 6, 7, 8], name="a")
    unsorted = series(_rough(rng, 3), index=[9, 2, 4])
    integers = series([3, -4, 5, 0, 7, 9], index=[1, 2, 3, 4, 5, 6], name="a")
    flags = series([True, False, True, False, True, True], index=[1, 2, 3, 4, 5, 6])
    flags2 = series([True, True, False, False, True, False], index=[1, 2, 3, 4, 5, 6])
    ranged = series(_rough(rng, 5))
    ranged_short = series(_rough(rng, 3))
    case = Case(
        "pandas/series/series_binary",
        series_binary,
        "Arithmetic, comparisons and logical operators of Series with Series (aligned: "
        "equal, overlapping, unsorted labels) and with numbers.",
    )
    for op in ("+", "-", "*", "/", "<", "<=", ">", ">=", "==", "!="):
        case.call(f"a {op} b", a, op, b)
        case.call(f"a {op} 0.5", a, op, 0.5)
    for op in ("+", "-", "*", "/"):
        case.call(f"a {op} overlapping labels", a, op, shifted)
        case.call(f"a {op} unsorted labels", a, op, unsorted)
        case.call(f"float64 {op} bool", series([2.0, -3.0]), op, series([True, False]))
        case.call(f"int64 {op} bool", series([2, -3]), op, series([True, False]))
        case.call(f"bool {op} bool", series([True, False]), op, series([True, True]))
        case.call(f"int64 {op} int64", integers, op, integers)
        case.call(f"int64 {op} 2", integers, op, 2)
        case.call(f"int64 {op} 2.5", integers, op, 2.5)
        case.call(f"int64 {op} float64", integers, op, b)
        case.call(f"int64 {op} overlapping labels", integers, op, shifted)
        case.call(f"RangeIndex {op} shorter RangeIndex", ranged, op, ranged_short)
    for label, left, right in [
        ("RangeIndex named and RangeIndex of step 2", (0, 2, 1, "idx"), (1, 5, 2, None)),
        ("empty RangeIndex and one label", (0, 0, 1, "idx"), (0, 1, 1, None)),
        ("RangeIndex of step 2 and an empty one", (1, 5, 2, "idx"), (0, 0, 1, None)),
        ("disjoint RangeIndex", (0, 1, 1, None), (2, 3, 1, None)),
        ("descending and ascending RangeIndex", (5, 0, -1, None), (0, 3, 1, None)),
        ("interleaved RangeIndex", (0, 10, 2, "r"), (1, 10, 2, "r")),
    ]:
        left_index = pd.RangeIndex(*left[:3], name=left[3])
        right_index = pd.RangeIndex(*right[:3], name=right[3])
        case.call(
            f"aligned +, {label}",
            series(np.arange(len(left_index), dtype="float64"), index=left_index, name="v"),
            "+",
            series(np.ones(len(right_index)), index=right_index),
        )
    for label, left_labels, right_labels in [
        ("empty Index and one label", pd.Index([], dtype="int64", name="idx"), pd.RangeIndex(1)),
        ("increasing labels named a and b", pd.Index([1, 2], name="a"), pd.Index([2, 3], name="b")),
        ("unsorted labels named a", pd.Index([3, 1], name="a"), pd.Index([2])),
        ("labels and a RangeIndex", pd.Index([0, 1, 7]), pd.RangeIndex(2, 4)),
        ("RangeIndex and labels that are a range", pd.RangeIndex(0, 2), pd.Index([2, 4])),
        ("empty RangeIndex and unsorted labels", pd.RangeIndex(0, 0), pd.Index([5, 3])),
        (
            "empty RangeIndex and unsorted labels that are no range",
            pd.RangeIndex(0, 0, name="idx"),
            pd.Index([1, 2, 0], name="idx"),
        ),
        ("RangeIndex and int labels that are a range", pd.RangeIndex(0, 3), pd.Index([1, 2, 3])),
        ("RangeIndex and int labels", pd.RangeIndex(0, 3), pd.Index([1, 5])),
    ]:
        case.call(
            f"aligned +, {label}",
            series(np.arange(len(left_labels), dtype="float64"), index=left_labels),
            "+",
            series(np.ones(len(right_labels)), index=right_labels),
        )
    case.call("int64 / 0", integers, "/", 0)
    case.call("a / 0.0", a, "/", 0.0)
    case.call("int64 < 4", integers, "<", 4)
    case.call("int64 < 4.5", integers, "<", 4.5)
    case.call("compare overlapping labels", a, "<", shifted)
    case.call("bool & bool", flags, "&", flags2)
    case.call("bool | bool", flags, "|", flags2)
    case.call("NaN compare", series([nan, 1.0]), "<", 2.0)
    case.call("NaN equal", series([nan, 1.0]), "==", series([nan, 1.0]))
    cases.append(case)

    values = series([1.5, nan, -0.0, 4.0, -2.0, np.inf], index=[1, 2, 3, 4, 5, 6], name="w")
    case = Case(
        "pandas/series/series_where",
        series_where,
        "Series.where of a bool array or Series with NaN, a number or a Series as other: "
        "the dtype follows whether the values can hold other.",
    )
    cond = np.array([True, False, True, False, True, False])
    case.call("float64, NaN", values, cond)
    case.call("float64, a number", values, cond, 0.0)
    case.call("float64, an int", values, cond, 3)
    case.call("float64, a Series", values, cond, b)
    case.call("float64, all true", values, np.ones(6, dtype=bool))
    case.call("int64, NaN", integers, cond)
    case.call("int64, all true", integers, np.ones(6, dtype=bool))
    case.call("int64, a whole float", integers, cond, 2.0)
    case.call("int64, a fraction", integers, cond, 2.5)
    case.call("int64, an int", integers, cond, -1)
    case.call("bool, NaN", flags, cond)
    case.call("bool, a bool", flags, cond, False)
    case.call("bool Series condition", values, encode(pd.Series(cond, index=[1, 2, 3, 4, 5, 6])))
    # Series operands align on the labels; arrays are positional.
    pair = series([1.0, 2.0])
    case.call("a shuffled Series condition", pair, series([False, True], index=[1, 0]), 0.0)
    case.call("a Series condition of part of the labels", pair, series([True], index=[1]), 0.0)
    case.call("a Series condition of duplicate labels", pair, series([True, True], index=[0, 0]))
    case.call("a shorter Series other", pair, np.array([False, False]), series([5.0]))
    case.call("an array other of one value", pair, np.array([False, False]), np.array([5.0]))
    case.call(
        "an array other of another length",
        pair,
        np.array([False, False]),
        np.array([5.0, 6.0, 7.0]),
    )
    case.call("a condition of another length", pair, np.array([True]), 0.0)
    # int64 keeps its dtype for a float other that casts to int64 and back unchanged.
    small = series([0, 5])
    keep_second = np.array([False, True])
    for label, other in [
        ("int64, -2**63", -(2.0**63)),
        ("int64, 3.0", 3.0),
        ("int64, 3.5", 3.5),
        ("int64, NaN other", nan),
        ("int64, inf", np.inf),
        ("int64, -0.0", -0.0),
    ]:
        case.call(label, small, keep_second, other)
    for label, array in [
        ("int64, whole floats", [0.0, 1.0]),
        ("int64, -2**63 in an array", [-(2.0**63), 0.0]),
        ("int64, 2**63 in an array", [2.0**63, 0.0]),
        ("int64, NaN in an array", [nan, 1.0]),
        ("int64, a fraction in an array", [0.5, 1.0]),
        ("int64, -0.0 in an array", [-0.0, 0.0]),
    ]:
        case.call(label, small, keep_second, np.array(array))
    case.call("int64, a Series of whole floats", small, keep_second, series([0.0, 1.0]))
    case.call("int64, a short Series of whole floats", small, keep_second, series([0.0]))
    # A Series other is aligned by its labels, not by position.
    case.call(
        "an other Series of the same length, labels reversed",
        pair,
        np.array([False, False]),
        series([5.0, 6.0], index=[1, 0]),
    )
    # align(join="left") of other, join="right" of the condition: pandas raises only where
    # the join repeats a label of the Series.
    keep_second = np.array([False, True])
    for label, other_series in [
        ("an other Series with a label twice", series([1.0, 0.0], index=[0, 0])),
        ("an other Series with a missing label twice", series([1.0, 0.0], index=[2, 2])),
        (
            "an other Series with a label twice, three values",
            series([1.0, 0.0, 1.0], index=[1, 2, 1]),
        ),
    ]:
        case.call(label, pair, keep_second, other_series)
        case.call(
            f"{label}, the Series' labels twice",
            series([1.0, 2.0], index=[0, 0]),
            keep_second,
            other_series,
        )
    for label, cond_series in [
        ("a Series condition of a missing label twice", series([True, False], index=[2, 2])),
        ("a Series condition of a label twice", series([True, False], index=[1, 1])),
    ]:
        case.call(label, pair, cond_series, 0.0)
        case.call(
            f"{label}, the Series' labels twice", series([1.0, 2.0], index=[0, 0]), cond_series, 0.0
        )
    case.call(
        "the Series' labels twice, a Series condition of each once",
        series([1.0, 2.0], index=[0, 0]),
        series([False], index=[0]),
        0.0,
    )
    # str checks only the values it writes: a bool other at a label that is not
    # selected keeps str; a float64 array is no string array, even of NaN only.
    texts = series(["a", "b"], index=[1, 0])
    for label, other_series in [
        ("str, a bool other Series at an unselected label", series([True], index=[0])),
        ("str, a str other Series", series(["z", "y"], index=[0, 1])),
        ("str, a float other Series of other labels", series([1.0, 0.0], index=[2, 2])),
        (
            "str, an object other Series of a string and a bool",
            series(["z", True], index=[1, 0], dtype=object),
        ),
        (
            "str, an object other Series of a bool and a string",
            series([True, "z"], index=[1, 0], dtype=object),
        ),
    ]:
        case.call(label, texts, np.array([False, True]), other_series)
    cases.append(case)

    case = Case(
        "pandas/series/series_clip",
        series_clip,
        "Series.clip with one bound, both, reversed bounds, NaN bounds, -0.0 and NaN values, "
        "int64 with int and float bounds.",
    )
    mixed = series([-1.5, -0.0, 0.0, 0.5, 2.0, nan, np.inf, -np.inf, 1e300])
    for label, lower, upper in [
        ("lower 0", 0, None),
        ("lower 0.0", 0.0, None),
        ("lower -0.0", -0.0, None),
        ("upper 1", None, 1),
        ("both", 0.0, 1.0),
        ("reversed", 1.0, 0.0),
        ("equal", 0.5, 0.5),
        ("NaN lower", nan, 1.0),
        ("NaN upper", 0.0, nan),
        ("none", None, None),
        ("rough", -0.73, 1.9),
    ]:
        case.call(label, mixed, lower, upper)
    case.call("int64 lower 0", integers, 0, None)
    case.call("int64 lower 0.5", integers, 0.5, None)
    case.call("int64 lower 4.0 upper 6.0", integers, 4.0, 6.0)
    case.call("int64 nothing clipped", integers, -100, 100)
    case.call("int64 upper 6.5", integers, None, 6.5)
    cases.append(case)

    case = Case("pandas/series/series_abs", series_abs, "Series.abs of float64 and int64.")
    case.call("float64", mixed)
    case.call("int64", integers)
    case.call("bool", flags)
    cases.append(case)

    gappy = series([nan, 1.0, nan, nan, 4.0, nan, -0.0, nan], index=_times(8), name="g")
    gappy_uneven = encode(
        pd.Series(
            [1.0, nan, nan, 7.0, nan], index=_times(1).append(_times(4, 600, "2026-03-29T01:00:00"))
        )
    )
    bools = series([True, False])
    objects = series([1.0, None, "a"], dtype=object)
    strings = series(["a", None, "b"])
    for function, what in [
        (series_isna, "NaN and None"),
        (series_notna, "the opposite of isna"),
        (series_ffill, "the last value present"),
        (series_bfill, "the next value present"),
        (series_dropna, "the values present"),
    ]:
        name = function.__name__
        case = Case(
            f"pandas/series/{name}", function, f"Series.{name.removeprefix('series_')}: {what}."
        )
        case.call("float64 with gaps", gappy)
        case.call("all NaN", series([nan, nan]))
        case.call("empty", series([], dtype="float64"))
        case.call("int64", integers)
        case.call("bool", bools)
        case.call("object", objects)
        case.call("object None then NaN", series([None, nan, 1.0, None, nan], dtype=object))
        case.call("object NaN then None", series([nan, None], dtype=object))
        case.call("str", strings)
        if function is series_dropna:
            hourly = pd.date_range("2026-03-04", periods=4, freq="h")
            case.call("hourly, nothing missing", encode(pd.Series(np.arange(4.0), index=hourly)))
            case.call("hourly, first missing", encode(pd.Series([nan, 1, 2, 3], index=hourly)))
            case.call("hourly, second missing", encode(pd.Series([0, nan, 2, 3], index=hourly)))
            case.call(
                "hourly, every second missing", encode(pd.Series([0, nan, 2, nan], index=hourly))
            )
        cases.append(case)

    case = Case(
        "pandas/series/series_fillna",
        series_fillna,
        "Series.fillna with a number, an int, a bool (float64 becomes object), and of dtypes "
        "without NaN.",
    )
    case.call("float64, 0.0", gappy, 0.0)
    case.call("float64, int 1", gappy, 1)
    case.call("float64, False", gappy, False)
    case.call("int64, 0", integers, 0)
    case.call("bool, False", bools, False)
    case.call("object, False", objects, False)
    case.call("object, 0.0", objects, 0.0)
    case.call("str, text", strings, "z")
    case.call("nothing missing", a, 0.0)
    cases.append(case)

    case = Case(
        "pandas/series/series_interpolate",
        series_interpolate,
        "Series.interpolate by time and by position: np.interp of the missing values over the "
        "values present in np.argsort order of their times (equal times too), "
        "leading NaN kept, trailing NaN the last value.",
    )
    case.call("time", gappy, "time")
    case.call("time, uneven steps", gappy_uneven, "time")
    case.call("linear", gappy, "linear")
    case.call("linear, uneven steps", gappy_uneven, "linear")
    case.call("time without DatetimeIndex", a, "time")
    case.call("one value present", series([nan, 2.0, nan], index=_times(3)), "time")
    case.call("all NaN", series([nan, nan], index=_times(2)), "time")
    case.call("int64", integers, "linear")
    case.call("object", objects, "linear")
    rough_gappy = _rough(rng, 40)
    rough_gappy[rng.random(40) < 0.4] = nan
    case.call("rough", series(rough_gappy, index=_times(40, 917)), "time")
    # numpy sorts the int64 counts before np.interp makes floats of them: counts 1 ns
    # apart are one float64.
    close = pd.DatetimeIndex(np.array([3, 0, 2, 1]) + 1_750_000_000_000_000_000)
    case.call("times 1 ns apart, unsorted", series([1.0, 2.0, 3.0, nan], index=close), "time")
    # Equal times among the values present: np.argsort (quicksort) of their counts sets
    # the order of the ties, np.interp then takes the last of them at and after a tie.
    hour = 3_600_000_000_000
    start = 1_750_000_000_000_000_000
    tied = pd.DatetimeIndex(np.array([0, 0, hour]) + start)
    case.call("equal times, NaN after", series([1.0, 2.0, nan], index=tied), "time")
    tied = pd.DatetimeIndex(np.array([0, 0, 0, 2 * hour, hour]) + start)
    case.call("equal times, NaN between", series([1.0, 3.0, 2.0, 5.0, nan], index=tied), "time")
    tied = pd.DatetimeIndex(np.array([hour, 0, hour, 0, hour]) + start)
    case.call(
        "equal times, unsorted, NaN at a tie",
        series([1.0, 2.0, nan, 4.0, 3.0], index=tied),
        "time",
    )
    for n, distinct in ((40, 5), (300, 12), (1000, 3)):
        counts = rng.integers(0, distinct, n) * hour + start
        noisy = _rough(rng, n)
        noisy[rng.random(n) < 0.3] = nan
        case.call(
            f"{n} values on {distinct} times, unsorted, 3 in 10 NaN",
            series(noisy, index=pd.DatetimeIndex(counts)),
            "time",
        )
    with_nat = pd.DatetimeIndex(np.array([0, -(2**63), 10, 20]).view("M8[ns]"))
    case.call("NaT in the index", series([1.0, 2.0, 3.0, nan], index=with_nat), "time")
    case.call("NaT in the index, linear", series([1.0, 2.0, 3.0, nan], index=with_nat), "linear")
    case.call("empty object", series([], dtype=object), "linear")
    case.call("empty str, time", series([], dtype="str"), "time")
    case.call("str, time", series(["y"]), "time")
    case.call("int64, time", integers, "time")
    case.call("bool, time", series([True, False]), "time")
    cases.append(case)

    case = Case(
        "pandas/series/series_diff",
        series_diff,
        "Series.diff of float64 and int64 (to float64) with positive and negative periods.",
    )
    for periods in (1, 2, -1, 0, 9):
        case.call(f"float64, periods={periods}", a, periods)
        case.call(f"int64, periods={periods}", integers, periods)
    case.call("int64 that wraps", series([-(2**63), 1], dtype="int64"), 1)
    case.call("NaN and inf", mixed, 1)
    case.call("periods=-2**63", series([1.0, 2.0]), -(2**63))
    case.call("periods=2**63-1", series([1.0, 2.0]), 2**63 - 1)
    cases.append(case)

    case = Case(
        "pandas/series/series_shift",
        series_shift,
        "Series.shift: NaN in the places left, int64 to float64, bool to object.",
    )
    for periods in (1, -2, 0, 7):
        case.call(f"float64, periods={periods}", a, periods)
        case.call(f"int64, periods={periods}", integers, periods)
        case.call(f"bool, periods={periods}", bools, periods)
    case.call("periods=-2**63", series([1.0, 2.0]), -(2**63))
    case.call("periods=2**63-1", series([1.0, 2.0]), 2**63 - 1)
    for periods in (1, -1, 0):
        case.call(f"object, periods={periods}", series([1, "a", None], dtype=object), periods)
        case.call(f"empty int64, periods={periods}", series([], dtype="int64"), periods)
        case.call(f"empty bool, periods={periods}", series([], dtype=bool), periods)
    cases.append(case)

    case = Case(
        "pandas/series/series_to_numeric",
        series_to_numeric,
        "pd.to_numeric(errors='coerce'): numbers stay, times give their int64 counts; object "
        "and str values are parsed as floatify does, what is not a number is NaN, and the "
        "dtype follows what was seen (float, int, bool).",
    )
    numeric_texts = [
        ("int strings", ["1", "2"]),
        ("a fraction and a word", ["1.5", "x", None]),
        ("an int string and a word", ["1", "x"]),
        ("negative zero alone", ["-0"]),
        ("negative zero and a word", ["-0", "x"]),
        ("white space", [" 1 ", "\t2\n", "\x0b3\x0c", "\r4\r", "1 "]),
        ("other white space", ["\x1c2\x1c", "\x852", "\xa02", "\u20032", "\u30002"]),
        (
            "number forms",
            ["1e3", "1E5", "1.5e+3", ".5", "5.", "+5", "00012", "-12", "1e-400", "1e400"],
        ),
        ("an int with a sign", ["+5"]),
        ("an exponent alone", ["1e3"]),
        ("a point alone", ["5."]),
        ("leading zeros", ["0" * 40 + "1"]),
        ("no numbers", ["1_0", "0x10", "1,5", "", "  ", ".", "-", "+", "e5", "1e", "1e+"]),
        ("more that are no numbers", ["1 2", "+-1", "--1", "1.5.", "1e5.5", "1d5", "1.5f"]),
        ("digits of other scripts", ["\u0663", "1\u0663", "\uff11\uff12"]),
        ("infinities", ["INF", "Infinity", "-infinity", "+inf", "iNf", "inf"]),
        ("infinities with space", [" -inf ", "inf ", " inf", "infinite"]),
        ("NaN words", ["nan", "-nan", "+NaN", "nAn", "nan(1)", "nana"]),
        ("int64 ends", ["9223372036854775807", "-9223372036854775808"]),
        ("past int64 with a negative", ["9223372036854775808", "-1"]),
        ("past int64 with a word", ["9223372036854775808", "x"]),
        ("past uint64", ["18446744073709551616"]),
        ("below int64", ["-9223372036854775809"]),
        ("past int64 in float", ["1" + "0" * 30]),
        # Python's int() takes at most 4300 digits, leading zeros counted; then pandas
        # coerces. A fraction or an exponent is a float of any length.
        ("int strings of 4300 digits", ["1" * 4300, "-" + "1" * 4300, "0" * 4299 + "1"]),
        ("an int string of 4301 digits", ["1" * 4301]),
        ("an int string of 4301 digits with leading zeros", ["0" * 4300 + "1"]),
        ("an int string of 4301 digits with a sign", ["+" + "1" * 4301]),
        ("a fraction of 4301 digits", ["1" * 4301 + ".0", "1" * 4301 + "e0"]),
        ("a long fraction", ["1." + "0" * 300, "0.1", "123456789012345678901.5"]),
        ("true words", ["true", "True"]),
        ("all missing", [None, None]),
    ]
    for label, text_values in numeric_texts:
        case.call(f"str, {label}", series(text_values, dtype="str"))
    numeric_objects = [
        ("ints and None", [1, None]),
        ("ints", [1, 2]),
        ("a float and an int", [1.0, 2]),
        ("a bool and an int", [True, 1]),
        ("bools", [True, False]),
        ("a bool and a float", [True, 1.5]),
        ("a bool and None", [True, None]),
        ("a bool and an int string", [True, "1"]),
        ("a bool and a word", [True, "x"]),
        ("an int and NaN", [1, np.nan]),
        ("numpy scalars", [np.float64(1.5), np.int64(2)]),
        ("a numpy bool", [np.True_]),
        ("an int, a string and a float", [1, "2", 3.5]),
        ("NaN and a string", [np.nan, "1"]),
        ("a fraction and a word", [1.5, "a"]),
        ("an int and a word", [1, "a"]),
        ("None and a word", [None, "a"]),
        ("an int, None and a bool", [1, None, True]),
        ("int64 ends", [2**63 - 1, -(2**63)]),
        ("no values", []),
        ("an int string of 5001 digits with leading zeros", ["0" * 5000 + "1"]),
    ]
    for label, object_values in numeric_objects:
        case.call(f"object, {label}", series(object_values, dtype=object))
    case.call("float64", series([1.5, np.nan, -0.0]))
    case.call("int64", series([3, -1]))
    case.call("bool", series([True, False]))
    case.call("str, no values", series([], dtype="str"))
    case.call(
        "datetime64", encode(pd.Series(np.array([0, -(2**63), 5]).view("datetime64[ns]"), name="t"))
    )
    case.call("timedelta64", encode(pd.Series(pd.to_timedelta([1, 2]), index=[4, 2])))
    cases.append(case)

    case = Case(
        "pandas/series/series_astype",
        series_astype,
        "Series.astype(float, int, bool, object, str) as the reference converts: a str or "
        "object Series value by value with Python's float(), int() (to a C long), bool() "
        "and str() (floats as repr, missing values stay missing; a missing str is NaN for "
        "int() and true for bool()).",
    )
    case.call("int64 to float", integers, "float")
    case.call("bool to float", bools, "float")
    case.call("float64 to int", series([1.9, -1.9, 2.0, -0.0]), "int")
    case.call("float64 with NaN to int", gappy, "int")
    case.call("float64 to bool", series([0.0, -0.0, 2.0, nan]), "bool")
    case.call("object to float", series([1, None, 2.5], dtype=object), "float")
    case.call("object with a string to float", objects, "float")
    case.call("float64 to object", series([1.0, nan]), "object")
    case.call("bool to int", bools, "int")
    case.call(
        "object numeric strings to float", series(["1.125", "-2", None], dtype=object), "float"
    )
    case.call(
        "object strings Python's float reads",
        series([" 2 ", "1e3", "inf", "-NaN", "1_000.5", "+.5", True], dtype=object),
        "float",
    )
    for text in ("1__0", "_1", "1_", "0x10", "", "1.5.2", "nan_"):
        case.call(f"object string {text!r} to float", series(["1", text], dtype=object), "float")
    # Python's float(): digits of every script and Unicode white space are read, ASCII
    # control characters are not; the message shows repr() with its escapes.
    case.call(
        "object strings of other scripts and spaces to float",
        series(
            [
                "\uff11\uff10",
                "\u0662",
                "1\u0663",
                "\xa01",
                "\u30001\u2003",
                "\x851",
                "\uff11.\uff15",
            ],
            dtype=object,
        ),
        "float",
    )
    for text in (
        "\x1c1",
        "1\x1f",
        "1\x00",
        " 1\x00",
        "1\x00.25",
        "1\x7f",
        "\xa0",
        "1\u200b",
        "a'b",
        "\u0661\xa0\u0662",
    ):
        case.call(f"object string {text!r} to float", series([text], dtype=object), "float")
    nan = np.nan
    str_columns: list[list[str | None]] = [
        ["1", "2"],
        ["1", None],
        [None, "a"],
        ["a", None],
        [" 1 ", "1_0", "\u30001\u3000", "+7", "-0", "007"],
        ["1.5"],
        ["", "0"],
        ["\u0661\u0662", "\uff13"],
        ["1e3"],
        ["inf", "nan"],
        ["1__0"],
        ["1_"],
        ["x" * 210],
        ["1\x00"],
        ["\x1c1"],
        ["9" * 20],
        ["9223372036854775807", "-9223372036854775808"],
        ["9223372036854775808"],
        ["1" * 4301],
        ["0" * 4300 + "1"],
        ["True", "False"],
    ]
    for column in str_columns:
        first = str(column[0])
        named = repr(column) if len(repr(column)) < 80 else f"{first[:3]}... of {len(first)}"
        for dtype in ("float", "int", "bool"):
            case.call(f"str {named} to {dtype}", series(column), dtype)
    case.call("str, no values, to int", encode(pd.Series([], dtype="str")), "int")
    object_columns: list[list[object]] = [
        [1, 2.5, -2.5, True, 0],
        [1, None],
        [None, "a"],
        ["a", None],
        ["1", 2],
        [nan],
        [nan, "a"],
        [1.0, -0.0, ""],
        [2**63 - 1, -(2**63)],
        [1e20],
        [-9.3e18, 9.2e18],
        [np.inf],
        [-np.inf],
        ["1.5"],
        ["a"],
    ]
    for items in object_columns:
        for dtype in ("int", "bool"):
            case.call(f"object {items!r} to {dtype}", series(items, dtype=object), dtype)
    # int() changes Unicode digits and spaces to ASCII up to the first other character
    # (from U+007F), which ends the text as "?"; it reads that text up to a NUL and
    # checks the 4300 digits before it finds the NUL.
    nul_texts = [
        ("4301 zeros, NUL, n tilde", "0" * 4301 + "\x00\xf1"),
        ("4301 zeros, n tilde, NUL", "0" * 4301 + "\xf1\x00"),
        ("4301 zeros, NUL, an Arabic-Indic digit", "0" * 4301 + "\x00\u0661"),
        ("4300 zeros, NUL, n tilde", "0" * 4300 + "\x00\xf1"),
        ("4301 zeros, n tilde", "0" * 4301 + "\xf1"),
        ("1, NUL, n tilde", "1\x00\xf1"),
        ("1, DEL, NUL", "1\x7f\x00"),
    ]
    for label, text in nul_texts:
        case.call(f"object string {label} to int", series([text], dtype=object), "int")
    floats = [1.0, nan, 0.1, -0.0, 1e16, np.inf, -np.inf, 1e-5, 1.2345678901234568e17, 5e-324]
    case.call("float64 to str", series(floats), "str")
    case.call("int64 to str", series([1, -2, 2**63 - 1]), "str")
    case.call("bool to str", series([True, False]), "str")
    case.call("object to str", series([1, "a", None, 2.5, True, nan], dtype=object), "str")
    case.call("float64, no values, to str", series([], dtype=float), "str")
    cases.append(case)
    return cases


def _record_order() -> list[Case]:
    """Record sorting, duplicates, isin and the conversions."""
    nan = np.nan
    cases = []
    unique = series([3.0, 1.0, nan, 2.0], index=[30, 10, 40, 20], name="u")
    repeated = series([1.0, 2.0, 1.0, -0.0, 0.0, nan, nan, 3.0], index=list("abcdefgh"))
    case = Case(
        "pandas/series/series_sort_index",
        series_sort_index,
        "Series.sort_index of unique, sorted, str and datetime labels.",
    )
    case.call("unsorted ints", unique)
    case.call("unsorted ints descending", unique, False)
    case.call("sorted", series([1.0, 2.0], index=[1, 2]))
    case.call("str labels", series([1.0, 2.0, 3.0], index=["b", "c", "a"]))
    case.call(
        "datetimes",
        encode(pd.Series([1.0, 2.0, 3.0], index=_times(3)[[2, 0, 1]])),
    )
    case.call("sorted with repeated labels", series([1.0, 2.0, 3.0], index=[1, 1, 2]))
    # Python ints of an object index compare exactly, also past 2**53 and with floats.
    big = 2**53
    for keys in ([big + 1, big, big], [big, big + 1], [big + 1, big], [big + 1, float(big), big]):
        object_index = pd.Index(keys, dtype=object)
        case.call(f"object labels {keys}", encode(pd.Series(range(len(keys)), index=object_index)))
    # Repeated labels end where numpy's argsort leaves them: x86-simd-sort for int64 and
    # float64, numpy's introsort for datetime64 and bool, the generic one for str.
    rng = _rng(40)
    case.call("a repeated int label", series([1.0, 2.0, 3.0], index=[3, 1, 3]))
    case.call("a repeated int label, descending", series([1.0, 2.0, 3.0], index=[3, 1, 3]), False)
    times = _times(6)
    for n in (20, 40, 300):
        positions = np.arange(n, dtype=float)
        labels: dict[str, Any] = {
            "ints": rng.integers(0, 4, n),
            "floats with zeros of both signs and NaN": rng.choice(
                np.array([0.0, -0.0, 1.5, nan]), n
            ),
            "datetimes": times[rng.integers(0, 6, n)],
            "str": np.array([f"k{v}" for v in rng.integers(0, 4, n)], dtype=object),
            "bools": rng.integers(0, 2, n).astype(bool),
        }
        for kind, index in labels.items():
            for ascending in (True, False):
                order = "" if ascending else ", descending"
                case.call(
                    f"{n} {kind} of few kinds{order}",
                    encode(pd.Series(positions, index=index)),
                    ascending,
                )
    mostly = np.where(rng.random(1000) < 0.9, 0, rng.integers(-5, 5, 1000))
    case.call(
        "1000 int labels, nine in ten equal (numpy's quicksort falls back to std::sort)",
        series(np.arange(1000, dtype=float), index=mostly),
    )
    cases.append(case)

    case = Case(
        "pandas/series/series_sort_values",
        series_sort_values,
        "Series.sort_values: nargsort of the values, NaN last; the Series as it is for an "
        "order of every position, else the values and `index[indexer]` (no freq).",
    )
    case.call("with NaN", unique)
    case.call("descending", unique, False)
    case.call("str", series(["b", "a", "c"]))
    rng = _rng(41)
    for n in (20, 300):
        index = np.arange(n) * 10
        values = {
            "ints": rng.integers(0, 4, n),
            "floats with NaN": rng.choice(np.array([0.0, -0.0, 1.5, nan]), n),
            "bools": rng.integers(0, 2, n).astype(bool),
            "str": np.array([f"k{v}" for v in rng.integers(0, 4, n)], dtype=object),
            "sorted ints": np.sort(rng.integers(0, 4, n)),
            "sorted bools": np.sort(rng.integers(0, 2, n).astype(bool)),
        }
        for kind, data in values.items():
            for ascending in (True, False):
                order = "" if ascending else ", descending"
                case.call(
                    f"{n} {kind} of few kinds{order}",
                    series(data, index=index),
                    ascending,
                )
    # Python ints of an object Series compare exactly; a numpy float, or a numpy int with
    # a float, converts both to float64 (numpy's promotion).
    big = 2**53
    objects: list[list[Any]] = [
        [big + 1, big, big],
        [big + 1, float(big), big],
        [float(big), big + 1, big],
        [big - 1, 2.0**53 - 0.5, big],
        [-(2**63), -(2.0**63), 2.0**63, 2**63 - 1, -1e19, -(2**63)],
        [True, 0.5, False, 1],
        [-2, -2.5, -2],
        [-2.5, -2, -2.5],
        [np.float64(big), big + 1, np.float64(big)],
        [big + 1, np.float64(big), big + 1],
        [np.int64(big + 1), float(big), np.int64(big + 1)],
        [np.int64(big + 1), big, np.int64(big)],
    ]
    for items in objects:
        shown = [f"{type(v).__name__}({v})" for v in items]
        case.call(f"object {', '.join(shown)}", series(items, dtype=object))
    # An order of every position returns the Series as it is (the same index, its stop
    # kept); another order takes `index[indexer]`, which clears the freq of a
    # DatetimeIndex where `take` would keep or infer one.
    stepped = pd.RangeIndex(1, 6, 3)
    case.call("ties in order on RangeIndex(1, 6, 3)", series([0.0, 0.0], index=stepped))
    case.call("in order on RangeIndex(1, 6, 3)", series([0.0, 1.0], index=stepped))
    case.call("reversed on RangeIndex(1, 6, 3)", series([1.0, 0.0], index=stepped))
    hourly = pd.date_range("2026-03-04", periods=2, freq="h")
    case.call("reversed on an hourly DatetimeIndex", series([1.0, 0.0], index=hourly))
    case.call("in order on an hourly DatetimeIndex", series([0.0, 1.0], index=hourly))
    three = pd.date_range("2026-03-04", periods=3, freq="h")
    case.call("descending on an hourly DatetimeIndex", series([0.0, 1.0, 2.0], index=three), False)
    cases.append(case)

    for function in (series_duplicated, series_drop_duplicates):
        name = function.__name__
        case = Case(
            f"pandas/series/{name}",
            function,
            f"Series.{name.removeprefix('series_')} with keep first, last and False: zeros of "
            "both signs are one value, NaN is one value.",
        )
        for keep in ("first", "last", False):
            case.call(f"floats, keep={keep}", repeated, keep)
            case.call(f"strings, keep={keep}", series(["a", "b", "a", None, None]), keep)
            case.call(f"ints, keep={keep}", series([1, 2, 1, 1]), keep)
            case.call(
                f"object None and NaN, keep={keep}",
                series([None, nan, None, 1.0, nan], dtype=object),
                keep,
            )
        cases.append(case)

    case = Case(
        "pandas/series/index_duplicated",
        index_duplicated,
        "Index.duplicated (an array) as the reference drops repeated labels.",
    )
    for keep in ("first", "last", False):
        case.call(f"ints, keep={keep}", series([0.0] * 5, index=[3, 1, 3, 2, 1])["index"], keep)
        case.call(f"datetimes, keep={keep}", encode(_times(3)[[0, 1, 0]]), keep)
        case.call(
            f"object None and NaN, keep={keep}",
            encode(pd.Index([None, nan, 1, None], dtype=object)),
            keep,
        )
    cases.append(case)

    case = Case(
        "pandas/series/index_equals",
        index_equals,
        "Index.equals: the labels in order, NaN equal to NaN. array_equivalent compares a "
        "float64 Index with a numeric one of the same nonzero length by numpy and returns "
        "np.bool_; every other pair gives a Python bool.",
    )
    floats = [nan, -0.0, 0.0, nan, 1.0]
    pairs: list[tuple[str, pd.Index, pd.Index]] = [
        ("floats with NaN and zeros, reversed", pd.Index(floats), pd.Index(floats[::-1])),
        ("floats with NaN, equal", pd.Index([nan, 1.0]), pd.Index([nan, 1.0])),
        ("zeros of both signs", pd.Index([-0.0]), pd.Index([0.0])),
        ("floats and ints, equal", pd.Index([1.0, 2.0]), pd.Index([1, 2])),
        ("ints and floats, equal", pd.Index([1, 2]), pd.Index([1.0, 2.0])),
        ("floats and a RangeIndex", pd.Index([0.0, 1.0]), pd.RangeIndex(2)),
        ("a RangeIndex and floats", pd.RangeIndex(2), pd.Index([0.0, 1.0])),
        ("floats and bools", pd.Index([1.0]), pd.Index([True])),
        ("bools and floats", pd.Index([True, False]), pd.Index([1.0, 0.0])),
        ("bools and ints", pd.Index([True, False]), pd.Index([1, 0])),
        ("ints and bools, 2 and True", pd.Index([2]), pd.Index([True])),
        ("ints past 2**53 and floats", pd.Index([2**53 + 1]), pd.Index([2.0**53])),
        ("floats and ints past 2**53", pd.Index([2.0**53]), pd.Index([2**53 + 1])),
        ("ints and ints past 2**53", pd.Index([2**53 + 1]), pd.Index([2**53])),
        ("floats with NaN and ints", pd.Index([nan]), pd.Index([1])),
        ("ints and floats -0.0", pd.Index([0]), pd.Index([-0.0])),
        ("floats and datetimes", pd.Index([1.0, 2.0]), _times(2)),
        ("floats and object floats", pd.Index([1.0]), pd.Index([1.0], dtype=object)),
        ("object floats and floats", pd.Index([1.0], dtype=object), pd.Index([1.0])),
        ("floats and str", pd.Index([1.0]), pd.Index(["a"])),
        ("floats of other lengths", pd.Index([1.0]), pd.Index([1.0, 2.0])),
        ("no floats", pd.Index([], dtype=float), pd.Index([], dtype=float)),
        ("ints, unequal", pd.Index([1, 2]), pd.Index([1, 3])),
        ("RangeIndex, equal", pd.RangeIndex(3), pd.RangeIndex(3)),
        ("str, equal", pd.Index(["a"]), pd.Index(["a"])),
        ("datetimes, equal", _times(2), _times(2)),
    ]
    for label, left, right in pairs:
        case.call(label, encode(left), encode(right))
    cases.append(case)

    case = Case(
        "pandas/series/series_isin",
        series_isin,
        "Series.isin of floats, ints and strings: numbers equal across types, NaN finds NaN.",
    )
    case.call("floats", repeated, [1.0, 0.0])
    case.call("floats and NaN", repeated, [nan])
    case.call("floats and an int", repeated, [2])
    case.call("ints and a float", series([1, 2, 3]), [2.0, 5])
    case.call("strings", series(["a", "b", None]), ["b", "z"])
    case.call("nothing", repeated, [])
    case.call("ints and True", series([-(2**63), 1, 0, 2]), [True])
    case.call("floats and True", series([-1.0, -0.0, 1.0]), [True])
    case.call("floats and False", series([-1.0, -0.0, 1.0]), [False])
    case.call("bools and 1", series([True, False]), [1])
    case.call("bools and 0.0", series([True, False]), [0.0])
    cases.append(case)

    case = Case(
        "pandas/series/series_to_numpy",
        series_to_numpy,
        "Series.to_numpy of float64, int64 and bool, and with dtype=float: read-only where "
        "no copy is made (no dtype, float64 as float), writable after a conversion; object "
        "and str to float by numpy's cast of each value, Python's float().",
    )
    case.call("float64", repeated)
    case.call("int64", series([1, 2]))
    case.call("bool", series([True, False]))
    case.call("int64 as float", series([1, 2]), "float")
    case.call("bool as float", series([True, False]), "float")
    case.call("float64 as float", series([1.5, np.nan]), "float")
    # numpy's object cast to float, value by value: Python's float(), None as NaN.
    case.call("object numeric strings as float", series(["1", "2"], dtype=object), "float")
    case.call(
        "object True, '1.5', 2, None, NaN as float",
        series([True, "1.5", 2, None, np.nan], dtype=object),
        "float",
    )
    case.call("object '1', 'a' as float", series(["1", "a"], dtype=object), "float")
    case.call("object '' as float", series([""], dtype=object), "float")
    case.call("empty object as float", series([], dtype=object), "float")
    case.call("str '1', None as float", series(["1", None]), "float")
    case.call("str ' 1_0 ', Arabic-Indic one as float", series([" 1_0 ", "١"]), "float")
    case.call("str '1', 'a' as float", series(["1", "a"]), "float")
    case.call("empty str as float", series([], dtype="str"), "float")
    cases.append(case)

    case = Case(
        "pandas/series/series_to_dict",
        series_to_dict,
        "Series.to_dict as a list of label and value pairs: a repeated label keeps its first "
        "place and the last value.",
    )
    case.call("str labels", repeated)
    case.call("RangeIndex", series([1.5, 2.5]))
    case.call("repeated labels", series([1.0, 2.0, 3.0], index=[1, 2, 1]))
    case.call("int64 values", series([1, 2], index=["a", "b"]))
    case.call("bool values", series([True, False], index=["a", "b"]))
    case.call("str values", series(["x", None], index=["a", "b"]))
    case.call("NaN labels", series([1, 2, 3], index=[nan, 2.0, nan]))
    cases.append(case)
    return cases


def _call_views_kept(cases: list[Case]) -> None:
    """Call operations on views of step 2.

    pandas returns a view (the stride stays) where the values and their order do not
    change, else a new array (stride 1).
    """
    by_name = {case.name.rsplit("/", 1)[-1]: case for case in cases}
    signs = [0.0, 0.0, -1.0, -0.0, 0.0, -1.0, -0.0, -0.0, -1.0]
    view = series(signs, stride=2)
    ints = series([3, 1, 2, 5], stride=2)
    flags = series([True, False, True, True], stride=2)
    holes = series([1.0, np.nan, 3.0, 4.0], stride=2)
    ordered = series([1.0, 2.0, 3.0, 5.0], stride=2)
    calls: list[tuple[str, str, tuple[Any, ...]]] = [
        ("series_dropna", "no missing value", (view,)),
        ("series_dropna", "a missing value", (holes,)),
        ("series_astype", "float64 to float", (view, "float")),
        ("series_astype", "int64 to int", (ints, "int")),
        ("series_astype", "int64 to float", (ints, "float")),
        ("series_take", "every position", (view, list(range(9)))),
        ("series_take", "every position reversed", (view, list(range(8, -1, -1)))),
        ("series_iloc", "every position", (view, list(range(9)))),
        ("series_iloc", "every position, counted from the end", (ints, [-4, -3, -2, -1])),
        ("series_reindex", "its own labels", (view, encode(pd.RangeIndex(9)))),
        ("series_reindex", "its own labels as a list", (ints, [0, 1, 2, 3])),
        ("series_fillna", "no missing value", (view, 0.0)),
        ("series_fillna", "a missing value", (holes, 0.0)),
        ("series_ffill", "float64", (view,)),
        ("series_ffill", "int64", (ints,)),
        ("series_bfill", "bool", (flags,)),
        ("series_bfill", "float64", (ordered,)),
        ("series_clip", "bounds that clip nothing", (view, -5.0, 5.0)),
        ("series_clip", "a bound that clips", (view, -0.5, None)),
        ("series_shift", "periods=0", (view, 0)),
        ("series_shift", "periods=1", (ints, 1)),
        ("series_sort_index", "sorted labels", (view,)),
        ("series_sort_values", "sorted values", (ordered,)),
        ("series_sort_values", "unsorted values", (ints,)),
        ("series_drop_duplicates", "no duplicates", (ordered,)),
        ("series_drop_duplicates", "duplicates", (view,)),
        ("series_filter", "a mask true everywhere", (view, np.ones(9, dtype=bool))),
        ("series_filter", "a mask with one false", (ints, np.array([True, True, False, True]))),
        ("series_interpolate", "int64", (ints, "linear")),
        ("series_interpolate", "float64 without NaN", (ordered, "linear")),
        # loc of a list reindexes: a new array even for every label in order.
        ("series_loc", "a list of every label in order", (ordered, [0, 1, 2, 3])),
    ]
    for name, label, args in calls:
        by_name[name].call(f"a view of step 2, {label}", *args)
    # A repeated label: a slice (a view) on a monotonic increasing index, else a new array.
    for labels in ([0, 0, 1, 1], [1, 1, 0, 0], [0, 1, 0, 1]):
        repeated = series([1.0, 2.0, 3.0, 4.0], index=labels, stride=2)
        by_name["series_loc"].call(
            f"a view of step 2, labels {labels}, a repeated label", repeated, 0
        )
        by_name["series_loc"].call(f"a view of step 2, labels {labels}, a list", repeated, [0])


def record() -> list[Case]:
    """Record all cases of the target."""
    cases = [*_record_reductions(), *_record_selection(), *_record_elementwise(), *_record_order()]
    _call_views_kept(cases)
    return cases
