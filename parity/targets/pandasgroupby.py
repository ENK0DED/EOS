"""Golden cases of ``Series.groupby`` and ``Series.rolling`` as the reference uses them.

pandas 3.1.2 with numpy 2.4.6, as the reference environment holds it
(``rust/crates/eos-pandas``). Every recorded function takes and returns the plain forms
of ``parity/pandascodec.py``.

The reference groups float64 values by an array of hours or dates and by a column
(``sum``, ``mean``, ``count``, ``size``, ``transform("mean")``), and takes a rolling
quantile of hourly values (``rolling(window, min_periods=n).quantile(q)``). The inputs
hold NaN values and keys, empty and single groups, unsorted keys of int64, str, bool and
datetime64, values of very different magnitude (to pin ``np.add.reduceat`` of sorted keys
without NaN and the Kahan sum of the Cython kernels otherwise), zeros of both signs and
infinities.
"""

from typing import Any, Optional

import numpy as np
import pandas as pd

from parity.case import Case
from parity.pandascodec import decode, encode, frame, series
from parity.targets.pandasseries import _rng, _rough, _times


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def groupby_aggregate(series: dict[str, Any], keys: Any, how: str) -> Any:
    """Return ``series.groupby(keys).<how>()`` of an array or a Series of keys."""
    return encode(getattr(decode(series).groupby(decode(keys)), how)())


def groupby_frame(frame: dict[str, Any], keys: Any, how: str) -> Any:
    """Return ``frame.groupby(keys).<how>()``; ``keys=None`` groups by ``level=0``."""
    target = decode(frame)
    grouped = target.groupby(level=0) if keys is None else target.groupby(decode(keys))
    return encode(getattr(grouped, how)())


def groupby_named(frame: dict[str, Any], key: str, aggregations: dict[str, list[str]]) -> Any:
    """Return ``frame.groupby(key).agg(name=(column, how), ...)``."""
    named = {name: (column, how) for name, (column, how) in aggregations.items()}
    return encode(decode(frame).groupby(key).agg(**named))


def groupby_cumcount(frame: dict[str, Any], keys: list[str]) -> Any:
    """Return ``frame.groupby(keys).cumcount()``."""
    return encode(decode(frame).groupby(keys).cumcount())


def groupby_transform(series: dict[str, Any], keys: Any) -> Any:
    """Return ``series.groupby(keys).transform("mean")``."""
    return encode(decode(series).groupby(decode(keys)).transform("mean"))


def rolling_quantile(
    series: dict[str, Any], window: int, q: float, min_periods: Optional[int] = None
) -> Any:
    """Return ``series.rolling(window, min_periods).quantile(q)``."""
    return encode(decode(series).rolling(window, min_periods=min_periods).quantile(q))


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------
_ZEROS = [0.0, -0.0, -0.0, 0.0, -1.0, -0.0, -0.0, -1.0, -1.0]


def _grouped() -> list[tuple[str, dict[str, Any], Any]]:
    """Return labelled Series with their keys."""
    rng = _rng(21)
    nan = np.nan
    n = 240
    rough = _rough(rng, n)
    rough[rng.integers(0, n, 20)] = nan
    times = _times(n, step_s=3600)
    hours = series(times.hour.to_numpy().astype(np.int64))
    dates = series(times.normalize().to_numpy())
    magnitudes = np.tile([1e16, 1.0, -1e16, 1.0, 3.0], 6)
    return [
        ("rough float64 by hour", series(rough, index=times), hours | {"index": encode(times)}),
        ("rough float64 by date", series(rough, index=times), dates | {"index": encode(times)}),
        ("magnitudes by 3 keys", series(magnitudes), series(np.arange(30) % 3)),
        ("unsorted str keys", series([1.0, 2.0, nan, 4.0, 5.0]), series(["b", "a", "b", "c", "a"])),
        ("float keys with NaN", series([1.0, 2.0, 3.0, 4.0]), series([2.5, nan, 2.5, -1.0])),
        ("bool keys", series([1.0, 2.0, 3.0]), series([True, False, True])),
        ("all NaN in a group", series([nan, nan, 1.0]), series([1, 1, 2])),
        ("one value", series([2.5]), series([0])),
        ("empty", series([], dtype="float64"), series([], dtype="int64")),
        ("zeros of both signs", series([-0.0, -0.0, 0.0, -0.0]), series([0, 0, 1, 1])),
        ("infinities", series([np.inf, 1.0, -np.inf, np.inf, nan]), series([0, 0, 1, 1, 2])),
        ("int64 values", series([1, 2, 3, 2**62, 2**62]), series([0, 1, 0, 2, 2])),
        ("named keys", series([1.0, 2.0, 3.0], name="v"), series([1, 2, 1], name="hour")),
        ("an array of keys", series([1.0, 2.0, 3.0]), np.array([5, 4, 5])),
        # A Series of keys is aligned on the labels of the grouped Series.
        ("Series keys on a shuffled index", series([1.0, 2.0]), series([1, 0], index=[1, 0])),
        ("Series keys on part of the index", series([1.0, 2.0, 3.0]), series([1, 0], index=[2, 0])),
        (
            "object keys of strings",
            series([1.0, 2.0]),
            series(["b", "a"], dtype=object, name="key"),
        ),
        ("1, 1e16 and -1e16 in one sorted group", series([1.0, 1e16, -1e16]), series([0, 0, 0])),
        ("1e308 twice and 1 by key 1", series([1e308, 1e308, 1.0, 1.0]), series([1, 1, 0, 1])),
        # np.maximum.reduceat and np.minimum.reduceat of a view take numpy's strided
        # loop, of an array its vector loop: the sign of a zero result differs.
        ("zeros of both signs, one key, contiguous", series(_ZEROS), series([1] * 9)),
        (
            "zeros of both signs, one key, a view of step 2",
            series(_ZEROS, stride=2),
            series([1] * 9),
        ),
    ]


def _record_groupby() -> list[Case]:
    """Record the aggregations and the transform of groupby."""
    case = Case(
        "pandas/groupby/groupby_aggregate",
        groupby_aggregate,
        "Series.groupby(keys).sum/mean/count/size/max/min(): sorted keys, missing keys "
        "left out, a Series of keys aligned on the labels. sum and mean of float64 go "
        "through np.add.reduceat for sorted keys without NaN (_reduceat_aggregate), else "
        "add with Kahan's compensation in the order of the values (group_sum, group_mean); "
        "size counts NaN values, count does not; max and min of float64 go through "
        "np.maximum.reduceat and np.minimum.reduceat in the same case (numpy's loop, "
        "vector or strided by the step of the array, decides the sign of a zero), else "
        "keep the first of equal values (group_max, group_min). Hours are int64 here: "
        "DatetimeIndex.hour of the reference is int32, which the port does not hold.",
    )
    for label, values, keys in _grouped():
        for how in ("sum", "mean", "count", "size", "max", "min"):
            case.call(f"{label}, {how}", values, keys, how)
    for how in ("max", "min", "count", "size"):
        case.call(f"bool values, {how}", series([True, False, False]), series([0, 0, 1]), how)
    case.call("keys of another length", series([1.0, 2.0]), np.array([1, 2, 3]), "sum")
    case.call(
        "Series keys on a duplicate index",
        series([1.0, 2.0]),
        series([1, 0, 1], index=[0, 1, 1]),
        "sum",
    )
    cases = [case]

    case = Case(
        "pandas/groupby/groupby_frame",
        groupby_frame,
        "DataFrame.groupby(keys, a column label or level=0).sum/mean/max/min/count(): every column "
        "aggregated, the kernel chosen once per block (a NaN in any column of a block "
        "rules out np.add.reduceat for all of it); np.maximum.reduceat and "
        "np.minimum.reduceat of a block whose rows are not next to each other take "
        "numpy's strided loop. The blocks of the "
        "frame are kept, each a new array: in C order (columns x groups) from reduceat "
        "and from count, in Fortran order from the Cython kernels (they fill groups x "
        "columns in C order). size() is an unnamed int64 Series of the rows of each "
        "group, by the keys, missing keys left out.",
    )
    nan = np.nan
    frames = [
        (
            "dict of float columns",
            frame({"err": [1.0, 2.0, nan, 4.0], "price": [5.0, 6.0, 7.0, 8.0]}),
        ),
        ("bool columns", frame({"a": [True, False, False, True], "b": [False, False, True, True]})),
    ]
    for label, value in frames:
        hours = series([3, 1, 3, 1], name="hour")
        for keys, by in ((hours, "by a Series"), (None, "by level 0")):
            for how in ("sum", "mean", "max", "min") if "float" in label else ("max", "min"):
                case.call(f"{label}, {by}, {how}", value, keys, how)
    on_dates = frame({"a": [1.0, 2.0, 3.0]}, index=pd.Index([2, 1, 2], name="day"))
    case.call("an index with a name, by level 0, max", on_dates, None, "max")
    sibling = {"x": [1.0, 1e16, -1e16], "y": [nan, 2.0, 3.0]}
    for index in ([0, 0, 0], None):
        for how in ("sum", "mean", "max", "min", "count"):
            case.call(
                f"one block, a NaN in a sibling column, index {index}, {how}",
                frame(sibling, index=index),
                None,
                how,
            )
    zeros = frame({"x": [-0.0, 0.0, 0.0], "y": [nan, 1.0, 2.0]}, index=[0, 0, 0])
    for how in ("max", "min"):
        case.call(f"zeros, a NaN in a sibling column, {how}", zeros, None, how)
    # A 2-D array in C order taken without a copy: its block (the transposed array)
    # holds the rows with a step of 2.
    stepped = np.array([_ZEROS, [1.0] * 9]).T.copy()
    view = encode(pd.DataFrame(stepped, index=[1] * 9, copy=False))
    if view["blocks"] != [{"columns": [0, 1], "strides": [1, 2]}]:
        raise ValueError(f"the block of rows with a step of 2 is {view['blocks']}")
    for how in ("max", "min", "sum", "count"):
        case.call(f"zeros of both signs, a block of rows with a step of 2, {how}", view, None, how)
    days = frame(
        {"day": ["b", "a", "b", None, "a"], "raw": [1.0, nan, 3.0, 4.0, 5.0], "n": [1, 2, 3, 4, 5]},
        index=[10, 11, 12, 13, 14],
    )
    case.call("str column with a missing key, by the column, size", days, "day", "size")
    case.call("str column, by an int column, size", days, "n", "size")
    case.call("by a Series, size", frames[0][1], series([3, 1, 3, 1], name="hour"), "size")
    case.call("by an array, size", frames[0][1], np.array([2, 2, 1, 1]), "size")
    # A column label that is also the index name is ambiguous; the index name alone
    # groups by the index; an Index keeps its dtype, a Series of object strings is
    # inferred to str.
    x_twice = pd.DataFrame({"x": [2, 1]}, index=pd.Index([1, 1], name="x"))
    case.call("a label that is a column and the index name, size", encode(x_twice), "x", "size")
    named_index = pd.DataFrame({"v": [2, 1, 2]}, index=pd.Index(["b", "a", "b"], name="k"))
    case.call("the index name as the label, size", encode(named_index), "k", "size")
    case.call("a missing label, size", encode(named_index), "z", "size")
    objects = pd.DataFrame({"x": [1, 1]}, index=pd.Index(["a", "a"], dtype=object, name="key"))
    case.call("an object index of strings, by level 0, size", encode(objects), None, "size")
    explicit = encode(pd.Index(["b", "a"], dtype=object, name="g"))
    case.call("by an object Index of strings, size", encode(objects), explicit, "size")
    strings = encode(pd.Series(["b", "a"], dtype=object, name="g", index=objects.index))
    case.call("by an object Series of strings, size", encode(objects), strings, "size")
    big = 2**53
    ints = encode(pd.DataFrame({"k": pd.Series([big + 1, big, big], dtype=object), "v": [1, 2, 3]}))
    case.call("object ints past 2**53, by the column, size", ints, "k", "size")
    case.call("an index with a name, by level 0, size", on_dates, None, "size")
    case.call("no columns, by level 0, size", frame({}, index=[2, 1, 2]), None, "size")
    case.call(
        "no rows, by a column, size", frame({"day": pd.Series([], dtype="str")}), "day", "size"
    )
    cases.append(case)

    case = Case(
        "pandas/groupby/groupby_named",
        groupby_named,
        "DataFrame.groupby(key).agg(name=(column, how)): one column per name in their "
        "order, each a block of its own; object keys of strings give a str index.",
    )
    days = frame({"day": ["b", "b", "a"], "raw": [1.0, 2.0, nan], "measured": [3.0, 4.0, 5.0]})
    named = {"raw": ["raw", "sum"], "actual": ["measured", "sum"], "n": ["raw", "size"]}
    case.call("sum and size by day", days, "day", named)
    case.call("missing column", days, "day", {"x": ["nope", "sum"]})
    case.call(
        "two missing columns, one of them twice, unsorted",
        days,
        "day",
        {"a": ["z", "sum"], "b": ["m", "size"], "c": ["z", "max"], "d": ["raw", "sum"]},
    )
    case.call("no aggregation", days, "day", {})
    # Missing labels of mixed types: inferred as Index(list) infers them, then numbers,
    # strings and missing values (safe_sort, _sort_mixed).
    mixed: list[list[Any]] = [
        [2, "z"],
        [None, "z"],
        ["z", np.nan, 1.5, True, 3],
        [2, 1.5, True],
        ["b2", "a2", 1],
        [2, None],
        [None, 2, "raw"],
        [1.5, "z"],
        [True, "z"],
        [None, True],
        ["raw", None, 2.5],
        [3, 1, None, "z", "y"],
        ["raw", "z", None],
        [2, 1.5],
        [True, False],
        [None],
        [None, None],
        [2, 3, 2],
        [1.5, np.nan],
        ["z", None, np.nan],
    ]
    for labels in mixed:
        specs = {f"k{i}": [label, "sum"] for i, label in enumerate(labels)}
        case.call(f"missing labels {labels}", days, "day", specs)
    case.call(
        "missing labels None and NaN, two functions",
        days,
        "day",
        {"k0": [None, "sum"], "k1": [np.nan, "max"]},
    )
    case.call(
        "missing labels NaN twice", days, "day", {"k0": [np.nan, "sum"], "k1": [np.nan, "sum"]}
    )
    # Each named column is aggregated as a Series: the NaN of another column does not
    # rule out np.add.reduceat (1 + (1e16 - 1e16) is 1, Kahan's sum 0).
    sibling_days = frame({"k": [0, 0, 0], "x": [1.0, 1e16, -1e16], "y": [nan, 2.0, 3.0]})
    case.call(
        "a NaN in a sibling column", sibling_days, "k", {"a": ["x", "sum"], "b": ["y", "sum"]}
    )
    cases.append(case)

    case = Case(
        "pandas/groupby/groupby_cumcount",
        groupby_cumcount,
        "DataFrame.groupby(keys).cumcount(): the rows before each one with the same keys; "
        "float64 with NaN for a row with a missing key.",
    )
    rows = frame({"date": ["x", "x", "y", "x", "x"], "hour": [1, 1, 1, 2, 1]})
    case.call("two keys", rows, ["date", "hour"])
    case.call("one key", rows, ["date"])
    case.call(
        "a missing key", frame({"d": ["x", "x", None, "y", "x"], "h": [1, 1, 2, 1, 2]}), ["d", "h"]
    )
    case.call("no keys", rows, [])
    case.call("no keys, no rows", frame({"d": pd.Series([], dtype="float64")}), [])
    cases.append(case)

    case = Case(
        "pandas/groupby/groupby_transform",
        groupby_transform,
        'Series.groupby(keys).transform("mean") puts the mean of each group in the '
        "places of its values, NaN for a missing key.",
    )
    for label, values, keys in _grouped():
        case.call(label, values, keys)
    cases.append(case)
    return cases


def _record_rolling() -> list[Case]:
    """Record the rolling quantile."""
    rng = _rng(22)
    nan = np.nan
    rough = _rough(rng, 200)
    rough[rng.integers(0, 200, 15)] = nan
    ties = np.round(rng.standard_normal(60), 0)
    ties[ties == 0] = rng.choice(np.array([0.0, -0.0]), int((ties == 0).sum()))
    case = Case(
        "pandas/groupby/rolling_quantile",
        rolling_quantile,
        "Series.rolling(window, min_periods).quantile(q) keeps the window in a skip list "
        "and interpolates vlow + (vhigh - vlow) * fraction; NaN below min_periods.",
    )
    inputs = [
        ("rough float64 of 200 with NaN", series(rough, index=_times(200, step_s=3600))),
        ("ties and zeros of both signs", series(ties)),
        ("NaN at both ends and inside", series([nan, 1.0, nan, 3.0, 2.0, nan, 5.0, nan])),
        ("all NaN", series([nan, nan, nan])),
        ("empty", series([], dtype="float64")),
        ("one value", series([2.5])),
        ("infinities", series([np.inf, 1.0, -np.inf, 2.0, np.inf, np.inf])),
        ("int64", series([3, 1, 2, 5, 4])),
    ]
    for label, value in inputs:
        for window, min_periods in ((1, None), (3, None), (3, 1), (24, 12), (5, 5)):
            for q in (0.0, 0.25, 0.5, 0.9, 1.0):
                case.call(
                    f"{label}, window {window}, min_periods {min_periods}, q={q}",
                    value,
                    window,
                    q,
                    min_periods=min_periods,
                )
    case.call("random q", inputs[0][1], 24, float(rng.random()), min_periods=6)
    case.call("min_periods above the window", inputs[2][1], 2, 0.5, min_periods=3)
    case.call("q above 1", inputs[2][1], 2, 1.5)
    case.call("q below 0", inputs[2][1], 2, -0.5)
    case.call("window 0", inputs[2][1], 0, 0.5)
    return [case]


def record() -> list[Case]:
    """Record all cases of the target."""
    return [*_record_groupby(), *_record_rolling()]
