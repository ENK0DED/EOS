"""Encoding of Python values as golden case JSON, and back.

A golden value is plain JSON, except for the values JSON cannot hold exactly. Those are
objects with one reserved key (a tag):

- ``{"$f64": "<16 hex digits>", "repr": "<decimal>"}``: a float as the bit pattern of its
  IEEE 754 double. ``repr`` is for the reader, the bits count.
- ``{"$nd": {"dtype": "<f8", "shape": [2, 3], "b64": "..."}}``: a numpy array as its raw
  little-endian bytes in C order, base64 encoded. Larger arrays that compress hold ``zlib``
  (base64 of the zlib stream) instead of ``b64``.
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

FORMAT = "eos-golden/1"

TAG_FLOAT = "$f64"
TAG_ARRAY = "$nd"
TAG_BYTES = "$bytes"
TAG_SHARED = "$shared"
TAGS = (TAG_FLOAT, TAG_ARRAY, TAG_BYTES, TAG_SHARED)

# Array element types a case can hold, as numpy type strings.
DTYPES = ("|b1", "|i1", "|u1", "<i2", "<u2", "<i4", "<u4", "<i8", "<u8", "<f4", "<f8")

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


def _encode_array(array: np.ndarray) -> dict[str, Any]:
    """Encode a numpy array as a ``$nd`` object."""
    dtype = array.dtype
    if dtype.byteorder == ">":
        dtype = dtype.newbyteorder("<")
    if dtype.str not in DTYPES:
        raise TypeError(f"array element type {array.dtype} is not supported, see parity/codec.py")
    raw = np.ascontiguousarray(array, dtype=dtype).tobytes(order="C")
    node: dict[str, Any] = {"dtype": dtype.str, "shape": [int(n) for n in array.shape]}
    packed = zlib.compress(raw, 9) if len(raw) >= COMPRESS_MIN_BYTES else raw
    if len(packed) < len(raw):
        node["zlib"] = base64.b64encode(packed).decode("ascii")
    else:
        node["b64"] = base64.b64encode(raw).decode("ascii")
    return {TAG_ARRAY: node}


def encode(value: Any) -> Any:
    """Encode a Python value as a golden value.

    Supported: None, bool, int (64 bit signed), float, str, bytes, numpy scalars and arrays,
    list, tuple (stored as a list), dict with string keys and dataclass instances (stored as
    a dict of their fields).

    Args:
        value: The value to encode. It is not changed; arrays are copied.

    Returns:
        A structure of dict, list, str, int, bool and None that ``dumps`` writes.

    Raises:
        TypeError: If the value or a part of it has an unsupported type.
        ValueError: If an int does not fit 64 bits or a dict key is a reserved tag.
    """
    if value is None or isinstance(value, (bool, str)):
        return value
    if isinstance(value, np.bool_):
        return bool(value)
    if isinstance(value, (int, np.integer)):
        number = int(value)
        if not _INT64_MIN <= number <= _INT64_MAX:
            raise ValueError(f"int {number} does not fit 64 bits")
        return number
    if isinstance(value, (float, np.float64)):
        number_f = float(value)
        return {TAG_FLOAT: float_to_hex(number_f), "repr": repr(number_f)}
    if isinstance(value, (np.ndarray, np.generic)):
        # Other numpy scalars keep their type as an array without dimensions.
        return _encode_array(np.asarray(value))
    if isinstance(value, (bytes, bytearray)):
        return {TAG_BYTES: base64.b64encode(bytes(value)).decode("ascii")}
    if isinstance(value, (list, tuple)):
        return [encode(item) for item in value]
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {
            field.name: encode(getattr(value, field.name)) for field in dataclasses.fields(value)
        }
    if isinstance(value, dict):
        node = {}
        for key, item in value.items():
            if not isinstance(key, str):
                raise TypeError(f"dict key {key!r} is not a string")
            if key in TAGS:
                raise ValueError(f"dict key {key!r} is a reserved tag")
            node[key] = encode(item)
        return node
    raise TypeError(f"values of type {type(value).__name__} are not supported, see parity/codec.py")


def _tag(node: Any) -> Optional[str]:
    """Return the tag of a golden value, None for plain JSON."""
    if isinstance(node, dict):
        for tag in TAGS:
            if tag in node:
                return tag
    return None


def array_bytes(node: dict[str, Any]) -> bytes:
    """Return the raw bytes of the inner object of a ``$nd`` value."""
    try:
        if "zlib" in node:
            return zlib.decompress(base64.b64decode(node["zlib"], validate=True))
        return base64.b64decode(node["b64"], validate=True)
    except (binascii.Error, zlib.error, KeyError) as error:
        raise ValueError(f"array data cannot be read: {error!r}") from error


def decode(node: Any, shared: Optional[dict[str, Any]] = None) -> Any:
    """Decode a golden value into a Python value.

    Args:
        node: A golden value as ``json.loads`` returns it.
        shared: The ``shared`` table of the case, needed if the value refers to it.

    Returns:
        float for ``$f64``, a writable numpy array for ``$nd``, bytes for ``$bytes``, lists
        and dicts for JSON arrays and objects.

    Raises:
        ValueError: If the value is malformed.
    """
    tag = _tag(node)
    if tag == TAG_FLOAT:
        return hex_to_float(node[TAG_FLOAT])
    if tag == TAG_ARRAY:
        inner = node[TAG_ARRAY]
        if inner["dtype"] not in DTYPES:
            raise ValueError(f"array element type {inner['dtype']!r} is not supported")
        dtype = np.dtype(inner["dtype"])
        shape = tuple(inner["shape"])
        raw = array_bytes(inner)
        if len(raw) != dtype.itemsize * int(np.prod(shape, dtype=np.int64)):
            raise ValueError(f"array of shape {shape} and type {dtype.str} has {len(raw)} bytes")
        return np.frombuffer(raw, dtype=dtype).reshape(shape).copy()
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


def share(document: dict[str, Any]) -> dict[str, Any]:
    """Store arrays and bytes that a case holds more than once only once.

    Calls of one case often get the same arrays. Each array or bytes value of
    ``document["calls"]`` that occurs at least twice and is not short moves to
    ``document["shared"]`` under a name (``s0``, ``s1``, ... in order of first use) and is
    replaced by ``{"$shared": "<name>"}``.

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
            return {TAG_ARRAY: {"dtype": inner["dtype"], "shape": inner["shape"], "b64": raw}}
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


def loads(text: str) -> dict[str, Any]:
    """Return the case of a case file text.

    Raises:
        ValueError: If the text is not a case of the supported format.
    """
    document = json.loads(text)
    if not isinstance(document, dict) or document.get("format") != FORMAT:
        raise ValueError(f"not a golden case of format {FORMAT}")
    return document
