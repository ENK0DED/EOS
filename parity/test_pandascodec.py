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
