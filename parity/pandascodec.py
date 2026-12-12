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
- a **Series** is ``{"class": "Series", "name", "index", "dtype", "values"}``.
- a **DataFrame** is ``{"class": "DataFrame", "index", "columns", "data"}`` with one
  column per entry of ``columns`` in ``data``.

Everything else (numpy and Python scalars, arrays, lists, tuples, dicts) passes through
``encode`` as it is; lists, tuples and dicts are encoded item by item. A dtype that is not
listed here is handed on unconverted, so that the codec of the recorder refuses it.
"""

from typing import Any

import numpy as np
import pandas as pd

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


def encode(value: Any) -> Any:
    """Return the plain form of a value that may be or hold pandas objects."""
    if isinstance(value, pd.Series):
        return {
            "class": "Series",
            "name": value.name,
            "index": encode_index(value.index),
            **encode_column(value.array),
        }
    if isinstance(value, pd.DataFrame):
        return {
            "class": "DataFrame",
            "index": encode_index(value.index),
            "columns": encode_index(value.columns),
            "data": [encode_column(value.iloc[:, i].array) for i in range(value.shape[1])],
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


def decode(value: Any) -> Any:
    """Return the pandas object of a plain form; other values item by item."""
    if isinstance(value, dict) and value.get("class") == "Series":
        return pd.Series(
            decode_column(value),
            index=decode_index(value["index"]),
            name=value["name"],
            copy=True,
        )
    if isinstance(value, dict) and value.get("class") == "DataFrame":
        columns = decode_index(value["columns"])
        frame = pd.DataFrame(
            {i: decode_column(column) for i, column in enumerate(value["data"])},
            index=decode_index(value["index"]),
        )
        frame.columns = columns
        return frame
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
) -> dict[str, Any]:
    """Return the plain form of ``pd.Series(values, index, dtype, name)``, built in pandas."""
    return encode(pd.Series(values, index=index, name=name, dtype=dtype))


def frame(data: Any, index: Any = None, columns: Any = None) -> dict[str, Any]:
    """Return the plain form of ``pd.DataFrame(data, index, columns)``, built in pandas."""
    return encode(pd.DataFrame(data, index=index, columns=columns))
