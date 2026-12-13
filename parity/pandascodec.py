"""Plain values for pandas objects, for the targets of ``parity/targets/pandas*.py``.

A golden case holds no pandas object (``parity/README.md``), so the pandas targets pass
and return them in this form, which the Rust replay of ``rust/crates/eos-pandas`` reads
and writes (``tests/common/mod.rs`` there):

- a **column** (the values of a Series, an Index or one column of a DataFrame) is
  ``{"dtype": <name>, "values": <data>}``. ``float64``, ``int64`` and ``bool`` hold a numpy
  array of that type; ``datetime64[<unit>]`` and ``timedelta64[<unit>]`` the int64 array
  of their counts of the unit (NaT is ``-2**63``); ``object`` a list of the Python values
  (``None``, ``bool``, ``int``, ``float``, ``str``, numpy scalars); ``str`` (pandas'
  ``StringDtype(storage="python", na_value=nan)``, the default for text in pandas 3) a
  list of strings with ``None`` for a missing value.
- an **Index** is ``{"class": "RangeIndex", "name", "start", "stop", "step"}`` or
  ``{"class": "Index" | "DatetimeIndex", "name", "dtype", "values"}``; a DatetimeIndex
  also holds ``"freq"`` (its ``freqstr`` or ``None``).
- a **Series** is ``{"class": "Series", "name", "index", "dtype", "values"}``. Values of
  ``float64``, ``int64`` or ``bool`` that are a view whose step is not one element (a
  slice with a step, a column of a block in C order) also hold ``"stride"``, the step in
  elements: numpy reduces such a view with another loop than values next to each other
  (``rust/PORTING.md``), so ``decode`` rebuilds the view and checks that pandas kept it.
  A stride of 0 is a broadcast view of one value (``np.broadcast_to``), rebuilt read-only.
- a **DataFrame** is ``{"class": "DataFrame", "index", "columns", "data", "blocks"}``
  with one column per entry of ``columns`` in ``data``, and the blocks of its
  ``BlockManager`` in their order: ``{"columns": [<positions>], "strides": [<rows>,
  <columns>]}``, the positions of the columns of the block (its ``mgr_locs``, in the order
  of its rows) and the strides of its two-dimensional values in elements, ``None`` for a
  block of a one-dimensional extension array (``str``). The strides of an axis of one
  element, and all of an empty block, are written as 0: numpy does not read them. A
  stride of 0 along an axis of more than one element is a broadcast view: its values
  repeat and ``decode`` rebuilds it read-only, the values held once. The
  blocks decide the results of reductions along rows (``rust/PORTING.md``), so ``decode``
  rebuilds them as they were and checks that pandas kept them.

Everything else (numpy and Python scalars, arrays, lists, tuples, dicts) passes through
``encode`` as it is; lists, tuples and dicts are encoded item by item. A dtype that is not
listed here is handed on unconverted, so that the codec of the recorder refuses it.
"""

import json
from typing import Any

import numpy as np
import pandas as pd
from numpy.lib.stride_tricks import as_strided

from parity import codec

_NUMPY_DTYPES = ("float64", "int64", "bool")


def encode_column(values: Any) -> dict[str, Any]:
    """Return the plain form of the values of a Series, an Index or a column."""
    dtype = values.dtype
    name = str(dtype)
    if name in _NUMPY_DTYPES:
        return {"dtype": name, "values": np.array(values, dtype=name, copy=True)}
    if dtype.kind in "mM" and getattr(dtype, "tz", None) is None:
        return {"dtype": name, "values": np.asarray(values).view("i8").copy()}
    if name == "str":
        return {"dtype": "str", "values": [None if pd.isna(item) else item for item in values]}
    if name == "object":
        return {"dtype": "object", "values": list(values)}
    return {"dtype": name, "values": values}


def encode_index(index: pd.Index) -> dict[str, Any]:
    """Return the plain form of an Index."""
    if isinstance(index, pd.RangeIndex):
        return {
            "class": "RangeIndex",
            "name": index.name,
            "start": index.start,
            "stop": index.stop,
            "step": index.step,
        }
    if isinstance(index, pd.DatetimeIndex):
        return {
            "class": "DatetimeIndex",
            "name": index.name,
            "freq": index.freqstr,
            **encode_column(index),
        }
    if type(index) is pd.Index:
        return {"class": "Index", "name": index.name, **encode_column(index)}
    return {"class": type(index).__name__, "values": index}


def _block_strides(values: Any) -> list[int] | None:
    """Return the strides in elements of the values of a block, ``None`` for a 1-D array."""
    array = getattr(values, "_ndarray", values)
    if not isinstance(array, np.ndarray) or array.ndim != 2:
        return None
    if array.size == 0:
        return [0, 0]
    return [
        0 if length == 1 else stride // array.itemsize
        for length, stride in zip(array.shape, array.strides, strict=True)
    ]


def encode_blocks(frame: pd.DataFrame) -> list[dict[str, Any]]:
    """Return the blocks of a DataFrame: their columns and the strides of their values."""
    return [
        {
            "columns": [int(position) for position in block.mgr_locs.as_array],
            "strides": _block_strides(block.values),
        }
        for block in frame._mgr.blocks
    ]


def _series_stride(series: pd.Series) -> int | None:
    """Return the step in elements of the numpy values of a Series, ``None`` for one."""
    array = getattr(series.array, "_ndarray", None)
    if not isinstance(array, np.ndarray) or str(array.dtype) not in _NUMPY_DTYPES:
        return None
    if len(array) < 2 or array.strides[0] == array.itemsize:
        return None
    return array.strides[0] // array.itemsize


def encode(value: Any) -> Any:
    """Return the plain form of a value that may be or hold pandas objects."""
    if isinstance(value, pd.Series):
        plain = {
            "class": "Series",
            "name": value.name,
            "index": encode_index(value.index),
            **encode_column(value.array),
        }
        stride = _series_stride(value)
        if stride is not None:
            plain["stride"] = stride
        return plain
    if isinstance(value, pd.DataFrame):
        return {
            "class": "DataFrame",
            "index": encode_index(value.index),
            "columns": encode_index(value.columns),
            "data": [encode_column(value.iloc[:, i].array) for i in range(value.shape[1])],
            "blocks": encode_blocks(value),
        }
    if isinstance(value, pd.Index):
        return encode_index(value)
    if isinstance(value, dict):
        return {key: encode(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [encode(item) for item in value]
    return value


def decode_column(column: dict[str, Any]) -> Any:
    """Return the array that the plain form of a column stands for."""
    dtype = column["dtype"]
    values = column["values"]
    if dtype in _NUMPY_DTYPES:
        return np.array(values, dtype=dtype, copy=True)
    if dtype.startswith(("datetime64[", "timedelta64[")):
        return np.array(values, dtype="i8", copy=True).view(dtype)
    if dtype == "str":
        return pd.array([np.nan if item is None else item for item in values], dtype="str")
    if dtype == "object":
        array = np.empty(len(values), dtype=object)
        array[:] = values
        return array
    raise KeyError(dtype)


def decode_index(index: dict[str, Any]) -> pd.Index:
    """Return the Index of a plain form."""
    if index["class"] == "RangeIndex":
        return pd.RangeIndex(index["start"], index["stop"], index["step"], name=index["name"])
    values = decode_column(index)
    if index["class"] == "DatetimeIndex":
        return pd.DatetimeIndex(values, name=index["name"], freq=index["freq"])
    return pd.Index(values, name=index["name"], dtype=values.dtype, copy=True)


def _strided_block(columns: list[Any], strides: list[int]) -> np.ndarray:
    """Return the two-dimensional values of a block with these strides in elements.

    A zero stride along an axis of more than one value is a broadcast view
    (``np.broadcast_to``): the values along it are held once and the view is read-only,
    as numpy makes it.

    Raises:
        ValueError: If the values along an axis of zero stride do not repeat, or such a
            block holds values that are neither numbers nor Python objects.
    """
    dtype = columns[0].dtype
    shape = (len(columns), len(columns[0]))
    if 0 in shape:
        return np.empty(shape, dtype=dtype)
    held = tuple(
        1 if stride == 0 else length for stride, length in zip(strides, shape, strict=True)
    )
    reach = [abs(stride) * (length - 1) for stride, length in zip(strides, held, strict=True)]
    start = sum(r for r, stride in zip(reach, strides, strict=True) if stride < 0)
    memory = np.zeros(sum(reach) + 1, dtype=dtype)
    in_bytes = [stride * dtype.itemsize for stride in strides]
    values = as_strided(memory[start:], shape=held, strides=in_bytes, writeable=True)
    for row in range(held[0]):
        values[row] = columns[row][: held[1]]
    if held == shape:
        return values
    view = as_strided(values, shape=shape, strides=in_bytes, writeable=False)
    if dtype.kind == "O":
        # Python objects compare by their golden form, which tells types, None, NaN and
        # the sign of zero apart.
        repeated = [_object_key(item) for item in view.ravel()]
        listed = [_object_key(item) for column in columns for item in column]
        if repeated != listed:
            raise ValueError(f"the strides {strides} repeat values that differ")
        return view
    if dtype.kind not in "biufmM":
        raise ValueError(f"a broadcast block of {dtype} values")
    if np.ascontiguousarray(view).tobytes() != np.ascontiguousarray(np.stack(columns)).tobytes():
        raise ValueError(f"the strides {strides} repeat values that differ")
    return view


def _object_key(value: Any) -> str:
    """Return the golden form of an object value as text, to compare values exactly."""
    return json.dumps(codec.encode(value), sort_keys=True)


def decode_frame(value: dict[str, Any]) -> pd.DataFrame:
    """Return the DataFrame of a plain form, with the blocks it lists.

    Raises:
        ValueError: If the blocks do not hold each column once, or pandas did not keep
            them as they are listed.
    """
    data = [decode_column(column) for column in value["data"]]
    placed = sorted(p for block in value["blocks"] for p in block["columns"])
    if placed != list(range(len(data))):
        raise ValueError(f"the blocks hold the columns {placed}, not each of {len(data)} once")
    blocks = []
    for block in value["blocks"]:
        columns = [data[position] for position in block["columns"]]
        if block["strides"] is None:
            if len(columns) != 1:
                raise ValueError("a block of a one-dimensional array holds one column")
            values = columns[0]
        else:
            values = _strided_block(
                [
                    np.asarray(column).view("i8") if column.dtype.kind in "mM" else column
                    for column in columns
                ],
                block["strides"],
            )
            if columns[0].dtype.kind in "mM":
                values = values.view(columns[0].dtype)
        blocks.append((values, np.array(block["columns"], dtype=np.intp)))
    frame = pd.api.internals.create_dataframe_from_blocks(  # type: ignore[attr-defined]
        blocks, index=decode_index(value["index"]), columns=decode_index(value["columns"])
    )
    kept = encode_blocks(frame)
    if kept != value["blocks"]:
        raise ValueError(f"pandas changed the blocks {value['blocks']} into {kept}")
    return frame


def decode(value: Any) -> Any:
    """Return the pandas object of a plain form; other values item by item."""
    if isinstance(value, dict) and value.get("class") == "Series":
        values = decode_column(value)
        stride = value.get("stride")
        if stride is not None:
            values = _strided_block([values], [0, stride])[0]
        series = pd.Series(
            values,
            index=decode_index(value["index"]),
            name=value["name"],
            # pandas 3 infers ``str`` for an object array of strings unless told.
            dtype=values.dtype if value["dtype"] == "object" else None,
            copy=stride is None,
        )
        if _series_stride(series) != stride:
            raise ValueError(f"pandas did not keep the stride {stride} of the values")
        return series
    if isinstance(value, dict) and value.get("class") == "DataFrame":
        return decode_frame(value)
    if isinstance(value, dict) and value.get("class") in ("Index", "RangeIndex", "DatetimeIndex"):
        return decode_index(value)
    if isinstance(value, dict):
        return {key: decode(item) for key, item in value.items()}
    if isinstance(value, list):
        return [decode(item) for item in value]
    return value


def series(
    values: Any,
    index: Any = None,
    name: Any = None,
    dtype: Any = None,
    stride: int = 1,
) -> dict[str, Any]:
    """Return the plain form of ``pd.Series(values, index, dtype, name)``, built in pandas.

    A ``stride`` other than 1 builds the Series of a view of ``values`` with that step in
    elements (``pd.Series(memory[::stride], copy=False)``); a stride of 0 a read-only view
    of one value that ``values`` repeats (``np.broadcast_to``).
    """
    if stride == 1:
        return encode(pd.Series(values, index=index, name=name, dtype=dtype))
    array = np.asarray(values, dtype=dtype)
    view = _strided_block([array], [0, stride])[0]
    return encode(pd.Series(view, index=index, name=name, copy=False))


def frame(data: Any, index: Any = None, columns: Any = None) -> dict[str, Any]:
    """Return the plain form of ``pd.DataFrame(data, index, columns)``, built in pandas."""
    return encode(pd.DataFrame(data, index=index, columns=columns))
