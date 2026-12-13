"""Golden cases of ``pandas.DataFrame`` as the reference uses it (``rust/crates/eos-pandas``).

pandas 3.1.1 with numpy 2.4.6, without bottleneck, as the reference environment holds it.
Every recorded function takes and returns the plain forms of ``parity/pandascodec.py``.

The reference builds frames of float64 columns from Series (``pd.concat(axis=1)``, the
``DataFrame`` constructor), reduces them along the rows (``sum(axis=1, min_count=n)``,
``mean``, ``max``, ``min``), checks rows with ``isna().all(axis=1)`` and ``any``, and
sorts a frame by one column with equal values (``sort_values("distance")``).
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


def frame_sort_values(frame: dict[str, Any], by: Any, ascending: bool = True) -> Any:
    """Return ``frame.sort_values(by, ascending=ascending)`` of one label."""
    return encode(decode(frame).sort_values(by, ascending=ascending))


def concat(
    objs: list[dict[str, Any]],
    join: Literal["inner", "outer"] = "outer",
    repeat: int = 1,
    copies: bool = False,
) -> Any:
    """Return ``pd.concat(objs * repeat, axis=1, join=join)`` of Series.

    With ``repeat`` the same Series objects come again, so their indexes are the same
    objects (``_get_distinct_objs`` counts them once). With ``copies`` a ``copy()`` of
    each Series follows them: its index is a view of the same ``_id``, counted once too.
    """
    series = [decode(obj) for obj in objs] * repeat
    if copies:
        series += [item.copy() for item in series]
    return encode(pd.concat(series, axis=1, join=join))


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


def _layout_frames() -> list[tuple[str, dict[str, Any]]]:
    """Return frames of one set of values built the ways ``src/akkudoktoreos`` builds them.

    The row ``[1e16, 1, -1e16, 1, ...]`` sums to 4, 5 or 6 depending on the order of the
    additions, which the blocks of the frame and their memory decide.
    """
    nan = np.nan
    pattern = [1e16, 1.0, -1e16, 1.0, 1.0, 1.0, 1.0, 1.0]
    names = [f"c{i}" for i in range(8)]
    frames: list[tuple[str, dict[str, Any]]] = []
    for rows in (1, 5, 6, 9):
        table = np.tile(pattern, (rows, 1))
        table[:, 4] *= np.arange(1, rows + 1)
        holed = table.copy()
        holed[rows - 1, 6] = nan
        for what, values in (("", table), (", a NaN", holed)):
            columns = {name: values[:, i] for i, name in enumerate(names)}
            assigned = pd.DataFrame(index=pd.RangeIndex(rows))
            for name, column in columns.items():
                assigned[name] = column
            mixed = pd.DataFrame({name: columns[name] for name in names[:5]})
            for name in names[5:]:
                mixed[name] = columns[name]
            built = [
                ("dict of columns", pd.DataFrame(columns)),
                ("records", pd.DataFrame.from_records(values.tolist(), columns=names)),
                ("list of dicts", pd.DataFrame([dict(zip(names, row)) for row in values.tolist()])),
                ("concat", pd.concat([pd.Series(c, name=n) for n, c in columns.items()], axis=1)),
                ("assigned one by one", assigned),
                ("dict, then assigned", mixed),
                ("dict, every second column", pd.DataFrame(columns)[names[::2]]),
                ("dict, columns reversed", pd.DataFrame(columns)[names[::-1]]),
                ("dict, columns taken", pd.DataFrame(columns)[[names[i] for i in (3, 0, 1, 2, 7)]]),
                ("transposed", pd.DataFrame(values.T.copy(), index=names).T),
            ]
            frames.extend((f"{label}, {rows} rows{what}", encode(f)) for label, f in built)
    # Zeros of both signs in every combination of three columns, twice: where two blocks
    # meet, np.fmax keeps the zero of the vector code or of the scalar loop by position.
    signs = np.array([[-0.0 if (row >> bit) & 1 else 0.0 for bit in range(3)] for row in range(8)])
    signs = np.vstack([signs, signs[::-1], signs[:3]])
    zeros = {f"z{i}": signs[:, i] for i in range(3)}
    frames.append(
        (
            "zeros of both signs, concat",
            encode(pd.concat([pd.Series(v, name=n) for n, v in zeros.items()], axis=1)),
        )
    )
    frames.append(("zeros of both signs, dict of columns", frame(zeros)))
    # Views of np.broadcast_to taken without a copy: a block with a zero stride.
    frames.append(
        (
            "a row broadcast to 2 rows",
            encode(pd.DataFrame(np.broadcast_to(pattern, (2, 8)), columns=names, copy=False)),
        )
    )
    frames.append(
        (
            "a column broadcast to 3 columns",
            encode(pd.DataFrame(np.broadcast_to(np.array(pattern)[:, None], (8, 3)), copy=False)),
        )
    )
    return frames


def _record_reductions() -> list[Case]:
    """Record the row reductions and checks of float64 and bool frames."""
    case = Case(
        "pandas/frame/frame_reduce",
        frame_reduce,
        "DataFrame.sum/mean/max/min(axis=1) follow the blocks of the frame: one block is "
        "reduced along its axis 0 by nanops (sum and mean of fewer than 6 rows on the "
        "transposed frame along axis 1), several blocks each on its own and then combined "
        "(_reduce_axis1). nanops replaces NaN by 0 (sum, mean) or by -inf/+inf (max, min) "
        "in a copy in C order; numpy adds in the order of the memory. A row of fewer than "
        "min_count values is NaN. The frames of one set of values built from a dict, from "
        "records, by concat, by assigning columns and by selecting columns give different "
        "sums.",
    )
    sums: dict[str, set[float]] = {}
    for label, value in [*_float_frames(), *_layout_frames()]:
        for how in ("sum", "mean", "max", "min"):
            case.call(f"{label}, {how}", value, how)
            case.call(f"{label}, {how}, skipna=False", value, how, skipna=False)
        for min_count in (1, 2, 12):
            case.call(f"{label}, sum, min_count={min_count}", value, "sum", min_count=min_count)
        built, _, rows = label.partition(", ")
        if built in ("dict of columns", "concat", "transposed") and "rows" in rows:
            # The same values in another layout: the first row sums to another value.
            sums.setdefault(rows, set()).add(float(decode(value).sum(axis=1).iloc[0]))
    # From 6 rows on a NaN makes nanops copy the block of each frame into C order.
    copied = {"6 rows, a NaN", "9 rows, a NaN"}
    if len(sums) != 8 or any((len(found) == 1) != (rows in copied) for rows, found in sums.items()):
        raise ValueError(f"the blocks do not show in the row sums as expected: {sums}")
    # mean of int64 and bool columns: several blocks are each cast to float64 and then
    # reduced like float64 blocks (_reduce_axis1); one block is nanmean of its sum.
    big = 2**60
    numbers = [
        ("two int columns, 3 rows", frame({"a": [51, 52, 7], "b": [53, 54, -8]})),
        ("two int columns, 8 rows", frame({"a": list(range(8)), "b": [3] * 8})),
        ("an int array of 8 rows and 3 columns", encode(pd.DataFrame(np.arange(24).reshape(8, 3)))),
        ("bool columns, 3 rows", frame({"a": [True, False, True], "b": [True, True, False]})),
        ("bool columns, 7 rows", frame({"a": [True, False] * 3 + [True], "b": [False] * 7})),
        ("an int and a float column, a NaN", frame({"a": [51, 52, 53], "b": [53.0, np.nan, 54.5]})),
        (
            "a float, an int and a bool column, 8 rows",
            frame({"x": [0.1 * i for i in range(8)], "n": list(range(8)), "f": [True, False] * 4}),
        ),
        ("an int and a bool column", frame({"n": [1, 2, 3], "f": [True, False, True]})),
        (
            "int columns past 2**53 and a float column",
            frame({"a": [big + 1, -big], "b": [big + 3, 7], "c": [0.1, 1e-3]}),
        ),
        (
            "an int array of 8 rows and a float column",
            encode(pd.DataFrame(np.arange(16).reshape(8, 2)).assign(f=np.linspace(0.0, 1.0, 8))),
        ),
        # The sum of each row depends on the order of the blocks.
        (
            "a float, an int and a bool block, sums that depend on the order",
            frame({"x": [1e16, 1e16], "n": [1, 1], "b": [True, True]}),
        ),
    ]
    # Nine int columns: the cast keeps the layout, which decides the order of the sum.
    ones = np.ones((8, 9), dtype=np.int64)
    ones[:, 0] = 10**16
    ones[:, 5] = 3
    for layout, block in (("Fortran", ones), ("C", ones.copy(order="C"))):
        nine = pd.DataFrame(block, copy=False) if layout == "Fortran" else pd.DataFrame(block)
        numbers.append(
            (
                f"nine int columns, a block in {layout} order, a float column",
                encode(nine.assign(f=0.5)),
            )
        )
    # One int64 block: nanmean adds the values converted to float64 in the order of the
    # block's memory (the transposed frame for fewer than 6 rows).
    for height in (3, 7):
        numbers.append(
            (
                f"one int block, rows [1e16, 1, -1e16], {height} rows",
                frame({"a": [10**16] * height, "b": [1] * height, "c": [-(10**16)] * height}),
            )
        )
    numbers.extend(
        [
            ("one int block, the row [2**53, 1]", frame({"a": [2**53], "b": [1]})),
            ("one int block, the row [2**53 - 1, 1]", frame({"a": [2**53 - 1], "b": [1]})),
            ("one int block, the row [2**53, -2**53]", frame({"a": [2**53], "b": [-(2**53)]})),
        ]
    )
    for height in (4, 8):
        for layout in ("Fortran", "C"):
            table = np.ones((height, 9), dtype=np.int64)
            table[:, 0] = 10**16
            table[:, 5] = 3
            table[:, 8] = -(10**16)
            ordered = np.asfortranarray(table) if layout == "Fortran" else table.copy(order="C")
            numbers.append(
                (
                    f"one block of nine int columns from an array in {layout} order, {height} rows",
                    encode(pd.DataFrame(ordered, copy=False)),
                )
            )
    wide = _rng(43).integers(-(2**62), 2**62, (8, 20))
    numbers.append(
        ("one Fortran block of 20 large int columns", encode(pd.DataFrame(wide, copy=False)))
    )
    numbers.append(
        ("one C block of 20 large int columns", encode(pd.DataFrame(wide.copy(order="C"))))
    )
    # A column broadcast to nine columns (strides [0, 1]): numpy adds each row in order,
    # where a copy in Fortran order would add the nine values pairwise.
    column = np.array([3 * 10**15 + 7, -(10**15), 9, 5, -(3 * 10**15), 7, 3, 1], dtype=np.int64)
    broadcast = pd.DataFrame(np.broadcast_to(column[:, None], (8, 9)), copy=False)
    numbers.append(("one int column broadcast to nine columns", encode(broadcast)))
    stepped = pd.DataFrame(np.asfortranarray(wide[:, :12]), copy=False).iloc[:, ::2]
    numbers.append(("every second of 12 large int columns", encode(stepped)))
    numbers.extend(
        [
            ("no rows, an int column", frame({"x": pd.Series([], dtype="int64")})),
            ("no rows, a bool column", frame({"x": pd.Series([], dtype="bool")})),
            (
                "no rows, an int and a float column",
                frame({"x": pd.Series([], dtype="int64"), "y": pd.Series([], dtype="float64")}),
            ),
        ]
    )
    for label, value in numbers:
        case.call(f"{label}, mean", value, "mean")
        case.call(f"{label}, mean, skipna=False", value, "mean", skipna=False)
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
        (
            frame_isna,
            "DataFrame.isna() is a bool frame with the labels and the blocks of the frame, "
            "each a new array in the order of the memory of its block.",
        ),
        (
            frame_notna,
            "DataFrame.notna() is a bool frame with the labels and the blocks of the frame, "
            "each a new array in the order of the memory of its block.",
        ),
    ):
        case = Case(f"pandas/frame/{function.__name__}", function, text)
        for label, value in [*_float_frames(), *_layout_frames()[:20]]:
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
    # A column is a view of a row of its block: of a transposed frame it has a step.
    for label, value in _layout_frames():
        if ", 1 rows" not in label:
            case.call(f"c0 of {label}", value, "c0")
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

    def ranged(values: list[float], start: int, stop: int, step: int = 1, name: Any = None) -> Any:
        return series(values, index=pd.RangeIndex(start, stop, step, name=name), name=name)

    for join in ("outer", "inner"):
        case.call(f"disjoint RangeIndex, {join}", [ranged([1.0], 0, 1), ranged([2.0], 2, 3)], join)
        case.call(
            f"overlapping RangeIndex, {join}",
            [ranged([1.0, 2.0], 0, 2), ranged([3.0, 4.0], 1, 3)],
            join,
        )
        case.call(
            f"RangeIndex of steps 2 and 3, {join}",
            [ranged([1.0] * 5, 0, 10, 2), ranged([2.0] * 4, 0, 12, 3)],
            join,
        )
        case.call(
            f"descending RangeIndex, {join}",
            [ranged([1.0] * 5, 5, 0, -1), ranged([2.0] * 3, 0, 3)],
            join,
        )
        case.call(
            f"both descending, {join}",
            [ranged([1.0] * 5, 9, -1, -2), ranged([2.0] * 4, 9, -3, -3)],
            join,
        )
        case.call(
            f"interleaved RangeIndex, {join}",
            [ranged([1.0] * 5, 0, 10, 2), ranged([2.0] * 5, 1, 10, 2)],
            join,
        )
        case.call(
            f"RangeIndex named and not, {join}",
            [ranged([1.0, 2.0], 0, 2, name="idx"), ranged([3.0, 4.0], 0, 2)],
            join,
        )
        case.call(
            f"equal labels named and not, {join}",
            [
                series([1.0, 2.0], index=pd.Index([3, 1], name="idx"), name="p"),
                series([3.0, 4.0], index=pd.Index([3, 1]), name="q"),
            ],
            join,
        )
        case.call(
            f"empty Index and empty RangeIndex, {join}",
            [
                series([], index=pd.Index([], dtype="int64", name="idx"), dtype="float64"),
                ranged([], 0, 0),
            ],
            join,
        )
        case.call(
            f"empty RangeIndex and one label, {join}",
            [ranged([], 0, 0, name="idx"), ranged([1.0], 0, 1, name="v")],
            join,
        )
        case.call(
            f"repeated labels, {join}",
            [
                series([1.0, 2.0], index=[1, 1], name="p"),
                series([3.0, 4.0], index=[1, 1], name="q"),
            ],
            join,
        )
        case.call(
            f"repeated labels, the same Series twice, {join}",
            [series([1.0, 2.0], index=[1, 1], name="p")],
            join,
            repeat=2,
        )
        case.call(
            f"repeated labels, a Series and its copy, {join}",
            [series([1.0, 2.0, 3.0], index=[3, 1, 3], name="p")],
            join,
            copies=True,
        )
    hourly = pd.date_range("2026-03-04", periods=2, freq="h", name="t")
    case.call(
        "equal hourly DatetimeIndex keep the freq",
        [series([1.0, 2.0], index=hourly, name="x"), series([3.0, 4.0], index=hourly, name="y")],
    )
    return [case]


def _comparisons(rng: np.random.Generator, n: int) -> pd.DataFrame:
    """Return ``n`` rows as ``pvakkuadaptquality.py`` builds them from a list of dicts."""
    leads = rng.integers(0, 120, n) + rng.choice([0.0, 0.5], n)
    buckets = np.ceil(leads / 15) * 15
    return pd.DataFrame(
        [
            dict(
                target=int(rng.integers(0, n // 3 + 1)) * 900_000,
                bucket=int(bucket),
                distance=abs(lead - bucket + 7.5),
                day=f"2026-06-{int(rng.integers(1, 4)):02d}",
                calibrated=float(rng.random() * 100),
                local=float(rng.random() * 100),
            )
            for lead, bucket in zip(leads, buckets)
        ]
    )


def _record_sort() -> list[Case]:
    rng = _rng(42)
    nan = np.nan
    case = Case(
        "pandas/frame/frame_sort_values",
        frame_sort_values,
        "DataFrame.sort_values by one label: nargsort of the column (numpy's quicksort, "
        "NaN last), the rows taken block by block (a block in Fortran order stays so, "
        "others become C order), the frame as it is if the order is every row in its order.",
    )
    for n in (5, 40, 300):
        comparisons = encode(_comparisons(rng, n))
        case.call(f"{n} comparisons by distance", comparisons, "distance")
        case.call(f"{n} comparisons by distance, descending", comparisons, "distance", False)
        case.call(f"{n} comparisons by day", comparisons, "day")
        case.call(f"{n} comparisons by bucket", comparisons, "bucket")
    case.call(
        "NaN and ties",
        frame({"a": [2.0, nan, 1.0, 2.0, nan, 1.0], "b": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]}),
        "a",
    )
    case.call(
        "NaN and ties, descending",
        frame({"a": [2.0, nan, 1.0, 2.0, nan, 1.0], "b": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]}),
        "a",
        False,
    )
    case.call("sorted already", frame({"a": [1.0, 2.0, 2.0], "b": [3.0, 2.0, 1.0]}), "a")
    case.call(
        "bools, a str column with None",
        encode(pd.DataFrame({"k": [True, False, True, False], "s": ["a", None, "c", "d"]})),
        "k",
    )
    case.call(
        "by str with None",
        encode(pd.DataFrame({"s": ["b", None, "a", "b"], "v": [1, 2, 3, 4]})),
        "s",
    )
    case.call(
        "object labels and values",
        encode(pd.DataFrame({"o": pd.Series([2, "a", 1], dtype=object), "v": [1.0, 2.0, 3.0]})),
        "v",
    )
    case.call("no rows", frame({"a": np.zeros(0), "b": np.zeros(0)}), "a")
    big = 2**53
    keys = pd.Series([big + 1, big, big], dtype=object)
    case.call(
        "object ints past 2**53",
        encode(pd.DataFrame({"k": keys, "v": [1.0, 2.0, 3.0]})),
        "k",
    )
    case.call("str index", _float_frames()[9][1], "y", False)
    case.call("missing label", _float_frames()[3][1], "z")
    case.call("missing int label", _float_frames()[0][1], 12)
    case.call("int label", _float_frames()[0][1], 3)
    twice = encode(pd.DataFrame([[1.0, 2.0], [0.0, 1.0]], columns=["a", "a"]))
    case.call("a label twice", twice, "a")
    named = pd.DataFrame({"k": [2.0, 1.0, 3.0]}, index=pd.Index([5, 4, 6], name="k"))
    case.call("a label that is a column and the index name", encode(named), "k")
    level = pd.DataFrame({"v": [2.0, 1.0, 3.0]}, index=pd.Index([5, 4, 6], name="k"))
    case.call("the index name", encode(level), "k")
    case.call("the index name, descending", encode(level), "k", False)
    # A block with a step between its columns and rows next to each other: the rows of
    # a transposed frame with a step are in neither order, so they become C order.
    table = np.arange(24.0).reshape(6, 4)
    stepped = pd.DataFrame(table.T.copy(), index=["a", "b", "c", "d"]).T.iloc[::2]
    case.call("every second row of a transposed frame, descending", encode(stepped), "a", False)
    # The layouts of the frames the reference builds: c4 rises, the others repeat.
    for label, value in _layout_frames():
        if ", 1 rows" not in label:
            labels = list(decode(value).columns)
            by = "c4" if "c4" in labels else labels[-1]
            case.call(f"{label}, by {by!r} descending", value, by, False)
            case.call(f"{label}, by {by!r}", value, by)
    return [case]


def record() -> list[Case]:
    """Record all cases of the target."""
    return [*_record_reductions(), *_record_concat(), *_record_sort()]
