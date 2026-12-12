"""Encoding of Python values as golden case JSON, and back.

A golden value is plain JSON, except for the values JSON cannot hold exactly. Those are
objects with one reserved key (a tag):

- ``{"$f64": "<16 hex digits>", "repr": "<decimal>"}``: a Python ``float`` as the bit
  pattern of its IEEE 754 double. ``repr`` is for the reader, the bits count.
- ``{"$np": {"dtype": "<f8", "b64": "..."}, "repr": "<text>"}``: a numpy scalar
  (``np.float64``, ``np.int64``, ``np.bool_``, ...) as its raw little-endian bytes. It is
  not a Python ``float`` or ``int``: its arithmetic differs.
- ``{"$nd": {"dtype": "<f8", "shape": [2, 3], "b64": "..."}}``: a numpy array as its raw
  little-endian bytes in C order (the order of its indices), base64 encoded. Larger arrays
  that compress hold ``zlib`` (base64 of the zlib stream) instead of ``b64``. An array
  whose memory is not C-contiguous also holds ``"order": "F"`` (Fortran-contiguous) or
  ``"order": "strided"`` with its ``strides`` in bytes, and an array that cannot be
  written to holds ``"writeable": false``. Only plain ``ndarray`` objects in aligned
  memory and native byte order are arrays of a case, see ``_check_plain_array``.
- ``{"$bytes": "..."}``: bytes, base64 encoded.
- ``{"$shared": "<name>"}``: a value of the ``shared`` table of the case, see ``share``.

The format is described for readers in ``parity/README.md``.
"""

import base64
import binascii
import dataclasses
import json
import struct
import zlib
from typing import Any, Optional

import numpy as np

FORMAT = "eos-golden/3"

TAG_FLOAT = "$f64"
TAG_SCALAR = "$np"
TAG_ARRAY = "$nd"
TAG_BYTES = "$bytes"
TAG_SHARED = "$shared"
TAGS = (TAG_FLOAT, TAG_SCALAR, TAG_ARRAY, TAG_BYTES, TAG_SHARED)

# Array element types a case can hold, as numpy type strings.
DTYPES = ("|b1", "|i1", "|u1", "<i2", "<u2", "<i4", "<u4", "<i8", "<u8", "<f4", "<f8")

# Memory layouts of an array that is not C-contiguous.
ORDER_FORTRAN = "F"
ORDER_STRIDED = "strided"

# Arrays of at least this many bytes are compressed if that makes them smaller.
COMPRESS_MIN_BYTES = 256

# Values whose text is at least this long are stored once when a case holds them twice.
SHARE_MIN_CHARS = 64

_INT64_MIN = -(2**63)
_INT64_MAX = 2**63 - 1


def float_to_hex(value: float) -> str:
    """Return the bit pattern of a double as 16 hex digits."""
    return struct.pack(">d", value).hex()


def hex_to_float(text: str) -> float:
    """Return the double with the given bit pattern of 16 hex digits."""
    if len(text) != 16:
        raise ValueError(f"expected 16 hex digits for a double, got {text!r}")
    value: float = struct.unpack(">d", bytes.fromhex(text))[0]
    return value


def _element_type(dtype: np.dtype) -> str:
    """Return the numpy type string of a supported element type.

    Raises:
        TypeError: If the type is not supported or not in native byte order. A byte-swapped
            array is another input than a native one (numba does not take it, and numpy
            sums it in chunks of its buffer), so it is not converted silently.
    """
    if not dtype.isnative:
        raise TypeError(
            f"element type {dtype.str} ({dtype}) is not in native byte order: numpy copies "
            "such an array through its buffer, so its results are not those of a native "
            "array (rust/PORTING.md), and a case holds little-endian bytes only; convert the "
            "value in the target"
        )
    if dtype.str not in DTYPES:
        raise TypeError(
            f"element type {dtype.str} ({dtype}) is not supported, see parity/codec.py; "
            "convert the value in the target"
        )
    return dtype.str


def _raw_bytes(array: np.ndarray) -> bytes:
    """Return the elements of an array in C order.

    Raises:
        ValueError: If a bool array holds bytes other than 0 and 1 (a view over raw memory).
            numpy treats every byte but 0 as true, but its operations on such bytes are not
            defined, and a reader cannot rebuild them from true and false.
    """
    raw = np.ascontiguousarray(array).tobytes(order="C")
    if array.dtype.kind == "b" and raw.strip(b"\x00\x01"):
        raise ValueError("a bool array holds bytes other than 0 and 1; convert it in the target")
    return raw


def _check_plain_array(array: np.ndarray) -> None:
    """Check that an array is one a case can hold.

    Raises:
        TypeError: If the array is an object of a subclass of ``ndarray`` (a masked array,
            ``np.matrix``, a record array): its operations are not those of an array with
            the same elements, and a case cannot say which class it was.
        ValueError: If the memory of the array is not aligned (``np.frombuffer`` with an odd
            offset, a field of a packed record): numpy copies such an array through its
            buffer, so e.g. its sum is another one than that of the same values in aligned
            memory, and a case cannot say that it was unaligned.
    """
    if type(array) is not np.ndarray:
        kind = type(array)
        raise TypeError(
            f"an array of the subclass {kind.__module__}.{kind.__qualname__} is not supported: "
            "its operations are not those of a plain ndarray with the same elements; convert "
            "the value in the target (np.asarray, or the data and the mask as two arrays)"
        )
    if not array.flags.aligned:
        raise ValueError(
            "the memory of an array is not aligned: numpy copies such an array through its "
            "buffer, so its results are not those of an aligned array (rust/PORTING.md), and "
            "a case cannot say that it was unaligned; copy the array in the target"
        )


def _encode_array(array: np.ndarray) -> dict[str, Any]:
    """Encode a numpy array as a ``$nd`` object.

    Raises:
        TypeError: If the array is of a subclass or of an unsupported element type.
        ValueError: If its memory is not aligned.
    """
    _check_plain_array(array)
    node: dict[str, Any] = {
        "dtype": _element_type(array.dtype),
        "shape": [int(n) for n in array.shape],
    }
    if not array.flags.c_contiguous:
        if array.flags.f_contiguous:
            node["order"] = ORDER_FORTRAN
        else:
            node["order"] = ORDER_STRIDED
            node["strides"] = [int(n) for n in array.strides]
    if not array.flags.writeable:
        node["writeable"] = False
    raw = _raw_bytes(array)
    packed = zlib.compress(raw, 9) if len(raw) >= COMPRESS_MIN_BYTES else raw
    if len(packed) < len(raw):
        node["zlib"] = base64.b64encode(packed).decode("ascii")
    else:
        node["b64"] = base64.b64encode(raw).decode("ascii")
    return {TAG_ARRAY: node}


def _encode_scalar(value: np.generic) -> dict[str, Any]:
    """Encode a numpy scalar as a ``$np`` object."""
    array = np.asarray(value)
    node = {
        "dtype": _element_type(array.dtype),
        "b64": base64.b64encode(_raw_bytes(array)).decode("ascii"),
    }
    return {TAG_SCALAR: node, "repr": repr(value.item())}


def encode(value: Any) -> Any:
    """Encode a Python value as a golden value.

    Supported: None, bool, int (64 bit signed), float, str, bytes, numpy scalars and arrays,
    list, tuple (stored as a list), dict with string keys and dataclass instances (stored as
    a dict of their fields).

    The scalar types must be exact: an ``IntEnum`` is not an ``int`` and a ``np.float64`` is
    not a ``float``. Values that would look like another value in the file are rejected, so
    that two different inputs never become the same golden value.

    Args:
        value: The value to encode. It is not changed; arrays are copied.

    Returns:
        A structure of dict, list, str, int, bool and None that ``dumps`` writes.

    Raises:
        TypeError: If the value or a part of it has an unsupported type (an array of a
            subclass of ``ndarray`` or in another byte order among them).
        ValueError: If an int does not fit 64 bits, a dict key is a reserved tag, a string
            cannot be written as UTF-8, a bool array holds other bytes than 0 and 1 or the
            memory of an array is not aligned.
    """
    kind = type(value)
    if value is None or kind is bool:
        return value
    if kind is str:
        try:
            value.encode("utf-8")
        except UnicodeEncodeError as error:
            raise ValueError(f"str {value!r} is not valid Unicode text: {error}") from error
        return value
    if kind is int:
        if not _INT64_MIN <= value <= _INT64_MAX:
            raise ValueError(f"int {value} does not fit 64 bits")
        return value
    if kind is float:
        return {TAG_FLOAT: float_to_hex(value), "repr": repr(value)}
    if isinstance(value, np.generic):
        return _encode_scalar(value)
    if isinstance(value, np.ndarray):
        return _encode_array(value)
    if kind is bytes:
        return {TAG_BYTES: base64.b64encode(value).decode("ascii")}
    if isinstance(value, (list, tuple)):
        return [encode(item) for item in value]
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {
            field.name: encode(getattr(value, field.name)) for field in dataclasses.fields(value)
        }
    if isinstance(value, dict):
        node = {}
        for key, item in value.items():
            if type(key) is not str:
                raise TypeError(f"dict key {key!r} is not a string")
            if key in TAGS:
                raise ValueError(f"dict key {key!r} is a reserved tag")
            node[encode(key)] = encode(item)
        return node
    raise TypeError(
        f"values of type {kind.__module__}.{kind.__qualname__} are not supported, see "
        "parity/codec.py; convert the value in the target"
    )


def _tag(node: Any) -> Optional[str]:
    """Return the tag of a golden value, None for plain JSON."""
    if isinstance(node, dict):
        for tag in TAGS:
            if tag in node:
                return tag
    return None


def array_bytes(node: dict[str, Any]) -> bytes:
    """Return the raw bytes of the inner object of a ``$nd`` or ``$np`` value.

    Raises:
        ValueError: If the bytes cannot be read, or if the object holds them twice (as
            ``b64`` and as ``zlib``): one of the two would be read and the other could say
            anything.
    """
    if "zlib" in node and "b64" in node:
        raise ValueError("an array holds its bytes once, as 'b64' or as 'zlib'")
    try:
        if "zlib" in node:
            return zlib.decompress(base64.b64decode(node["zlib"], validate=True))
        return base64.b64decode(node["b64"], validate=True)
    except (binascii.Error, zlib.error, KeyError) as error:
        raise ValueError(f"array data cannot be read: {error!r}") from error


def _decode_array(inner: dict[str, Any], shape: tuple[int, ...]) -> np.ndarray:
    """Return the C-contiguous array of the inner object of a ``$nd`` or ``$np`` value."""
    if inner["dtype"] not in DTYPES:
        raise ValueError(f"array element type {inner['dtype']!r} is not supported")
    dtype = np.dtype(inner["dtype"])
    raw = array_bytes(inner)
    if len(raw) != dtype.itemsize * int(np.prod(shape, dtype=np.int64)):
        raise ValueError(f"array of shape {shape} and type {dtype.str} has {len(raw)} bytes")
    return np.frombuffer(raw, dtype=dtype).reshape(shape).copy()


def decode(node: Any, shared: Optional[dict[str, Any]] = None) -> Any:
    """Decode a golden value into a Python value.

    Args:
        node: A golden value as ``json.loads`` returns it.
        shared: The ``shared`` table of the case, needed if the value refers to it.

    Returns:
        float for ``$f64``, a numpy scalar for ``$np``, a numpy array for ``$nd`` (in
        Fortran order if it was recorded so; a strided array comes back C-contiguous;
        read-only if it was recorded so), bytes for ``$bytes``, lists and dicts for JSON
        arrays and objects.

    Raises:
        ValueError: If the value is malformed.
    """
    tag = _tag(node)
    if tag == TAG_FLOAT:
        return hex_to_float(node[TAG_FLOAT])
    if tag == TAG_SCALAR:
        return _decode_array(node[TAG_SCALAR], ())[()]
    if tag == TAG_ARRAY:
        inner = node[TAG_ARRAY]
        array = _decode_array(inner, tuple(inner["shape"]))
        order = inner.get("order")
        if order not in (None, ORDER_FORTRAN, ORDER_STRIDED):
            raise ValueError(f"array order {order!r} is not supported")
        if inner.get("writeable", False) is not False:
            raise ValueError("the key 'writeable' of an array is only written as false")
        if order == ORDER_FORTRAN:
            array = np.asfortranarray(array)
        if "writeable" in inner:
            array.flags.writeable = False
        return array
    if tag == TAG_BYTES:
        return base64.b64decode(node[TAG_BYTES], validate=True)
    if tag == TAG_SHARED:
        if shared is None or node[TAG_SHARED] not in shared:
            raise ValueError(f"shared value {node[TAG_SHARED]!r} is not in the case")
        return decode(shared[node[TAG_SHARED]], shared)
    if isinstance(node, list):
        return [decode(item, shared) for item in node]
    if isinstance(node, dict):
        return {key: decode(item, shared) for key, item in node.items()}
    return node


def first_difference(left: Any, right: Any, path: str = "") -> Optional[str]:
    """Return where two golden values differ first, None if they are the same.

    The comparison is that of the file, not of Python: ``1`` is not ``True``, and two
    objects with the same entries in another order differ (the order of a dict is part of
    the behavior of the reference).

    Args:
        left: A golden value.
        right: The golden value to compare it with.
        path: The path of the values, for the result.

    Returns:
        The path of the first difference with a short description, or None.
    """
    if isinstance(left, dict) and isinstance(right, dict):
        for key in [*left, *(key for key in right if key not in left)]:
            if key not in left or key not in right:
                return f"{path}.{key} (only in one of them)"
        if list(left) != list(right):
            return f"{path or '.'} (keys in the order {list(left)} and {list(right)})"
        for key in left:
            found = first_difference(left[key], right[key], f"{path}.{key}")
            if found:
                return found
        return None
    if isinstance(left, list) and isinstance(right, list):
        if len(left) != len(right):
            return f"{path or '.'} (lengths {len(left)} and {len(right)})"
        for position, (one, other) in enumerate(zip(left, right, strict=True)):
            found = first_difference(one, other, f"{path}[{position}]")
            if found:
                return found
        return None
    return None if type(left) is type(right) and left == right else path or "."


def share(document: dict[str, Any]) -> dict[str, Any]:
    """Store arrays and bytes that a case holds more than once only once.

    Calls of one case often get the same arrays. Each array or bytes value of
    ``document["calls"]`` that occurs at least twice and is not short moves to
    ``document["shared"]`` under a name (``s0``, ``s1``, ... in order of first use) and is
    replaced by ``{"$shared": "<name>"}``.

    This only saves space. Two places with the same ``$shared`` name hold equal values; it
    says nothing about whether they were one object in Python. That is recorded in the
    ``aliases`` of a call (``parity/case.py``).

    Args:
        document: A case without ``shared`` table.

    Returns:
        The case with the ``shared`` table before ``calls``, or unchanged if nothing repeats.
    """
    counts: dict[str, int] = {}

    def count(node: Any) -> None:
        if _tag(node) in (TAG_ARRAY, TAG_BYTES):
            text = json.dumps(node)
            if len(text) >= SHARE_MIN_CHARS:
                counts[text] = counts.get(text, 0) + 1
        elif isinstance(node, list):
            for item in node:
                count(item)
        elif isinstance(node, dict) and _tag(node) is None:
            for item in node.values():
                count(item)

    names: dict[str, str] = {}
    table: dict[str, Any] = {}

    def replace(node: Any) -> Any:
        if _tag(node) in (TAG_ARRAY, TAG_BYTES):
            text = json.dumps(node)
            if counts.get(text, 0) < 2:
                return node
            if text not in names:
                names[text] = f"s{len(names)}"
                table[names[text]] = node
            return {TAG_SHARED: names[text]}
        if isinstance(node, list):
            return [replace(item) for item in node]
        if isinstance(node, dict) and _tag(node) is None:
            return {key: replace(item) for key, item in node.items()}
        return node

    count(document["calls"])
    calls = replace(document["calls"])
    if not table:
        return document
    result = {key: item for key, item in document.items() if key != "calls"}
    result["shared"] = table
    result["calls"] = calls
    return result


def normalize(document: dict[str, Any]) -> dict[str, Any]:
    """Return a case with shared values put back in place and no array compressed.

    Two cases with the same content have the same normal form, however their arrays are
    stored.
    """
    shared = document.get("shared", {})

    def plain(node: Any) -> Any:
        tag = _tag(node)
        if tag == TAG_SHARED:
            return plain(shared[node[TAG_SHARED]])
        if tag == TAG_ARRAY:
            inner = node[TAG_ARRAY]
            raw = base64.b64encode(array_bytes(inner)).decode("ascii")
            kept = {key: item for key, item in inner.items() if key not in ("b64", "zlib")}
            return {TAG_ARRAY: {**kept, "b64": raw}}
        if tag is not None:
            return node
        if isinstance(node, list):
            return [plain(item) for item in node]
        if isinstance(node, dict):
            return {key: plain(item) for key, item in node.items()}
        return node

    return {key: plain(item) for key, item in document.items() if key != "shared"}


def _is_scalar(node: Any) -> bool:
    """Return whether a golden value is written on one line."""
    return not isinstance(node, (list, dict)) or _tag(node) is not None


def _write(node: Any, indent: int, parts: list[str]) -> None:
    """Append the text of a golden value to ``parts``."""
    if _is_scalar(node):
        parts.append(json.dumps(node, ensure_ascii=True, allow_nan=False))
        return
    pad = " " * (indent + 1)
    if isinstance(node, list):
        if all(_is_scalar(item) and not isinstance(item, dict) for item in node):
            parts.append(json.dumps(node, ensure_ascii=True, allow_nan=False))
            return
        parts.append("[\n")
        for position, item in enumerate(node):
            parts.append(pad)
            _write(item, indent + 1, parts)
            parts.append(",\n" if position < len(node) - 1 else "\n")
        parts.append(" " * indent + "]")
        return
    if not node:
        parts.append("{}")
        return
    parts.append("{\n")
    for position, (key, item) in enumerate(node.items()):
        parts.append(f"{pad}{json.dumps(key, ensure_ascii=True)}: ")
        _write(item, indent + 1, parts)
        parts.append(",\n" if position < len(node) - 1 else "\n")
    parts.append(" " * indent + "}")


def dumps(document: dict[str, Any]) -> str:
    """Return the text of a case file.

    The layout is fixed, so the same case always gives the same bytes: one line per dict
    entry and list item, tagged values and lists of plain scalars on one line, ASCII only,
    keys in the order of the dict, a newline at the end.
    """
    parts: list[str] = []
    _write(document, 0, parts)
    parts.append("\n")
    return "".join(parts)


def _unique_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Return the object of a JSON text, refusing a key that occurs twice.

    ``json.loads`` keeps the last value of a repeated key without a word. A file with such
    a key has two readings, and the Rust loader rejects it.
    """
    node: dict[str, Any] = {}
    for key, value in pairs:
        if key in node:
            raise ValueError(f"the key {key!r} occurs twice in one object")
        node[key] = value
    return node


def loads(text: str) -> dict[str, Any]:
    """Return the case of a case file text.

    Raises:
        ValueError: If the text is not a case of the supported format, or if an object of
            it holds a key twice.
    """
    document = json.loads(text, object_pairs_hook=_unique_keys)
    if not isinstance(document, dict) or document.get("format") != FORMAT:
        raise ValueError(f"not a golden case of format {FORMAT}")
    return document
