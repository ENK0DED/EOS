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
from typing import Any, Callable, Optional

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


def _check_no_reference(entry: Any, name: str) -> None:
    """Check that an entry of the shared table holds no reference to the table.

    Raises:
        ValueError: If it does, also inside a list or a dict of the entry. The recorder
            moves arrays and bytes into the table, never a reference, and a reader that
            followed one would not end for an entry that leads to itself.
    """
    todo = [entry]
    while todo:
        node = todo.pop()
        tag = _tag(node)
        if tag == TAG_SHARED:
            raise ValueError(
                f"the shared value {name!r} refers to the shared value {node[TAG_SHARED]!r}: "
                "an entry of the shared table holds no reference to it"
            )
        if tag is None and isinstance(node, list):
            todo.extend(node)
        elif tag is None and isinstance(node, dict):
            todo.extend(node.values())


def _shared_value(shared: Optional[dict[str, Any]], name: Any) -> Any:
    """Return the entry of the shared table that a ``$shared`` value names.

    Raises:
        ValueError: If the table has no such entry, or if the entry holds a reference
            itself (see ``_check_no_reference``). So a reference is followed once.
    """
    if shared is None or not isinstance(name, str) or name not in shared:
        raise ValueError(f"shared value {name!r} is not in the case")
    _check_no_reference(shared[name], name)
    return shared[name]


# The entries a tagged value has next to its tag, and those of the inner object of an
# array and of a numpy scalar. The Rust loader allows the same ones.
_NEXT_TO_TAG: dict[str, tuple[str, ...]] = {
    TAG_FLOAT: ("repr",),
    TAG_SCALAR: ("repr",),
    TAG_ARRAY: (),
    TAG_BYTES: (),
    TAG_SHARED: (),
}
_ARRAY_ENTRIES = ("dtype", "shape", "order", "strides", "writeable", "b64", "zlib")
_SCALAR_ENTRIES = ("dtype", "b64")


def _check_entries(node: dict[str, Any], tag: str) -> None:
    """Check that a tagged value holds no entry that the format does not know.

    Raises:
        ValueError: If it does. Such an entry has no meaning, and a reader that looks at
            the tag alone would drop it without a word.
    """
    for key in node:
        if key != tag and key not in _NEXT_TO_TAG[tag]:
            raise ValueError(f"unexpected entry {key!r} next to {tag!r}")
    if tag in (TAG_ARRAY, TAG_SCALAR):
        inner = node[tag]
        if not isinstance(inner, dict):
            raise ValueError(f"the value of {tag!r} is not an object")
        for key in inner:
            if key not in (_ARRAY_ENTRIES if tag == TAG_ARRAY else _SCALAR_ENTRIES):
                raise ValueError(f"unexpected entry {key!r} in {tag!r}")


def _contiguous(shape: tuple[int, ...], strides: list[int], size: int, fortran: bool) -> bool:
    """Return whether numpy takes an array with these strides as C-contiguous.

    With ``fortran`` as Fortran-contiguous. An array without elements is both, and the
    stride of a dimension of the length 1 does not count.
    """
    if 0 in shape:
        return True
    step = size
    for dimension in range(len(shape)) if fortran else reversed(range(len(shape))):
        if shape[dimension] != 1:
            if strides[dimension] != step:
                return False
            step *= shape[dimension]
    return True


def array_strides(inner: dict[str, Any]) -> list[int]:
    """Return the strides in bytes of the inner object of a ``$nd`` value.

    The recorder writes one form for each layout: nothing for an array numpy takes as
    C-contiguous, ``F`` for one that is Fortran-contiguous only, the strides for every
    other. For the first two these are the strides of that order, and zeros for an array
    without elements (numpy's own strides of such an array and of a dimension of the
    length 1 can be others, which changes nothing: no element is reached by them).

    Raises:
        ValueError: If the layout is written in another form (a second text for the same
            array), or is one that no recorded array has: strides that are not multiples
            of the element size are unaligned memory, which the recorder refuses.
    """
    shape = tuple(inner["shape"])
    size = np.dtype(inner["dtype"]).itemsize
    order = inner.get("order")
    if "order" in inner and not isinstance(order, str):
        # A missing entry is C order; null is another text for it.
        raise ValueError(f"order: expected a string, found {order!r}")
    if order == ORDER_STRIDED:
        strides = inner.get("strides")
        if not isinstance(strides, list) or any(type(stride) is not int for stride in strides):
            raise ValueError("strides is not a list of ints")
        if len(strides) != len(shape):
            raise ValueError(f"{len(strides)} strides for {len(shape)} dimensions")
        for fortran, name in ((False, "C order, which has no order entry"), (True, "Fortran")):
            if _contiguous(shape, strides, size, fortran):
                name = name if not fortran else "Fortran order, which is the order 'F'"
                raise ValueError(
                    f"the strides {strides} of an array of the shape {list(shape)} are {name}"
                )
        for dimension, stride in enumerate(strides):
            if shape[dimension] > 1 and stride % size:
                raise ValueError(
                    f"the stride {stride} of dimension {dimension} is not a multiple of the "
                    f"{size} bytes of an element: the memory of such an array is not aligned, "
                    "and the recorder refuses it"
                )
        return list(strides)
    if "strides" in inner:
        if order is None:
            raise ValueError("strides without the order 'strided'")
        raise ValueError(f"strides with the order {order!r}")
    if order not in (None, ORDER_FORTRAN):
        raise ValueError(f"array order {order!r} is not supported")
    strides = [0] * len(shape)
    step = size
    for dimension in range(len(shape)) if order == ORDER_FORTRAN else reversed(range(len(shape))):
        strides[dimension] = step
        step *= shape[dimension]
    # An array without elements is C order for numpy, whatever its shape.
    if order == ORDER_FORTRAN and _contiguous(shape, strides, size, False):
        raise ValueError(
            f"an array of the shape {list(shape)} in Fortran order is in C order as well, "
            "which has no order entry"
        )
    return [0] * len(shape) if 0 in shape else strides


def _element_addresses(shape: tuple[int, ...], strides: list[int]) -> np.ndarray:
    """Return the distance in bytes of each element from the first one, in C order."""
    addresses = np.zeros(shape, dtype=np.int64)
    for dimension, (length, stride) in enumerate(zip(shape, strides, strict=True)):
        steps = np.arange(length, dtype=np.int64) * stride
        addresses += steps.reshape([-1 if axis == dimension else 1 for axis in range(len(shape))])
    return addresses.reshape(-1)


def _check_one_value_per_place(array: np.ndarray, strides: list[int]) -> None:
    """Check that elements of a strided array that are one place in memory are equal.

    Raises:
        ValueError: If two of them differ (a stride of 0, as ``np.broadcast_to`` gives it,
            with different values along that dimension).
    """
    addresses = _element_addresses(array.shape, strides)
    _, first, group = np.unique(addresses, return_index=True, return_inverse=True)
    # The bytes count: a NaN is the element it is, and a zero has its sign.
    raw = np.ascontiguousarray(array).reshape(-1).view(f"u{array.dtype.itemsize}")
    different = np.flatnonzero(raw != raw[first][group])
    if different.size:
        position = int(different[0])
        raise ValueError(
            f"with the strides {strides} the elements {int(first[group[position]])} and "
            f"{position} are one place in memory, and they hold different values"
        )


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
        ValueError: If the value is malformed: bytes that cannot be read, an entry that
            the format does not know, a memory layout that the recorder does not write
            (see ``array_strides``), or a shared value that refers to a shared value.
    """
    tag = _tag(node)
    if tag is not None:
        _check_entries(node, tag)
    if tag == TAG_FLOAT:
        return hex_to_float(node[TAG_FLOAT])
    if tag == TAG_SCALAR:
        return _decode_array(node[TAG_SCALAR], ())[()]
    if tag == TAG_ARRAY:
        inner = node[TAG_ARRAY]
        array = _decode_array(inner, tuple(inner["shape"]))
        order = inner.get("order")
        strides = array_strides(inner)
        if order == ORDER_STRIDED:
            _check_one_value_per_place(array, strides)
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
        # The entry holds no reference, so the table is not needed below it.
        return decode(_shared_value(shared, node[TAG_SHARED]), None)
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

    Raises:
        ValueError: If a tagged value holds an entry that the format does not know. The
            normal form keeps what the format defines, so such an entry would be dropped
            and a file with it would equal one without. Also if a reference names no
            shared value, or one that holds a reference itself: a chain of references
            is no other storage of the same content, the Rust loader refuses it.
    """
    shared = document.get("shared", {})

    def plain(node: Any) -> Any:
        tag = _tag(node)
        if tag is not None:
            _check_entries(node, tag)
        if tag == TAG_SHARED:
            return plain(_shared_value(shared, node[TAG_SHARED]))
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


def _plain(node: Any, shared: dict[str, Any]) -> Any:
    """Return a golden value, or the shared value it refers to."""
    if _tag(node) == TAG_SHARED:
        _check_entries(node, TAG_SHARED)
        return _shared_value(shared, node[TAG_SHARED])
    return node


def _one_content(left: Any, right: Any, shared: dict[str, Any]) -> bool:
    """Return whether two golden values can be one Python object.

    What the values are counts, not how the file writes them: the order of the entries of
    a tagged value, a ``repr``, ``b64`` or ``zlib`` and ``$shared`` make no difference.
    Types, the order of the keys of a dict, element type, shape, memory layout and
    read-only mark of an array do, and so does every bit: one object has one bit
    pattern, so a NaN equals only the NaN with the same sign and payload, and ``0.0`` is
    not ``-0.0``. The Rust loader decides the same way.

    Args:
        left: A golden value that ``validate`` has checked.
        right: The golden value to compare it with.
        shared: The ``shared`` table of the case.
    """
    left, right = _plain(left, shared), _plain(right, shared)
    tag = _tag(left)
    if tag != _tag(right):
        return False
    if tag == TAG_FLOAT:
        return bytes.fromhex(left[tag]) == bytes.fromhex(right[tag])
    if tag == TAG_BYTES:
        return base64.b64decode(left[tag]) == base64.b64decode(right[tag])
    if tag == TAG_SCALAR:
        one, other = left[tag], right[tag]
        return bool(one["dtype"] == other["dtype"] and array_bytes(one) == array_bytes(other))
    if tag == TAG_ARRAY:
        one, other = left[tag], right[tag]
        return bool(
            one["dtype"] == other["dtype"]
            and one["shape"] == other["shape"]
            and one.get("order") == other.get("order")
            and array_strides(one) == array_strides(other)
            and ("writeable" in one) == ("writeable" in other)
            and array_bytes(one) == array_bytes(other)
        )
    if isinstance(left, dict) and isinstance(right, dict):
        return list(left) == list(right) and all(
            _one_content(left[key], right[key], shared) for key in left
        )
    if isinstance(left, list) and isinstance(right, list):
        return len(left) == len(right) and all(
            _one_content(one, other, shared) for one, other in zip(left, right, strict=True)
        )
    return type(left) is type(right) and bool(left == right)


def _resolve(
    path: Any, arguments: dict[str, Any], result: Any, has_result: bool, shared: dict[str, Any]
) -> Any:
    """Return the golden value that a path of an alias group leads to.

    Args:
        path: The path as the file holds it.
        arguments: The arguments as they were when the groups were taken.
        result: The result, if there was one then.
        has_result: Whether there was a result then.
        shared: The ``shared`` table of the case.

    Raises:
        ValueError: If the path is not a list of names and positions, or leads nowhere.
    """
    parts_ok = isinstance(path, list) and all(
        type(part) is str or (type(part) is int and part >= 0) for part in path
    )
    if not parts_ok:
        raise ValueError(f"a path is a list of names and positions, found {path!r}")
    missing = ValueError(f"the path {path} does not exist in the call")
    if len(path) >= 2 and path[0] == "args" and type(path[1]) is str:
        if path[1] not in arguments:
            raise missing
        node, rest = arguments[path[1]], path[2:]
    elif path[:1] == ["result"]:
        if not has_result:
            raise missing
        node, rest = result, path[1:]
    else:
        raise ValueError(f"the path {path} does not start with an argument or the result")
    for part in rest:
        node = _plain(node, shared)
        if type(part) is str and isinstance(node, dict) and _tag(node) is None and part in node:
            node = node[part]
        elif type(part) is int and isinstance(node, list) and part < len(node):
            node = node[part]
        else:
            raise missing
    return _plain(node, shared)


def _occupied_bytes(inner: dict[str, Any], first: int) -> tuple[int, np.ndarray, np.ndarray]:
    """Return where an array lies in the memory of its group, and what it holds there.

    Args:
        inner: The inner object of a ``$nd`` value with at least one element.
        first: The address of its first element.

    Returns:
        The lowest address of the array, the addresses of all its bytes in rising order,
        and the byte at each of them.
    """
    size = np.dtype(inner["dtype"]).itemsize
    elements = first + _element_addresses(tuple(inner["shape"]), array_strides(inner))
    addresses = (elements[:, None] + np.arange(size, dtype=np.int64)).reshape(-1)
    # Elements at one place hold one value (``decode`` checks it), so any of them will do.
    occupied, position = np.unique(addresses, return_index=True)
    held = np.frombuffer(array_bytes(inner), dtype=np.uint8)[position]
    return int(elements.min()), occupied, held


def _check_overlap(members: Any, resolve: Callable[[Any], Any]) -> list[Any]:
    """Check the members of an overlap group, and return their paths.

    The recorder writes such a group for arrays that are connected by shared elements
    (``parity.case.aliases``), with the offset of each from the lowest address of the group.

    Raises:
        ValueError: If the members are not such arrays: not aligned together, with
            different bytes at an address that two of them occupy, or not connected.
    """
    if not isinstance(members, list):
        raise ValueError("members is not a list")
    paths, places = [], []
    for member in members:
        if not isinstance(member, dict) or set(member) != {"path", "offset"}:
            raise ValueError(f"a member holds 'path' and 'offset', found {member!r}")
        path, offset = member["path"], member["offset"]
        if type(offset) is not int or offset < 0:
            raise ValueError(f"offset is not a count of bytes: {offset!r}")
        node = resolve(path)
        if _tag(node) != TAG_ARRAY:
            raise ValueError(f"the path {path} leads to no array")
        inner = node[TAG_ARRAY]
        if 0 in inner["shape"]:
            raise ValueError(f"the array at {path} has no elements to share")
        low, occupied, held = _occupied_bytes(inner, offset)
        paths.append(path)
        places.append((low, np.dtype(inner["dtype"]).itemsize, occupied, held, offset))
    if not places:
        return paths
    lowest = min(low for low, *_ in places)
    if lowest != 0:
        raise ValueError(
            "the offsets of a group count from its lowest address, the lowest of these "
            f"arrays is at {lowest}"
        )
    # numpy puts an array at a multiple of the size of its elements (the recorder refuses
    # other arrays). The address of the group is not in the file, so the offsets are
    # compared with each other: an array with the largest elements lies at a multiple of
    # every element size, and each array a multiple of its own size away from it. A uint8
    # view may start one byte before a float64 array, an int16 array may not.
    widest = max(range(len(places)), key=lambda position: places[position][1])
    for path, (_, size, _, _, offset) in zip(paths, places, strict=True):
        distance = abs(offset - places[widest][4])
        if distance % size:
            raise ValueError(
                f"the array at {path} lies {distance} bytes from the array at "
                f"{paths[widest]}, which is not a multiple of the {size} bytes of its "
                "elements: the two are not both aligned"
            )
    # One address holds one byte, whichever array it is read through.
    joined: dict[int, list[int]] = {position: [] for position in range(len(places))}
    for position, (_, _, occupied, held, _) in enumerate(places):
        for earlier in range(position):
            _, at_earlier, at_this = np.intersect1d(
                places[earlier][2], occupied, assume_unique=True, return_indices=True
            )
            if not at_this.size:
                continue
            joined[earlier].append(position)
            joined[position].append(earlier)
            different = np.flatnonzero(places[earlier][3][at_earlier] != held[at_this])
            if different.size:
                raise ValueError(
                    f"the arrays at {paths[earlier]} and {paths[position]} hold "
                    f"different bytes at the offset {int(occupied[at_this[different[0]]])} "
                    "of their group, which is one place in memory"
                )
    reached, todo = {0}, [0]
    while todo:
        for position in joined[todo.pop()]:
            if position not in reached:
                reached.add(position)
                todo.append(position)
    for position, path in enumerate(paths):
        if position not in reached:
            raise ValueError(f"the array at {path} shares no memory with the others of its group")
    return paths


def _check_groups(groups: Any, resolve: Callable[[Any], Any], shared: dict[str, Any]) -> None:
    """Check the alias groups of a call against the values they name.

    Raises:
        ValueError: If a group is not one that the recorder writes for these values.
    """
    if not isinstance(groups, list):
        raise ValueError("expected a list of groups")
    for group in groups:
        if not isinstance(group, dict):
            raise ValueError(f"a group is an object, found {group!r}")
        kind = group.get("kind")
        if kind not in ("same", "overlap"):
            raise ValueError(f"alias kind {kind!r} is not known")
        content = "paths" if kind == "same" else "members"
        for key in group:
            if key not in ("kind", content):
                raise ValueError(f"unexpected entry {key!r} in a group of the kind {kind!r}")
        if content not in group:
            raise ValueError(f"the entry {content!r} is missing")
        if kind == "same":
            if not isinstance(group["paths"], list):
                raise ValueError("paths is not a list")
            paths = group["paths"]
            values = [resolve(path) for path in paths]
            for path, value in zip(paths, values, strict=True):
                mutable = isinstance(value, list) or _tag(value) in (None, TAG_ARRAY)
                if not mutable or not isinstance(value, (list, dict)):
                    raise ValueError(
                        f"the path {path} leads to no object that can be changed in place"
                    )
                if not _one_content(values[0], value, shared):
                    raise ValueError(
                        f"the paths {paths[0]} and {path} are one object and hold different values"
                    )
        else:
            paths = _check_overlap(group["members"], resolve)
        if len(paths) < 2:
            raise ValueError("an alias group holds at least two paths")
        for position, path in enumerate(paths):
            if path in paths[:position]:
                raise ValueError(f"the path {path} is in the group twice")


def _check_aliases(call: dict[str, Any], shared: dict[str, Any]) -> None:
    """Check the ``aliases`` of a call against its values before and after it.

    Raises:
        ValueError: If the entry is not one that the recorder writes for this call. The
            groups before the call are checked against the values after it as well if the
            entry holds no groups of their own for then: they are those after the call.
    """
    entry = call["aliases"]
    if not isinstance(entry, dict):
        raise ValueError("aliases: expected an object")
    for key in entry:
        if key not in ("before", "after"):
            raise ValueError(f"aliases: unexpected entry {key!r}")
    if "before" not in entry:
        raise ValueError("aliases: the entry 'before' is missing")
    if "after" in entry and entry["after"] == entry["before"]:
        raise ValueError(
            "aliases: the groups after the call are only written if they differ from those "
            "before it"
        )
    if not entry["before"] and not entry.get("after"):
        raise ValueError("aliases: a call without alias groups has no entry")
    arguments = call.get("args", {})
    changed = {**arguments, **call.get("after", {})}
    has_result = "result" in call
    result = call.get("result")

    def before(path: Any) -> Any:
        return _resolve(path, arguments, None, False, shared)

    def after(path: Any) -> Any:
        return _resolve(path, changed, result, has_result, shared)

    for groups, resolve, name in (
        (entry["before"], before, "aliases.before"),
        (entry.get("after", entry["before"]), after, "aliases.after"),
    ):
        if name == "aliases.after" and "after" not in entry:
            name = "aliases.before, after the call"
        try:
            _check_groups(groups, resolve, shared)
        except ValueError as error:
            raise ValueError(f"{name}: {error}") from error


def validate(document: dict[str, Any]) -> None:
    """Check that the values and the aliases of a case are such that the recorder writes.

    The Rust loader refuses the same records, so a file cannot be good for one reader and
    malformed for the other: an unknown entry of a tagged value, a shared value that
    refers to a shared value, a memory layout in another form than the recorder's or one
    that no recorded array has, and alias groups that do not fit the values of their call
    (``parity/README.md``). This is not the whole
    check of the Rust loader: it does not look at the reference, the sweeps or the names.

    Args:
        document: A case, or a part of one, as ``json.loads`` returns it.

    Raises:
        ValueError: If a value or an alias entry is malformed, with the place.
    """
    shared = document.get("shared", {})
    if not isinstance(shared, dict):
        raise ValueError("shared: expected an object")
    # Before any reference is followed: no entry of the table holds one.
    for name, entry in shared.items():
        try:
            _check_no_reference(entry, name)
        except ValueError as error:
            raise ValueError(f"shared.{name}: {error}") from error

    def check(node: Any, place: str) -> None:
        tag = _tag(node)
        try:
            if tag == TAG_SHARED:
                _plain(node, shared)
            elif tag is not None:
                decode(node)
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError(f"{place}: {error}") from error
        if tag is not None:
            return
        if isinstance(node, list):
            for position, item in enumerate(node):
                check(item, f"{place}[{position}]")
        elif isinstance(node, dict):
            for key, item in node.items():
                check(item, f"{place}.{key}")

    for name, node in shared.items():
        check(node, f"shared.{name}")
    for key, node in document.items():
        if key not in ("shared", "calls"):
            check(node, key)
    calls = document.get("calls", [])
    if not isinstance(calls, list):
        raise ValueError("calls: expected a list")
    for index, call in enumerate(calls):
        if not isinstance(call, dict):
            raise ValueError(f"calls[{index}]: expected an object")
        for key in ("args", "after", "result"):
            if key in call:
                check(call[key], f"calls[{index}].{key}")
        if "aliases" in call:
            try:
                _check_aliases(call, shared)
            except (KeyError, TypeError) as error:
                raise ValueError(f"calls[{index}].aliases: malformed ({error!r})") from error
            except ValueError as error:
                raise ValueError(f"calls[{index}].{error}") from error


def loads(text: str) -> dict[str, Any]:
    """Return the case of a case file text.

    Raises:
        ValueError: If the text is not a case of the supported format, if an object of it
            holds a key twice, or if a value or the aliases of a call are malformed (see
            ``validate``).
    """
    document = json.loads(text, object_pairs_hook=_unique_keys)
    if not isinstance(document, dict) or document.get("format") != FORMAT:
        raise ValueError(f"not a golden case of format {FORMAT}")
    validate(document)
    return document
