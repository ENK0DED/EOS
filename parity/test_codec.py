"""Tests of the golden case format and of the recording of calls.

Run from the repository root::

    uv run --frozen --no-sync pytest parity -p no:cacheprovider
"""

import base64
import dataclasses
import enum
import json
import math
import shlex
import signal
import struct
from pathlib import Path
from types import FrameType
from typing import Any, Callable, Optional

import numpy as np
import pytest

from parity import codec
from parity.case import Case, aliases, function_name, names_function


def _bits(value: float) -> str:
    return struct.pack(">d", value).hex()


def _roundtrip(value: Any) -> Any:
    """Encode, write, read and decode a value like a case file does."""
    text = codec.dumps({"format": codec.FORMAT, "value": codec.encode(value)})
    return codec.decode(codec.loads(text)["value"])


def _within_seconds(seconds: int, function: Callable[[], Any]) -> Any:
    """Call a function, and fail if it has not returned after some seconds.

    For a reader that must not run without end: the test fails instead of the test run
    standing still.
    """

    def stop(number: int, frame: Optional[FrameType]) -> None:
        del number, frame
        raise TimeoutError(f"no result after {seconds} s")

    before = signal.signal(signal.SIGALRM, stop)
    signal.alarm(seconds)
    try:
        return function()
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, before)


class _Level(enum.IntEnum):
    HIGH = 3


class _Name(enum.StrEnum):
    EOS = "eos"


class _Plain(enum.Enum):
    ONE = 1


def scale(values: np.ndarray, factor: float, out: np.ndarray, offset: float = 1.0) -> float:
    """Write ``values * factor + offset`` into ``out`` and return the sum."""
    if factor == 0.0:
        raise ZeroDivisionError("division by zero")
    out[:] = values * factor + offset
    return float(out.sum())


def _reads_a_missing_attribute(value: float) -> float:
    """Raise ``AttributeError`` here, as a target with a mistake does."""
    return value + codec.no_such_name  # type: ignore[attr-defined]


def retype(items: list[Any], table: dict[str, Any]) -> None:
    """Change values to others that Python takes as equal, and the order of a dict."""
    items[0] = True
    table["b"] = table.pop("b")
    table["a"] = table.pop("a")


def combine(a: np.ndarray, b: np.ndarray, parts: list[np.ndarray]) -> np.ndarray:
    """Add ``b`` to ``a`` in place and return ``a`` itself."""
    a += b
    return a


def place(a: list[np.ndarray], b: np.ndarray, copy: bool = False) -> None:
    """Put ``b`` itself, or a copy of it, into the list ``a``."""
    a[0] = b.copy() if copy else b


def place_keys(table: dict[str, Any]) -> None:
    """Leave a table as it is."""


class _Subclass(np.ndarray):
    """An array class of a library, as pandas and astropy have them."""


def halves(x: np.ndarray, divisor: float, scale: list[float]) -> dict[str, Any]:
    """Return ``x / divisor`` per element in two forms."""
    if divisor == 0.0:
        raise ZeroDivisionError("float division by zero")
    return {"array": x / divisor, "list": [float(value / divisor) for value in x], "count": 3}


def first(x: np.ndarray) -> np.ndarray:
    """Return the first element only."""
    return x[:1].copy()


class TestEncode:
    """``encode`` and ``decode``: a value as it stands in a case file."""

    @pytest.mark.parametrize(
        "value",
        [
            0.0,
            -0.0,
            1.0,
            0.1,
            5e-324,
            1.7976931348623157e308,
            math.inf,
            -math.inf,
            math.nan,
            struct.unpack(">d", bytes.fromhex("fff8000000000abc"))[0],
            struct.unpack(">d", bytes.fromhex("7ff0000000000001"))[0],
        ],
    )
    def test_float_keeps_its_bits(self, value: float) -> None:
        encoded = codec.encode(value)
        assert encoded == {"$f64": _bits(value), "repr": repr(value)}
        assert _bits(_roundtrip(value)) == _bits(value)

    def test_a_numpy_scalar_is_not_a_python_value(self) -> None:
        # 1.0 / 0.0 raises for Python floats and is infinity for numpy scalars: a case must say
        # which of the two a function got.
        assert codec.encode(np.float64(-0.0)) == {
            "$np": {"dtype": "<f8", "b64": "AAAAAAAAAIA="},
            "repr": "-0.0",
        }
        assert codec.encode(np.float64(-0.0)) != codec.encode(-0.0)
        assert codec.encode(np.int64(7)) == {
            "$np": {"dtype": "<i8", "b64": "BwAAAAAAAAA="},
            "repr": "7",
        }
        assert codec.encode(np.int64(7)) != codec.encode(7)
        assert codec.encode(np.bool_(True)) == {
            "$np": {"dtype": "|b1", "b64": "AQ=="},
            "repr": "True",
        }
        assert codec.encode(np.float32(1.5))["$np"]["dtype"] == "<f4"
        for scalar in (np.float64(-0.0), np.float64(math.nan), np.int64(-7), np.int32(5)):
            decoded = _roundtrip(scalar)
            assert type(decoded) is type(scalar)
            assert decoded.tobytes() == scalar.tobytes()
        assert type(_roundtrip(np.bool_(True))) is np.bool_

    def test_plain_values_stay_plain_json(self) -> None:
        value = {"none": None, "flag": True, "count": -3, "text": "ä$", "items": [1, "a", None]}
        assert codec.encode(value) == value
        assert _roundtrip(value) == value
        assert _roundtrip((1, (2, 3))) == [1, [2, 3]]

    @pytest.mark.parametrize(
        "array",
        [
            np.array([1.5, -0.0, math.nan, math.inf]),
            np.arange(24, dtype=np.float64).reshape(2, 3, 4),
            np.array([[1, -2], [3, 2**62]], dtype=np.int64),
            np.array([True, False, True]),
            np.array([1, 2, 3], dtype=np.int32),
            np.array([1.5, 2.5], dtype=np.float32),
            np.array([0, 255], dtype=np.uint8),
            np.zeros((0, 3)),
            np.array(4.25),
        ],
    )
    def test_array_keeps_type_shape_and_bytes(self, array: Any) -> None:
        array = np.asarray(array)
        decoded = _roundtrip(array)
        assert decoded.dtype == array.dtype
        assert decoded.shape == array.shape
        assert decoded.tobytes() == array.tobytes()
        assert decoded.flags.writeable

    def test_the_memory_layout_of_an_array_is_recorded(self) -> None:
        # The same values give other sums in another layout: [1, 0] in C order, [0, 0] in
        # Fortran order.
        plain = np.zeros((8, 2))
        plain[:4, 0] = (1e16, 1.0, -1e16, 1.0)
        fortran = np.asfortranarray(plain)
        assert plain.sum(axis=0).tolist() != fortran.sum(axis=0).tolist()
        assert "order" not in codec.encode(plain)["$nd"]
        assert codec.encode(fortran)["$nd"]["order"] == "F"
        assert codec.encode(fortran) != codec.encode(plain)
        # The elements are stored in the order of the indices in every layout.
        assert codec.array_bytes(codec.encode(fortran)["$nd"]) == plain.tobytes()
        decoded = _roundtrip(fortran)
        assert decoded.flags.f_contiguous and not decoded.flags.c_contiguous
        assert decoded.tolist() == plain.tolist()

        view = np.arange(8, dtype=np.float64)[::2]
        strided = codec.encode(view)["$nd"]
        assert (strided["order"], strided["strides"]) == ("strided", [16])
        assert _roundtrip(view).tolist() == [0.0, 2.0, 4.0, 6.0]
        backwards = codec.encode(np.arange(3.0)[::-1])["$nd"]
        assert (backwards["order"], backwards["strides"]) == ("strided", [-8])
        # One dimension and a single column are contiguous both ways: numpy treats them as C.
        assert "order" not in codec.encode(np.asfortranarray(np.zeros((4, 1))))["$nd"]
        assert "order" not in codec.encode(np.asfortranarray(np.zeros(4)))["$nd"]

        document = codec.share(
            {"calls": [{"args": {"c": codec.encode(plain), "f": codec.encode(fortran)}}] * 2}
        )
        assert len(document["shared"]) == 2
        assert codec.normalize(document)["calls"][0]["args"]["f"]["$nd"]["order"] == "F"

    def test_large_arrays_are_compressed_only_if_that_helps(self) -> None:
        zeros = codec.encode(np.zeros(1000))["$nd"]
        assert "zlib" in zeros and "b64" not in zeros
        noise = np.frombuffer(np.random.default_rng(1).bytes(8000), dtype=np.float64)
        random = codec.encode(noise)["$nd"]
        assert "b64" in random and "zlib" not in random
        small = codec.encode(np.zeros(4))["$nd"]
        assert "b64" in small
        assert _roundtrip(np.zeros(1000)).tolist() == [0.0] * 1000

    def test_bytes_and_dataclasses(self) -> None:
        @dataclasses.dataclass(frozen=True)
        class Params:
            power_w: float
            curve: Optional[tuple[tuple[float, float], ...]] = None
            values: Any = None

        assert _roundtrip(b"\x00\x01\xff") == b"\x00\x01\xff"
        decoded = _roundtrip(Params(5.0, ((0.0, 0.5),), np.array([1, 2])))
        assert decoded["power_w"] == 5.0 and decoded["curve"] == [[0.0, 0.5]]
        assert decoded["values"].tolist() == [1, 2]

    @pytest.mark.parametrize(
        ("value", "error"),
        [
            (2**63, ValueError),
            ({1: "a"}, TypeError),
            ({"$f64": "a"}, ValueError),
            ({"$shared": "s0"}, ValueError),
            (np.array([1, "a"], dtype=object), TypeError),
            (np.array([1 + 2j]), TypeError),
            (object(), TypeError),
            ({1, 2}, TypeError),
            # Values that would look like another value in the file.
            (_Level.HIGH, TypeError),
            (_Name.EOS, TypeError),
            (_Plain.ONE, TypeError),
            (bytearray(b"ab"), TypeError),
            (np.array([1.0, 2.0], dtype=">f8"), TypeError),
            (np.frombuffer(b"\x02\xff", dtype=np.bool_), ValueError),
            ("\ud800", ValueError),
            ({"\ud800": 1}, ValueError),
            (np.float64(1.0).astype(np.complex128), TypeError),
        ],
    )
    def test_unsupported_values_are_rejected(self, value: Any, error: type[Exception]) -> None:
        with pytest.raises(error):
            codec.encode(value)

    def test_an_array_in_unaligned_memory_is_refused(self) -> None:
        # The reported defect: the record of this array was that of an aligned one, but
        # numpy copies it through its buffer and gives other results.
        values = np.zeros(8200)
        values[0], values[5000], values[8195] = 1e16, -1e16, 0.5
        memory = bytearray(values.nbytes + 1)
        unaligned = np.ndarray(values.shape, dtype="f8", buffer=memory, offset=1)
        unaligned[:] = values
        assert not unaligned.flags.aligned and unaligned.tobytes() == values.tobytes()
        # Aligned: one pairwise sum. Unaligned: one per 8192 elements of the buffer.
        assert (float(values.sum()), float(unaligned.sum())) == (0.0, 0.5)
        with pytest.raises(ValueError, match="the memory of an array is not aligned"):
            codec.encode(unaligned)
        assert codec.decode(codec.encode(unaligned.copy())).tobytes() == values.tobytes()

    def test_an_array_in_another_byte_order_is_refused(self) -> None:
        swapped = np.array([1.0, 2.0], dtype=">f8")
        with pytest.raises(TypeError, match="is not in native byte order: numpy copies"):
            codec.encode(swapped)
        assert "$nd" in codec.encode(swapped.astype("<f8"))

    @pytest.mark.parametrize(
        "array",
        [
            np.ma.array([1.0, 2.0], mask=[True, False]),
            np.zeros((2, 2)).view(np.matrix),
            np.zeros(2).view(np.recarray),
            np.zeros(2).view(_Subclass),
        ],
    )
    def test_an_array_of_a_subclass_is_refused(self, array: Any) -> None:
        # The reported defect: a masked array was recorded as its data, mask dropped.
        assert isinstance(array, np.ndarray)
        with pytest.raises(TypeError, match="an array of the subclass .* is not supported"):
            codec.encode(array)
        assert "$nd" in codec.encode(np.asarray(array))

    def test_a_read_only_array_is_recorded(self) -> None:
        array = np.arange(3.0)
        assert "writeable" not in codec.encode(array)["$nd"]
        array.flags.writeable = False
        node = codec.encode(array)["$nd"]
        assert list(node) == ["dtype", "shape", "writeable", "b64"]
        assert node["writeable"] is False
        decoded = _roundtrip(array)
        assert not decoded.flags.writeable and decoded.tolist() == [0.0, 1.0, 2.0]
        # A broadcast array is read-only, and one element in memory.
        broadcast = codec.encode(np.broadcast_to(np.float64(2.5), (3,)))["$nd"]
        assert (broadcast["order"], broadcast["strides"]) == ("strided", [0])
        assert broadcast["writeable"] is False
        writeable = {"dtype": "<f8", "shape": [0], "writeable": True, "b64": ""}
        with pytest.raises(ValueError, match="only written as false"):
            codec.decode({"$nd": writeable})
        # The stored form of the bytes does not hide it.
        document = {"calls": [{"result": codec.encode(array)}]}
        assert codec.normalize(document)["calls"][0]["result"]["$nd"]["writeable"] is False

    def test_malformed_values_are_rejected(self) -> None:
        with pytest.raises(ValueError, match="16 hex digits"):
            codec.decode({"$f64": "3ff0"})
        with pytest.raises(ValueError, match="has 8 bytes"):
            codec.decode({"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA8D8="}})
        with pytest.raises(ValueError, match="not supported"):
            codec.decode({"$nd": {"dtype": "<c16", "shape": [0], "b64": ""}})
        with pytest.raises(ValueError, match="not in the case"):
            codec.decode({"$shared": "s0"})
        with pytest.raises(ValueError, match="order 'K' is not supported"):
            codec.decode({"$nd": {"dtype": "<f8", "shape": [0], "order": "K", "b64": ""}})
        with pytest.raises(ValueError, match="not a golden case"):
            codec.loads('{"format": "something else"}')
        # Bytes that are stored twice: one reading would hide the other.
        zeros = codec.encode(np.zeros(1000))["$nd"]
        twice = {**zeros, "b64": base64.b64encode(np.ones(1000).tobytes()).decode("ascii")}
        with pytest.raises(ValueError, match="holds its bytes once"):
            codec.decode({"$nd": twice})
        with pytest.raises(ValueError, match="holds its bytes once"):
            codec.normalize({"calls": [{"result": {"$nd": twice}}]})


class TestMalformed:
    """Records that the recorder cannot write: the readers refuse them alike."""

    def test_a_layout_that_no_array_has_is_rejected(self) -> None:
        # The reported defect: the Rust loader refused these, ``decode`` read them.
        two = codec.encode(np.array([1.0, 2.0]))["$nd"]
        four = codec.encode(np.arange(4.0).reshape(2, 2))["$nd"]
        for inner, message in [
            # One dimension is C order, which has no order entry.
            ({**two, "order": "F"}, "in Fortran order is in C order as well"),
            ({**two, "shape": [2, 1], "order": "F"}, "in Fortran order is in C order as well"),
            ({**four, "order": "F", "strides": [8, 16]}, "strides with the order 'F'"),
            # An array without elements is C order whatever its shape.
            (
                {"dtype": "<f8", "shape": [2, 0], "order": "F", "b64": ""},
                "in Fortran order is in C order as well",
            ),
            # An order that is written is a string: null is not "no order".
            ({**two, "order": None}, "order: expected a string"),
            ({**four, "order": None, "strides": [8, 16]}, "order: expected a string"),
            ({**two, "order": 1}, "order: expected a string"),
            ({**four, "strides": [16, 8]}, "strides without the order 'strided'"),
            # The strides of C order and of Fortran order are not "strided".
            ({**two, "order": "strided", "strides": [8]}, "are C order"),
            ({**four, "order": "strided", "strides": [16, 8]}, "are C order"),
            ({**four, "order": "strided", "strides": [8, 16]}, "are Fortran order"),
            ({**two, "order": "strided", "strides": [8, 8]}, "2 strides for 1 dimensions"),
            ({**two, "order": "strided", "strides": [16.0]}, "strides is not a list of ints"),
            ({**two, "order": "strided"}, "strides is not a list of ints"),
            # np.broadcast_to(x, (2,)) holds one element: both must be that one.
            ({**two, "order": "strided", "strides": [0]}, "0 and 1 are one place in memory"),
            (
                {**four, "order": "strided", "strides": [0, 8]},
                "0 and 2 are one place in memory",
            ),
            # Strides that are no multiples of the element size are unaligned memory.
            (
                {**two, "order": "strided", "strides": [1]},
                "the stride 1 of dimension 0 is not a multiple of the 8 bytes",
            ),
            (
                {**four, "order": "strided", "strides": [32, -12]},
                "the stride -12 of dimension 1 is not a multiple of the 8 bytes",
            ),
        ]:
            with pytest.raises(ValueError, match=message):
                codec.decode({"$nd": inner})
            with pytest.raises(ValueError, match=message):
                codec.loads(json.dumps({"format": codec.FORMAT, "value": {"$nd": inner}}))
        # What the recorder writes for such arrays is read.
        base = np.arange(6.0).reshape(2, 3)
        for array in (
            np.broadcast_to(np.float64(2.5), (3,)),
            np.broadcast_to(base[0], (4, 3)),
            base[:, ::2],
            base[::-1],
            base.T,
            base[:, :1],
            np.arange(6, dtype=np.uint8)[::3],
        ):
            assert _roundtrip(array).tolist() == array.tolist()

    def test_an_unknown_entry_of_a_tagged_value_is_rejected(self) -> None:
        # The reported defect: the comparison of a recording with its file kept only the
        # inner object of an array, so an entry next to it was dropped unseen.
        array = codec.encode(np.array([1.0, 2.0]))
        for node, message in [
            ({**array, "other": 1}, "unexpected entry 'other' next to '\\$nd'"),
            ({"$nd": {**array["$nd"], "other": 1}}, "unexpected entry 'other' in '\\$nd'"),
            ({**codec.encode(np.float64(0.5)), "other": 1}, "unexpected entry 'other' next to"),
            ({**codec.encode(0.5), "other": 1}, "unexpected entry 'other' next to '\\$f64'"),
            ({**codec.encode(b"ab"), "other": 1}, "unexpected entry 'other' next to '\\$bytes'"),
            ({"$shared": "s0", "other": 1}, "unexpected entry 'other' next to '\\$shared'"),
        ]:
            with pytest.raises(ValueError, match=message):
                codec.decode(node, {"s0": array})
            document = {
                "format": codec.FORMAT,
                "shared": {"s0": array},
                "calls": [{"result": node}],
            }
            with pytest.raises(ValueError, match=message):
                codec.normalize(document)
            with pytest.raises(ValueError, match=message):
                codec.loads(json.dumps(document))

    def test_a_shared_value_that_refers_to_another_one_is_rejected(self) -> None:
        # The reported defect: a reference inside the shared table was followed, without
        # end for one that leads to itself. The Rust loader reads the table before any
        # reference can be followed, and --check took a chain for "same content".
        array = codec.encode(np.arange(2.0))
        reference = {"$shared": "s0"}
        for shared, message in [
            ({"s0": {"$shared": "s0"}}, "'s0' refers to the shared value 's0'"),
            ({"s0": {"$shared": "s1"}, "s1": array}, "'s0' refers to the shared value 's1'"),
            ({"s0": {"$shared": "s1"}, "s1": {"$shared": "s0"}}, "refers to the shared value"),
            ({"s0": [1, {"a": {"$shared": "s1"}}], "s1": array}, "'s0' refers to the shared"),
        ]:
            document = {"format": codec.FORMAT, "shared": shared, "calls": [{"result": reference}]}
            for read in (
                lambda document=document: codec.loads(json.dumps(document)),
                lambda document=document: codec.validate(document),
                lambda document=document: codec.normalize(document),
                lambda shared=shared: codec.decode(reference, shared),
            ):
                with pytest.raises(ValueError, match=message):
                    _within_seconds(10, read)
        # An entry that holds a reference fails also if no value uses it.
        unused = {"format": codec.FORMAT, "shared": {"s0": array, "s1": {"$shared": "s0"}}}
        with pytest.raises(ValueError, match="shared.s1: .*'s1' refers to the shared value 's0'"):
            codec.loads(json.dumps(unused))
        with pytest.raises(ValueError, match="shared value 's9' is not in the case"):
            codec.normalize({"shared": {"s0": array}, "calls": [{"result": {"$shared": "s9"}}]})
        # The table of a case that the recorder writes holds arrays and bytes.
        used = {"format": codec.FORMAT, "shared": {"s0": array}, "calls": [{"result": reference}]}
        assert codec.decode(
            codec.loads(json.dumps(used))["calls"][0]["result"], {"s0": array}
        ).tolist() == [0.0, 1.0]

    def test_the_golden_files_are_what_the_readers_accept(self) -> None:
        # The checks above must not refuse what the recorder writes.
        files = sorted((Path(__file__).parent / "golden").rglob("*.json"))
        assert len(files) >= 100
        for file in files:
            codec.loads(file.read_text(encoding="ascii"))


def clear(a: list[Any], b: list[Any]) -> None:
    """Empty the first list."""
    del b
    a.clear()


def nothing(*arrays: np.ndarray) -> None:
    """Take arrays and do nothing."""
    del arrays


class TestMalformedAliases:
    """Alias groups that the recorder cannot write."""

    @staticmethod
    def _document(function: Any, *arguments: Any) -> dict[str, Any]:
        """Return a case of one call as it is read from its file."""
        case = Case(f"demo/{function.__name__}", function, "A demo.")
        case.call("x", *arguments)
        return codec.loads(codec.dumps(case.document({})))

    @staticmethod
    def _read(document: dict[str, Any]) -> dict[str, Any]:
        return codec.loads(json.dumps(document))

    def test_groups_before_the_call_must_fit_the_values_after_it(self) -> None:
        # The reported defect: without groups after the call those before it were taken
        # over, also where the call had removed one of their paths.
        inner = [1]
        document = self._document(clear, [inner], inner)
        (call,) = document["calls"]
        group = {"kind": "same", "paths": [["args", "a", 0], ["args", "b"]]}
        assert call["aliases"] == {"before": [group], "after": []}
        assert call["after"] == {"a": []}
        del call["aliases"]["after"]
        with pytest.raises(
            ValueError, match=r"aliases.before, after the call: the path \['args', 'a', 0\] does"
        ):
            self._read(document)
        # One object has one value after the call as well.
        call["after"] = {"b": [2]}
        with pytest.raises(ValueError, match="are one object and hold different values"):
            self._read(document)

    def test_arrays_that_share_no_memory_are_no_overlap_group(self) -> None:
        x = np.arange(6.0)
        views = {"even": x[::2], "odd": x[1::2], "low": x[:2], "high": x[4:], "all": x}
        views["bytes"] = x.view(np.uint8)[4:12]

        def read(*members: tuple[str, int]) -> dict[str, Any]:
            document = self._document(nothing, *views.values())
            positions = {name: position for position, name in enumerate(views)}
            (call,) = document["calls"]
            call["aliases"] = {
                "before": [
                    {
                        "kind": "overlap",
                        "members": [
                            {"path": ["args", "arrays", positions[name]], "offset": offset}
                            for name, offset in members
                        ],
                    }
                ]
            }
            return self._read(document)

        # What the recorder writes: all six views are connected by shared elements.
        recorded = self._document(nothing, *views.values())["calls"][0]["aliases"]["before"]
        assert [group["kind"] for group in recorded] == ["overlap"]
        assert [member["offset"] for member in recorded[0]["members"]] == [0, 8, 0, 32, 0, 4]
        for members in [
            (("even", 0), ("all", 0), ("odd", 8)),
            (("low", 0), ("all", 0), ("high", 32)),
            (("low", 0), ("bytes", 4)),
            (("bytes", 4), ("all", 0)),
        ]:
            read(*members)
        for members, message in [
            ((("low", 0), ("high", 32)), r"'arrays', 3\] shares no memory with the others"),
            ((("low", 0), ("high", 64)), r"'arrays', 3\] shares no memory with the others"),
            # The same range of addresses, and no byte in common.
            ((("even", 0), ("odd", 8)), r"'arrays', 1\] shares no memory with the others"),
            (
                (("low", 0), ("high", 4)),
                r"the array at \['args', 'arrays', 3\] lies 4 bytes from the array at "
                r"\['args', 'arrays', 2\], which is not a multiple of the 8 bytes",
            ),
            ((("low", 8), ("all", 8)), "count from its lowest address, the lowest .* is at 8"),
            ((("low", 0),), "at least two paths"),
            ((("low", 0), ("low", 0)), "is in the group twice"),
        ]:
            with pytest.raises(ValueError, match=message):
                read(*members)
        # Two pairs that overlap, and nothing between them.
        pairs = {name: codec.encode(np.zeros(2)) for name in "abcd"}
        offsets = {"a": 0, "b": 8, "c": 32, "d": 40}
        apart: list[dict[str, Any]] = [
            {"path": ["args", name], "offset": offsets[name]} for name in pairs
        ]
        with pytest.raises(ValueError, match=r"\['args', 'c'\] shares no memory with the others"):
            self._read(self._grouped(pairs, {"kind": "overlap", "members": apart}))
        apart[2]["offset"], apart[3]["offset"] = 16, 24
        self._read(self._grouped(pairs, {"kind": "overlap", "members": apart}))

    @staticmethod
    def _grouped(
        values: dict[str, Any],
        group: dict[str, Any],
        after: Optional[dict[str, Any]] = None,
    ) -> dict[str, Any]:
        """Return a case of one call with golden values as arguments and one group."""
        call = {"label": "x", "args": values, "result": None, "aliases": {"before": [group]}}
        if after is not None:
            call["after"] = after
        return {"format": codec.FORMAT, "calls": [call]}

    def test_arrays_of_different_element_sizes_are_aligned_together(self) -> None:
        # The reported defect: only arrays with elements up to the size of those at the
        # lowest address were looked at, so a float64 array one byte after an int16 array
        # passed. numpy puts a float64 at a multiple of 8 and an int16 at an even address.
        def group(arrays: dict[str, tuple[Any, int]]) -> dict[str, Any]:
            members = [{"path": ["args", name], "offset": at} for name, (_, at) in arrays.items()]
            values = {name: codec.encode(array) for name, (array, _) in arrays.items()}
            return self._grouped(values, {"kind": "overlap", "members": members})

        bytes16 = np.zeros(16, dtype=np.uint8)
        for arrays in (
            # A uint8 view may start at any byte: one byte before a float64 as well.
            {"a": (np.zeros(9, np.uint8), 0), "b": (np.zeros(1, np.float64), 1)},
            {"a": (bytes16[7:], 0), "b": (bytes16[8:].view(np.float64), 1)},
            {"a": (np.zeros(8, np.uint8), 2), "b": (np.zeros(4, np.int16), 0)},
            {"a": (np.zeros(2, np.float64), 0), "b": (np.zeros(1, np.int32), 12)},
        ):
            self._read(group(arrays))
        for arrays, message in [
            (
                {"a": (np.zeros(2, np.int16), 0), "b": (np.zeros(1, np.float64), 1)},
                r"the array at \['args', 'a'\] lies 1 bytes from the array at \['args', 'b'\], "
                "which is not a multiple of the 2 bytes",
            ),
            (
                {
                    "a": (np.zeros(9, np.uint8), 0),
                    "b": (np.zeros(1, np.float64), 1),
                    "c": (np.zeros(1, np.float64), 2),
                },
                r"the array at \['args', 'c'\] lies 1 bytes from the array at \['args', 'b'\], "
                "which is not a multiple of the 8 bytes",
            ),
            (
                {"a": (np.zeros(2, np.float64), 0), "b": (np.zeros(1, np.int32), 10)},
                r"the array at \['args', 'b'\] lies 10 bytes from the array at \['args', 'a'\]",
            ),
        ]:
            with pytest.raises(ValueError, match=message):
                self._read(group(arrays))

    def test_one_object_is_compared_by_its_content_not_by_its_text(self) -> None:
        # The reported defect: the two readers decided differently. Python compared the
        # entries of the file (their order, a missing repr), Rust took any NaN for any NaN.
        same = {"kind": "same", "paths": [["args", "a"], ["args", "b"]]}
        array = codec.encode(np.array([1.0, 2.0]))
        number = codec.encode(1.0)
        packed = codec.encode(np.arange(100.0))
        assert "zlib" in packed["$nd"]
        unpacked = {"$nd": {"dtype": "<f8", "shape": [100], "b64": ""}}
        unpacked["$nd"]["b64"] = base64.b64encode(np.arange(100.0).tobytes()).decode("ascii")
        for a, b in [
            (array, {"$nd": dict(reversed(array["$nd"].items()))}),
            ([number], [{"$f64": number["$f64"]}]),
            (packed, unpacked),
            ({"x": [number], "y": 1}, {"x": [number], "y": 1}),
        ]:
            self._read(self._grouped({"a": a, "b": b}, same))

        def bits(pattern: int) -> np.ndarray:
            return np.array([pattern], dtype=np.uint64).view(np.float64)

        nan = codec.encode(float("nan"))
        other_nan = {"$f64": "fff8000000000000"}
        for a, b in [
            # One object has one bit pattern: a NaN is not any other NaN here.
            (codec.encode(bits(0x7FF8000000000000)), codec.encode(bits(0xFFF8000000000000))),
            (codec.encode(bits(0x7FF8000000000000)), codec.encode(bits(0x7FF0000000000001))),
            ([nan], [other_nan]),
            (codec.encode(np.array([0.0])), codec.encode(np.array([-0.0]))),
            # Type, layout and the read-only mark belong to the object.
            (array, codec.encode(np.array([1.0, 2.0], dtype=np.float32))),
            (codec.encode(np.zeros((2, 2))), codec.encode(np.zeros((2, 2), order="F"))),
            (codec.encode(np.zeros(4)), codec.encode(np.zeros(4).reshape(2, 2))),
            (array, {"$nd": {**array["$nd"], "writeable": False}}),
            ([1], [True]),
            ([1], [number]),
            ({"x": 1, "y": 2}, {"y": 2, "x": 1}),
        ]:
            with pytest.raises(ValueError, match="are one object and hold different values"):
                self._read(self._grouped({"a": a, "b": b}, same))
        # The same bits are one object, also for a NaN.
        self._read(self._grouped({"a": [other_nan], "b": [other_nan]}, same))

    def test_arrays_that_overlap_hold_the_same_bytes_there(self) -> None:
        # The reported defect: two arrays at the same place with different values passed,
        # also as a group before the call that was taken over for the time after it.
        one = codec.encode(np.array([1.0, 2.0]))
        other = codec.encode(np.array([1.0, 3.0]))
        members = [{"path": ["args", name], "offset": 0} for name in ("a", "b")]
        group = {"kind": "overlap", "members": members}
        self._read(self._grouped({"a": one, "b": one}, group))
        with pytest.raises(
            ValueError,
            match=r"aliases.before: the arrays at \['args', 'a'\] and \['args', 'b'\] hold "
            "different bytes at the offset 14",
        ):
            self._read(self._grouped({"a": one, "b": other}, group))
        with pytest.raises(
            ValueError,
            match=r"aliases.before, after the call: the arrays at \['args', 'a'\] and "
            r"\['args', 'b'\] hold different bytes at the offset 14",
        ):
            self._read(self._grouped({"a": one, "b": one}, group, after={"b": other}))
        # Views of other element types and steps are compared byte by byte.
        x = np.arange(6.0)
        shifted = [{"path": ["args", "a"], "offset": 0}, {"path": ["args", "b"], "offset": 4}]
        values = {"a": codec.encode(x), "b": codec.encode(x.view(np.uint32)[1::2])}
        assert values["b"]["$nd"]["strides"] == [8]
        self._read(self._grouped(values, {"kind": "overlap", "members": shifted}))
        changed = x.copy()
        changed.view(np.uint32)[5] += 1
        values["b"] = codec.encode(changed.view(np.uint32)[1::2])
        with pytest.raises(ValueError, match="hold different bytes at the offset 20"):
            self._read(self._grouped(values, {"kind": "overlap", "members": shifted}))

    def test_groups_of_another_form_are_rejected(self) -> None:
        inner = [1]
        document = self._document(clear, [inner], inner)
        (call,) = document["calls"]
        same = {"kind": "same", "paths": [["args", "a", 0], ["args", "b"]]}
        for aliases_entry, message in [
            ({"after": []}, "'before' is missing"),
            ({"before": [same], "after": [], "other": 1}, "unexpected entry 'other'"),
            ({"before": [{**same, "kind": "equal"}], "after": []}, "kind 'equal' is not known"),
            ({"before": [{**same, "members": []}], "after": []}, "unexpected entry 'members'"),
            (
                {"before": [{"kind": "same", "paths": [["args", "a", 0], ["args", "c"]]}]},
                r"the path \['args', 'c'\] does not exist",
            ),
            (
                {"before": [{"kind": "same", "paths": [["args", "a", 0], ["result"]]}]},
                r"the path \['result'\] does not exist",
            ),
            (
                {"before": [{"kind": "same", "paths": [["args", "a", 0], ["args", "a", True]]}]},
                "a path is a list of names and positions",
            ),
            (
                {"before": [{"kind": "same", "paths": [["args", "a"], ["args", "b"]]}]},
                "are one object and hold different values",
            ),
            ({"before": [same], "after": [same]}, "are only written if they differ"),
            ({"before": []}, "a call without alias groups has no entry"),
        ]:
            call["aliases"] = aliases_entry
            with pytest.raises(ValueError, match=message):
                self._read(document)


class TestDumps:
    """``dumps`` and ``loads``: the text of a case file."""

    def test_dumps_has_a_fixed_layout(self) -> None:
        document = {
            "format": codec.FORMAT,
            "calls": [{"label": "a", "args": {"x": codec.encode(0.5), "n": [1, 2]}, "empty": {}}],
        }
        assert codec.dumps(document) == (
            "{\n"
            ' "format": "eos-golden/3",\n'
            ' "calls": [\n'
            "  {\n"
            '   "label": "a",\n'
            '   "args": {\n'
            '    "x": {"$f64": "3fe0000000000000", "repr": "0.5"},\n'
            '    "n": [1, 2]\n'
            "   },\n"
            '   "empty": {}\n'
            "  }\n"
            " ]\n"
            "}\n"
        )
        assert json.loads(codec.dumps(document)) == document
        assert codec.dumps({"text": "ä"}) == '{\n "text": "\\u00e4"\n}\n'

    def test_a_key_that_occurs_twice_is_refused(self) -> None:
        # The reported defect: json.loads keeps the last of two equal keys, so a file with
        # two "case" keys read like the recorded one. The Rust loader rejects it.
        text = '{"format": "eos-golden/3", "case": "a/other", "case": "a/scale"}'
        assert json.loads(text)["case"] == "a/scale"
        with pytest.raises(ValueError, match="the key 'case' occurs twice in one object"):
            codec.loads(text)
        nested = '{"format": "eos-golden/3", "calls": [{"args": {"x": 1, "x": 2}}]}'
        with pytest.raises(ValueError, match="the key 'x' occurs twice"):
            codec.loads(nested)
        assert codec.loads('{"format": "eos-golden/3", "a": {"x": 1}, "b": {"x": 2}}')


class TestShare:
    """``share`` and ``normalize``: values that are stored once."""

    def test_repeated_arrays_are_shared(self) -> None:
        table = np.random.default_rng(2).random(16)
        other = np.random.default_rng(3).random(16)
        calls = [
            {"args": {"table": codec.encode(table), "x": codec.encode(1.0)}},
            {"args": {"table": codec.encode(table), "other": codec.encode(other)}},
            {"args": {"tiny": codec.encode(np.zeros(1))}, "result": codec.encode(np.zeros(1))},
        ]
        document = codec.share({"format": codec.FORMAT, "calls": calls})
        assert list(document) == ["format", "shared", "calls"]
        assert document["shared"] == {"s0": codec.encode(table)}
        assert document["calls"][0]["args"]["table"] == {"$shared": "s0"}
        assert document["calls"][1]["args"]["other"] == codec.encode(other)
        # Short values are not worth a reference.
        assert document["calls"][2]["args"]["tiny"] == codec.encode(np.zeros(1))
        decoded = codec.decode(document["calls"][1]["args"], document["shared"])
        assert decoded["table"].tobytes() == table.tobytes()
        assert codec.normalize(document) == codec.normalize(
            {"format": codec.FORMAT, "calls": calls}
        )
        # Nothing repeats: no table.
        single = {"format": codec.FORMAT, "calls": calls[:1]}
        assert codec.share(single) is single

    def test_normalize_ignores_how_arrays_are_stored(self) -> None:
        zeros = np.zeros(1000)
        packed = {"calls": [{"result": codec.encode(zeros)}]}
        assert "zlib" in packed["calls"][0]["result"]["$nd"]
        raw = base64.b64encode(zeros.tobytes()).decode("ascii")
        plain = {"calls": [{"result": {"$nd": {"dtype": "<f8", "shape": [1000], "b64": raw}}}]}
        assert codec.normalize(packed) == plain
        assert codec.normalize(plain) == plain


class TestFirstDifference:
    """``first_difference``: where two cases differ."""

    def test_first_difference_is_that_of_the_file_not_of_python(self) -> None:
        assert codec.first_difference({"a": [1, {"b": 2}]}, {"a": [1, {"b": 2}]}) is None
        assert codec.first_difference({"a": [1, {"b": 2}]}, {"a": [1, {"b": 3}]}) == ".a[1].b"
        # Python takes 1 and True as equal, and dicts with other key order too.
        assert codec.first_difference([1], [True]) == "[0]"
        assert codec.first_difference({"x": 1.0}, {"x": 1}) == ".x"
        order = codec.first_difference({"a": 1, "b": 2}, {"b": 2, "a": 1})
        assert order is not None and "keys in the order" in order
        assert codec.first_difference({"a": 1}, {"a": 1, "b": 2}) == ".b (only in one of them)"
        assert codec.first_difference([1, 2], [1]) == ". (lengths 2 and 1)"


class TestCase:
    """``Case``: the recording of the calls of a function."""

    def test_case_records_arguments_result_and_changes(self) -> None:
        case = Case("demo/scale", scale, "A demo.")
        values = np.array([1.0, 2.0])
        out = np.zeros(2)
        assert case.call("doubles", values, 2.0, out) == 8.0
        document = case.document({"TZ": "UTC"})
        assert document["format"] == codec.FORMAT
        assert document["case"] == "demo/scale"
        assert document["function"] == "parity.test_codec:scale"
        assert document["pinned"] == {"TZ": "UTC"}
        assert set(document["reference"]) == {"commit", "python", "lock", "libraries", "platform"}
        (call,) = document["calls"]
        assert list(call) == ["label", "args", "result", "after"]
        # Arguments by parameter name as they were before the call, defaults included.
        assert list(call["args"]) == ["values", "factor", "out", "offset"]
        assert codec.decode(call["args"]["out"]).tolist() == [0.0, 0.0]
        assert codec.decode(call["args"]["offset"]) == 1.0
        assert codec.decode(call["result"]) == 8.0
        # Only the argument the call changed is recorded again.
        assert list(call["after"]) == ["out"]
        assert codec.decode(call["after"]["out"]).tolist() == [3.0, 5.0]

    def test_case_records_an_exception(self) -> None:
        case = Case("demo/scale", scale, "A demo.")
        assert case.call("zero factor", np.array([1.0]), 0.0, np.zeros(1)) is None
        (call,) = case.document({})["calls"]
        assert call["raises"] == {"type": "ZeroDivisionError", "message": "division by zero"}
        assert "result" not in call and "after" not in call

    def test_case_refuses_a_mistake_of_the_target(self) -> None:
        case = Case("case/reads_a_missing_attribute", _reads_a_missing_attribute, "A mistake.")
        with pytest.raises(ValueError, match="mistake in the target"):
            case.call("missing name", 1.0)

    def test_case_records_an_attribute_error_of_called_code(self) -> None:
        # shlex.split reads from its argument: the AttributeError is raised in shlex.py, by the
        # called code for its input, and is an outcome like any other exception.
        case = Case("case/split", shlex.split, "An AttributeError that called code raises.")
        assert case.call("an int for a string", 5) is None
        (call,) = case.document({})["calls"]
        assert call["raises"]["type"] == "AttributeError"

    def test_case_needs_calls_and_distinct_labels(self) -> None:
        case = Case("demo/scale", scale, "A demo.")
        with pytest.raises(ValueError, match="no calls"):
            case.document({})
        case.call("a", np.array([1.0]), 1.0, np.zeros(1))
        with pytest.raises(ValueError, match="used twice"):
            case.call("a", np.array([1.0]), 1.0, np.zeros(1))

    def test_case_records_changes_python_takes_as_equal(self) -> None:
        case = Case("demo/retype", retype, "A demo.")
        case.call("one to true", [1], {"a": 1, "b": 2})
        (call,) = case.document({})["calls"]
        assert call["args"] == {"items": [1], "table": {"a": 1, "b": 2}}
        assert call["after"] == {"items": [True], "table": {"b": 2, "a": 1}}
        assert list(call["after"]["table"]) == ["b", "a"]

    def test_a_sweep_records_its_number_of_elements(self) -> None:
        case = Case("demo/halves", halves, "A demo.")
        case.sweep("three values", ("x", "scale"), np.array([1.0, 2.0, 3.0]), 2.0, [1.0, 1.0, 1.0])
        (call,) = case.document({})["calls"]
        assert list(call) == ["label", "sweep", "args", "result"]
        assert call["sweep"] == {"count": 3, "args": ["x", "scale"]}
        for label, args, message in (
            ("no elements", (np.zeros(0), 2.0, []), "one length of at least 1"),
            ("two lengths", (np.zeros(3), 2.0, [1.0]), "one length of at least 1"),
            ("a scalar", (np.zeros(3), 2.0, [1.0] * 3), "no parameter 'y'"),
            ("raises", (np.zeros(3), 0.0, [1.0] * 3), "must not raise"),
        ):
            swept = ("x", "y") if label == "a scalar" else ("x", "scale")
            with pytest.raises(ValueError, match=message):
                case.sweep(label, swept, *args)
        with pytest.raises(ValueError, match="names its swept parameters"):
            case.sweep("nothing swept", (), np.zeros(3), 2.0, [])
        short = Case("demo/first", first, "A demo.")
        with pytest.raises(ValueError, match="must return 3 results"):
            short.sweep("one result", ("x",), np.zeros(3))


class TestAliases:
    """``aliases``: values of a call that are one object or share memory."""

    def test_case_records_which_values_are_one_object(self) -> None:
        case = Case("demo/combine", combine, "A demo.")
        one = np.array([1.0, 2.0])
        case.call("independent", one.copy(), one.copy(), [])
        case.call("the same array twice", one, one, [])
        base = np.arange(6.0)
        case.call("views of one array", base[:4], base[2:], [base, base])
        document = case.document({})
        independent, same, views = document["calls"]
        # Before the call no two arguments are one object, after it the result is the first.
        assert independent["aliases"] == {
            "before": [],
            "after": [{"kind": "same", "paths": [["args", "a"], ["result"]]}],
        }
        assert same["aliases"] == {
            "before": [{"kind": "same", "paths": [["args", "a"], ["args", "b"]]}],
            "after": [{"kind": "same", "paths": [["args", "a"], ["args", "b"], ["result"]]}],
        }
        assert codec.decode(same["result"], document["shared"]).tolist() == [2.0, 4.0]
        parts = [["args", "parts", 0], ["args", "parts", 1]]
        members = [
            {"path": ["args", "a"], "offset": 0},
            {"path": ["args", "b"], "offset": 16},
            {"path": ["args", "parts", 0], "offset": 0},
            {"path": ["args", "parts", 1], "offset": 0},
        ]
        assert views["aliases"] == {
            "before": [
                {"kind": "same", "paths": parts},
                {"kind": "overlap", "members": members},
            ],
            "after": [
                {"kind": "same", "paths": [["args", "a"], ["result"]]},
                {"kind": "same", "paths": parts},
                {"kind": "overlap", "members": [*members, {"path": ["result"], "offset": 0}]},
            ],
        }
        # Equal arguments in two calls are stored once, which says nothing about aliases.
        assert aliases([(("args", "a"), one.copy()), (("args", "b"), one.copy())]) == []
        assert list(same) == ["label", "args", "result", "after", "aliases"]

    def test_a_call_without_aliases_has_no_key(self) -> None:
        case = Case("demo/scale", scale, "A demo.")
        case.call("doubles", np.array([1.0, 2.0]), 2.0, np.zeros(2))
        (call,) = case.document({})["calls"]
        assert "aliases" not in call

    def test_aliases_that_the_call_does_not_change_are_recorded_once(self) -> None:
        case = Case("demo/scale", scale, "A demo.")
        values = np.array([1.0, 2.0])
        case.call("in place", values, 2.0, values)
        (call,) = case.document({})["calls"]
        assert call["aliases"] == {
            "before": [{"kind": "same", "paths": [["args", "values"], ["args", "out"]]}]
        }

    def test_the_direction_of_an_overlap_is_recorded(self) -> None:
        # The reported defect: f(x[:-1], x[1:]) and f(x[1:], x[:-1]) gave one record.
        x = np.arange(5.0)
        forward = aliases([(("args", "a"), x[:-1]), (("args", "b"), x[1:])])
        backward = aliases([(("args", "a"), x[1:]), (("args", "b"), x[:-1])])
        assert forward == [
            {
                "kind": "overlap",
                "members": [
                    {"path": ["args", "a"], "offset": 0},
                    {"path": ["args", "b"], "offset": 8},
                ],
            }
        ]
        assert backward[0]["members"] == [
            {"path": ["args", "a"], "offset": 8},
            {"path": ["args", "b"], "offset": 0},
        ]

    def test_the_offsets_say_which_members_overlap(self) -> None:
        # The reported defect: a group is a connected set and did not say which pairs
        # overlap. With the offsets, shapes and strides it does: the first and the last of
        # these share nothing, [0, 16) and [24, 48).
        x = np.arange(6.0)
        (group,) = aliases([(("a",), x[:2]), (("b",), x[1:4]), (("c",), x[3:])])
        assert [member["offset"] for member in group["members"]] == [0, 8, 24]
        assert not np.shares_memory(x[:2], x[3:])
        # A reversed view starts at its highest address, a strided one where it starts.
        (group,) = aliases([(("a",), x[::-1]), (("b",), x[1::2]), (("c",), x[:1])])
        assert [member["offset"] for member in group["members"]] == [40, 8, 0]
        # Rows of one matrix share nothing with each other, columns cross them.
        matrix = np.arange(6.0).reshape(2, 3)
        (group,) = aliases([(("a",), matrix[0]), (("b",), matrix[1]), (("c",), matrix[:, 2])])
        assert [member["offset"] for member in group["members"]] == [0, 24, 16]
        # Interleaved views are in one range of addresses and share no element.
        assert aliases([(("a",), x[::2]), (("b",), x[1::2])]) == []

    def test_aliases_that_the_call_creates_are_recorded(self) -> None:
        # The reported defect: the parts were collected before the call only, and the
        # values of both arguments are unchanged by it.
        case = Case("demo/place", place, "A demo.")
        x = np.arange(3.0)
        case.call("puts b into a", [x.copy()], x)
        case.call("a copy of b", [x.copy()], x, copy=True)
        placed, copied = case.document({})["calls"]
        assert "after" not in placed
        assert placed["aliases"] == {
            "before": [],
            "after": [{"kind": "same", "paths": [["args", "a", 0], ["args", "b"]]}],
        }
        assert "aliases" not in copied

    def test_a_path_is_a_list_of_names_and_positions(self) -> None:
        # The reported defect: in a dotted path the key "a.b" was the nested keys a and b.
        shared = np.zeros(2)
        dotted = {"a.b": shared, "c[0]": shared}
        nested = {"a": {"b": shared}, "c": [shared]}
        case = Case("demo/place_keys", place_keys, "A demo.")
        case.call("keys with dots", dotted)
        case.call("nested keys", nested)
        first_call, second_call = case.document({})["calls"]
        assert first_call["aliases"]["before"] == [
            {"kind": "same", "paths": [["args", "table", "a.b"], ["args", "table", "c[0]"]]}
        ]
        assert second_call["aliases"]["before"] == [
            {"kind": "same", "paths": [["args", "table", "a", "b"], ["args", "table", "c", 0]]}
        ]


class TestNamesFunction:
    """``names_function`` and ``function_name``: a case names its function."""

    def test_a_compiled_function_is_named_by_its_source(self) -> None:
        from akkudoktoreos.devices.models import inverter

        assert function_name(inverter.ac_charge_factor) == (
            "akkudoktoreos.devices.models.inverter:ac_charge_factor"
        )

    def test_a_case_names_its_function(self) -> None:
        assert names_function("models/inverter/ac_charge_factor", "pkg.inverter:ac_charge_factor")
        assert names_function(
            "models/inverter/ac_charge_factor_each", "pkg.inverter:ac_charge_factor"
        )
        assert names_function("time/now/utc", "pkg.time:Clock.now")
        assert names_function("gbm/binning/find_thresholds", "pkg.binning:_find_thresholds")
        assert not names_function("gbm/binning/thresholds", "pkg.binning:_find_thresholds")
        assert not names_function("gbm/binning/_", "pkg.binning:__")
        assert not names_function("numeric/njit_true_div", "pkg.numeric:python_true_div")
        assert not names_function("numeric/python_true_division", "pkg.numeric:python_true_div")
        with pytest.raises(ValueError, match="does not name its function"):
            Case("demo/other", scale, "A demo.")
