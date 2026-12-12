"""Golden cases of ``Series.groupby`` and ``Series.rolling`` as the reference uses them.

pandas 3.1.1 with numpy 2.4.6, as the reference environment holds it
(``rust/crates/eos-pandas``). Every recorded function takes and returns the plain forms
of ``parity/pandascodec.py``.

The reference groups float64 values by an array of hours or dates and by a column
(``sum``, ``mean``, ``count``, ``size``, ``transform("mean")``), and takes a rolling
quantile of hourly values (``rolling(window, min_periods=n).quantile(q)``). The inputs
hold NaN values and keys, empty and single groups, unsorted keys of int64, str, bool and
datetime64, values of very different magnitude (to pin the Kahan sum of the Cython
kernels), zeros of both signs and infinities.
"""

from typing import Any, Optional

import numpy as np

from parity.case import Case
from parity.pandascodec import decode, encode, series
from parity.targets.pandasseries import _rng, _rough, _times


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def groupby_aggregate(series: dict[str, Any], keys: Any, how: str) -> Any:
    """Return ``series.groupby(keys).<how>()`` of an array or a Series of keys."""
    return encode(getattr(decode(series).groupby(decode(keys)), how)())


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
    ]


def _record_groupby() -> list[Case]:
    """Record the aggregations and the transform of groupby."""
    case = Case(
        "pandas/groupby/groupby_aggregate",
        groupby_aggregate,
        "Series.groupby(keys).sum/mean/count/size(): sorted keys, missing keys left out; "
        "sum and mean of float64 add with Kahan's compensation in the order of the "
        "values (group_sum, group_mean), size counts NaN values, count does not.",
    )
    for label, values, keys in _grouped():
        for how in ("sum", "mean", "count", "size"):
            case.call(f"{label}, {how}", values, keys, how)
    case.call("keys of another length", series([1.0, 2.0]), np.array([1, 2, 3]), "sum")
    cases = [case]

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
