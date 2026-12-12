"""Golden cases of ``pandas.DataFrame`` as the reference uses it (``rust/crates/eos-pandas``).

pandas 3.1.1 with numpy 2.4.6, without bottleneck, as the reference environment holds it.
Every recorded function takes and returns the plain forms of ``parity/pandascodec.py``.

The reference builds frames of float64 columns from Series (``pd.concat(axis=1)``, the
``DataFrame`` constructor), reduces them along the rows (``sum(axis=1, min_count=n)``,
``mean``, ``max``, ``min``), and checks rows with ``isna().all(axis=1)`` and ``any``.
The inputs hold NaN in the middle and at the ends, rows of NaN only, empty frames, one
column, columns of very different magnitude (to pin the order of the row sum), zeros of
both signs and infinities.
"""

from typing import Any, Literal

import numpy as np
import pandas as pd

from parity.case import Case
from parity.pandascodec import decode, encode, frame, series
from parity.targets.pandasseries import _rng, _rough, _times


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def frame_column(frame: dict[str, Any], label: Any) -> Any:
    """Return ``frame[label]``."""
    return encode(decode(frame)[label])


def frame_reduce(frame: dict[str, Any], how: str, skipna: bool = True, min_count: int = 0) -> Any:
    """Return ``frame.<how>(axis=1, skipna)``; ``min_count`` for ``sum`` only."""
    target = decode(frame)
    if how == "sum":
        return encode(target.sum(axis=1, skipna=skipna, min_count=min_count))
    return encode(getattr(target, how)(axis=1, skipna=skipna))


def frame_all(frame: dict[str, Any]) -> Any:
    """Return ``frame.all(axis=1)``."""
    return encode(decode(frame).all(axis=1))


def frame_any(frame: dict[str, Any]) -> Any:
    """Return ``frame.any(axis=1)``."""
    return encode(decode(frame).any(axis=1))


def frame_isna(frame: dict[str, Any]) -> Any:
    """Return ``frame.isna()``."""
    return encode(decode(frame).isna())


def frame_notna(frame: dict[str, Any]) -> Any:
    """Return ``frame.notna()``."""
    return encode(decode(frame).notna())


def concat(objs: list[dict[str, Any]], join: Literal["inner", "outer"] = "outer") -> Any:
    """Return ``pd.concat(objs, axis=1, join=join)`` of Series."""
    return encode(pd.concat([decode(obj) for obj in objs], axis=1, join=join))


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------
def _float_frames() -> list[tuple[str, dict[str, Any]]]:
    """Return the labelled float64 frames every row reduction is recorded on."""
    rng = _rng(11)
    nan = np.nan
    wide = _rough(rng, 12 * 40).reshape(40, 12)
    wide[rng.integers(0, 40, 30), rng.integers(0, 12, 30)] = nan
    wide[5, :] = nan
    ordered = np.zeros((3, 12))
    ordered[:, [0, 5, 11]] = [1e16, 1.0, -1e16]
    added = pd.DataFrame(index=_times(4))
    for c, column in enumerate(_rough(rng, 3 * 4).reshape(3, 4)):
        added[f"c{c}"] = column
    return [
        ("rough 40 x 12, NaN rows and cells", frame(wide)),
        ("12 columns where the order of the row sum shows", frame(ordered)),
        ("columns added one by one", encode(added)),
        (
            "NaN at both ends and inside",
            frame({"a": [nan, 1.5, nan, -2.25], "b": [nan, 2.0, nan, nan]}),
        ),
        ("all NaN", frame({"a": [nan, nan], "b": [nan, nan]})),
        ("one column", frame({"a": [1.0, nan, 3.0]})),
        ("no rows", frame({"a": np.zeros(0), "b": np.zeros(0)})),
        ("zeros of both signs", frame({"a": [-0.0, 0.0, -0.0], "b": [-0.0, -0.0, 0.0]})),
        (
            "infinities",
            frame({"a": [np.inf, np.inf, 1.0], "b": [-np.inf, 1.0, nan]}),
        ),
        (
            "str index and labels",
            frame({"x": [1.0, 2.0], "y": [nan, 4.0]}, index=pd.Index(["p", "q"], name="k")),
        ),
    ]


def _record_reductions() -> list[Case]:
    """Record the row reductions and checks of float64 and bool frames."""
    case = Case(
        "pandas/frame/frame_reduce",
        frame_reduce,
        "DataFrame.sum/mean/max/min(axis=1) run nanops on the transposed block: NaN "
        "replaced by 0 (sum, mean) or by -inf/+inf (max, min), the columns added from "
        "the first one, a row of fewer than min_count values NaN.",
    )
    for label, value in _float_frames():
        for how in ("sum", "mean", "max", "min"):
            case.call(f"{label}, {how}", value, how)
            case.call(f"{label}, {how}, skipna=False", value, how, skipna=False)
        for min_count in (1, 2, 12):
            case.call(f"{label}, sum, min_count={min_count}", value, "sum", min_count=min_count)
    cases = [case]

    masks = [
        ("isna of NaN rows", encode(decode(_float_frames()[3][1]).isna())),
        ("notna of NaN rows", encode(decode(_float_frames()[3][1]).notna())),
        ("bool of 3 columns", frame({"a": [True, False, True], "b": [True, True, False]})),
        ("no columns", encode(pd.DataFrame(index=pd.RangeIndex(3)).astype(bool))),
        ("no rows", frame({"a": np.zeros(0, dtype=bool)})),
    ]
    for function, text in (
        (frame_all, "DataFrame.all(axis=1) of bool columns; true for no columns."),
        (frame_any, "DataFrame.any(axis=1) of bool columns; false for no columns."),
    ):
        case = Case(f"pandas/frame/{function.__name__}", function, text)
        for label, value in masks:
            case.call(label, value)
        cases.append(case)

    for function, text in (
        (frame_isna, "DataFrame.isna() is a bool frame with the labels of the frame."),
        (frame_notna, "DataFrame.notna() is a bool frame with the labels of the frame."),
    ):
        case = Case(f"pandas/frame/{function.__name__}", function, text)
        for label, value in _float_frames():
            case.call(label, value)
        cases.append(case)

    case = Case(
        "pandas/frame/frame_column",
        frame_column,
        "frame[label] is the column as a Series named by its label; KeyError for a missing label.",
    )
    case.call("str label", _float_frames()[3][1], "b")
    case.call("int label", _float_frames()[0][1], 3)
    case.call("missing str label", _float_frames()[3][1], "z")
    case.call("missing int label", _float_frames()[0][1], 12)
    case.call("named index", _float_frames()[9][1], "y")
    cases.append(case)
    return cases


def _record_concat() -> list[Case]:
    """Record ``pd.concat(axis=1)`` of Series with equal, shifted and disjoint indexes."""
    rng = _rng(12)
    nan = np.nan
    times = _times(6)
    case = Case(
        "pandas/frame/concat",
        concat,
        "pd.concat(axis=1) of Series: equal indexes are kept; otherwise outer takes the "
        "union of the indexes and inner their intersection, each Series reindexed to it "
        "(int64 becomes float64 where a label is missing). The columns are the names, a "
        "RangeIndex if no Series has one.",
    )
    a = series(_rough(rng, 6), index=times, name="a")
    b = series(_rough(rng, 6), index=times, name="b")
    shifted = series(
        _rough(rng, 6), index=times[2:].append(_times(2, start="2026-03-29T01:30:00")), name="s"
    )
    case.call("equal indexes", [a, b])
    case.call("equal indexes, inner", [a, b], join="inner")
    case.call("shifted index", [a, shifted])
    case.call("shifted index, inner", [a, shifted], join="inner")
    case.call("shifted index first", [shifted, a])
    case.call("unnamed", [series([1.0, 2.0]), series([3.0, nan])])
    case.call("one named", [series([1.0, 2.0], name="x"), series([3.0, 4.0])])
    case.call(
        "int64 with a missing label",
        [series([1, 2], index=[0, 1], name="i"), series([1.5], index=[1], name="f")],
    )
    case.call(
        "unsorted int labels",
        [series([1.0, 2.0], index=[5, 1], name="p"), series([3.0, 4.0], index=[3, 5], name="q")],
    )
    case.call(
        "unsorted int labels, inner",
        [series([1.0, 2.0], index=[5, 1], name="p"), series([3.0, 4.0], index=[3, 5], name="q")],
        join="inner",
    )
    case.call(
        "disjoint, inner",
        [series([1.0], index=[0], name="p"), series([2.0], index=[1], name="q")],
        join="inner",
    )
    case.call("three Series", [a, b, shifted])
    case.call("no Series", [])
    return [case]


def record() -> list[Case]:
    """Record all cases of the target."""
    return [*_record_reductions(), *_record_concat()]
