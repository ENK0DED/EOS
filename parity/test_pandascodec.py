"""Tests of ``parity/pandascodec.py``: a recorded pandas object is the one pandas had."""

from typing import Any

import numpy as np
import pandas as pd
import pytest

from parity import codec
from parity.pandascodec import decode, encode, encode_blocks


def _through_golden(value: Any) -> Any:
    """Return a value encoded, written as a golden value, read back and decoded."""
    return decode(codec.decode(codec.encode(encode(value))))


def _frames() -> dict[str, pd.DataFrame]:
    """Return frames built the ways ``src/akkudoktoreos`` builds them."""
    index = pd.date_range("2026-01-01", periods=7, freq="h")
    columns = {f"c{k}": pd.Series(np.arange(7.0) * k, index=index) for k in range(3)}
    assigned = pd.DataFrame(index=index)
    for name, column in columns.items():
        assigned[name] = column
    assigned["c1"] = np.arange(7)
    return {
        "dict of columns": pd.DataFrame(columns),
        "records": pd.DataFrame.from_records([(1.0, 1, 2.0), (3.0, 2, 4.0)], columns=list("abc")),
        "concat": pd.concat([s.rename(n) for n, s in columns.items()], axis=1),
        "assigned": assigned,
        "columns reversed": pd.DataFrame(columns)[["c2", "c0"]],
        "transposed": pd.DataFrame(columns).T,
        "str and float": pd.DataFrame({"s": ["x", "y"], "f": [1.0, 2.0]}),
        "no rows": pd.DataFrame({"a": np.zeros(0), "b": np.zeros(0)}),
    }


@pytest.mark.parametrize("label", list(_frames()))
def test_a_frame_keeps_its_blocks(label: str) -> None:
    """The blocks, their order and the strides of their memory come back as they were."""
    frame = _frames()[label]
    back = _through_golden(frame)
    assert encode_blocks(back) == encode_blocks(frame)
    pd.testing.assert_frame_equal(back, frame)


def test_the_blocks_decide_a_row_sum() -> None:
    """One set of values sums along rows to 4.0 in one block and to 5.0 in eight."""
    row = [1e16, 1.0, -1e16, 1.0, 1.0, 1.0, 1.0, 1.0]
    one_block = pd.DataFrame({f"c{i}": [value] for i, value in enumerate(row)})
    blocks = pd.concat([pd.Series([value], name=f"c{i}") for i, value in enumerate(row)], axis=1)
    assert _through_golden(one_block).sum(axis=1).iloc[0] == 4.0
    assert _through_golden(blocks).sum(axis=1).iloc[0] == 5.0


def test_blocks_that_do_not_hold_each_column_once_are_refused() -> None:
    """A plain form whose blocks miss a column is no frame."""
    plain = encode(pd.DataFrame({"a": [1.0], "b": [2.0]}))
    plain["blocks"] = [{"columns": [0], "strides": [0, 1]}]
    with pytest.raises(ValueError, match="not each of 2 once"):
        decode(plain)


def test_an_object_series_of_strings_stays_object() -> None:
    """An object Series of strings stays object, where pandas 3 would infer ``str``."""
    series = pd.Series(["1", None], dtype=object)
    back = _through_golden(series)
    assert back.dtype == object
    assert back.tolist() == ["1", None]


def test_a_broadcast_frame_comes_back_read_only() -> None:
    """A frame of ``np.broadcast_to`` keeps its zero stride and sums like numpy."""
    row = [1e16, 1.0, -1e16, 1.0, 1.0, 1.0, 1.0, 1.0]
    frame = pd.DataFrame(np.broadcast_to(row, (2, 8)), copy=False)
    back = _through_golden(frame)
    assert (
        encode_blocks(back)
        == encode_blocks(frame)
        == [{"columns": list(range(8)), "strides": [1, 0]}]
    )
    assert not back._mgr.blocks[0].values.flags.writeable
    assert back.sum(axis=1).tolist() == frame.sum(axis=1).tolist() == [4.0, 4.0]


def test_a_broadcast_series_comes_back_read_only() -> None:
    """A Series of one broadcast value keeps the stride 0."""
    series = pd.Series(np.broadcast_to([1.0], 6), copy=False)
    plain = encode(series)
    assert plain["stride"] == 0
    back = _through_golden(series)
    assert back.to_numpy().strides == (0,)
    assert not back.to_numpy().flags.writeable
    assert back.tolist() == [1.0] * 6


@pytest.mark.parametrize("item", [1, None, np.nan, -0.0, True, np.float64(-0.0)])
def test_a_broadcast_object_frame_comes_back_read_only(item: Any) -> None:
    """A block of one broadcast object keeps its zero strides and its value."""
    frame = pd.DataFrame(np.broadcast_to(np.array([item], dtype=object), (3, 2)), copy=False)
    back = _through_golden(frame)
    assert encode_blocks(back) == encode_blocks(frame) == [{"columns": [0, 1], "strides": [0, 0]}]
    values = back._mgr.blocks[0].values
    assert not values.flags.writeable
    assert values.strides == (0, 0)
    assert [codec.encode(x) for x in values.ravel()] == [codec.encode(item)] * 6
    assert all(type(x) is type(item) for x in values.ravel())


@pytest.mark.parametrize(
    ("held", "other"),
    [
        (1, True),
        (0.0, -0.0),
        (None, np.nan),
        (1, 1.0),
        (np.nan, np.float64(np.nan)),
        (np.nan, -np.nan),
    ],
)
def test_a_zero_stride_over_objects_that_differ_is_refused(held: Any, other: Any) -> None:
    """Objects equal to Python but not of one golden form do not repeat."""
    frame = pd.DataFrame(np.broadcast_to(np.array([held], dtype=object), (3, 2)), copy=False)
    plain = encode(frame)
    plain["data"][1]["values"][2] = other
    with pytest.raises(ValueError, match="repeat values that differ"):
        decode(plain)


def test_a_zero_stride_over_values_that_differ_is_refused() -> None:
    """A zero stride says the values repeat: a plain form whose values differ is refused."""
    plain = encode(pd.DataFrame(np.broadcast_to([[1.0], [2.0]], (2, 3)), copy=False))
    plain["data"][0]["values"][1] = 9.0
    with pytest.raises(ValueError, match="repeat values that differ"):
        decode(plain)
