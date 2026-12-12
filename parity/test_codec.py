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
import struct
from typing import Any, Optional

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
def test_float_keeps_its_bits(value: float) -> None:
    encoded = codec.encode(value)
    assert encoded == {"$f64": _bits(value), "repr": repr(value)}
    assert _bits(_roundtrip(value)) == _bits(value)


def test_a_numpy_scalar_is_not_a_python_value() -> None:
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
    assert codec.encode(np.bool_(True)) == {"$np": {"dtype": "|b1", "b64": "AQ=="}, "repr": "True"}
    assert codec.encode(np.float32(1.5))["$np"]["dtype"] == "<f4"
    for scalar in (np.float64(-0.0), np.float64(math.nan), np.int64(-7), np.int32(5)):
        decoded = _roundtrip(scalar)
        assert type(decoded) is type(scalar)
        assert decoded.tobytes() == scalar.tobytes()
    assert type(_roundtrip(np.bool_(True))) is np.bool_


def test_plain_values_stay_plain_json() -> None:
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
def test_array_keeps_type_shape_and_bytes(array: Any) -> None:
    array = np.asarray(array)
    decoded = _roundtrip(array)
    assert decoded.dtype == array.dtype
    assert decoded.shape == array.shape
    assert decoded.tobytes() == array.tobytes()
    assert decoded.flags.writeable


def test_the_memory_layout_of_an_array_is_recorded() -> None:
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


def test_large_arrays_are_compressed_only_if_that_helps() -> None:
    zeros = codec.encode(np.zeros(1000))["$nd"]
    assert "zlib" in zeros and "b64" not in zeros
    noise = np.frombuffer(np.random.default_rng(1).bytes(8000), dtype=np.float64)
    random = codec.encode(noise)["$nd"]
    assert "b64" in random and "zlib" not in random
    small = codec.encode(np.zeros(4))["$nd"]
    assert "b64" in small
    assert _roundtrip(np.zeros(1000)).tolist() == [0.0] * 1000


def test_bytes_and_dataclasses() -> None:
    @dataclasses.dataclass(frozen=True)
    class Params:
        power_w: float
        curve: Optional[tuple[tuple[float, float], ...]] = None
        values: Any = None

    assert _roundtrip(b"\x00\x01\xff") == b"\x00\x01\xff"
    decoded = _roundtrip(Params(5.0, ((0.0, 0.5),), np.array([1, 2])))
    assert decoded["power_w"] == 5.0 and decoded["curve"] == [[0.0, 0.5]]
    assert decoded["values"].tolist() == [1, 2]


class _Level(enum.IntEnum):
    HIGH = 3


class _Name(enum.StrEnum):
    EOS = "eos"


class _Plain(enum.Enum):
    ONE = 1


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
def test_unsupported_values_are_rejected(value: Any, error: type[Exception]) -> None:
    with pytest.raises(error):
        codec.encode(value)


def test_malformed_values_are_rejected() -> None:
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


def test_dumps_has_a_fixed_layout() -> None:
    document = {
        "format": codec.FORMAT,
        "calls": [{"label": "a", "args": {"x": codec.encode(0.5), "n": [1, 2]}, "empty": {}}],
    }
    assert codec.dumps(document) == (
        "{\n"
        ' "format": "eos-golden/2",\n'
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


def test_repeated_arrays_are_shared() -> None:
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
    assert codec.normalize(document) == codec.normalize({"format": codec.FORMAT, "calls": calls})
    # Nothing repeats: no table.
    single = {"format": codec.FORMAT, "calls": calls[:1]}
    assert codec.share(single) is single


def test_normalize_ignores_how_arrays_are_stored() -> None:
    zeros = np.zeros(1000)
    packed = {"calls": [{"result": codec.encode(zeros)}]}
    assert "zlib" in packed["calls"][0]["result"]["$nd"]
    raw = base64.b64encode(zeros.tobytes()).decode("ascii")
    plain = {"calls": [{"result": {"$nd": {"dtype": "<f8", "shape": [1000], "b64": raw}}}]}
    assert codec.normalize(packed) == plain
    assert codec.normalize(plain) == plain


def test_first_difference_is_that_of_the_file_not_of_python() -> None:
    assert codec.first_difference({"a": [1, {"b": 2}]}, {"a": [1, {"b": 2}]}) is None
    assert codec.first_difference({"a": [1, {"b": 2}]}, {"a": [1, {"b": 3}]}) == ".a[1].b"
    # Python takes 1 and True as equal, and dicts with other key order too.
    assert codec.first_difference([1], [True]) == "[0]"
    assert codec.first_difference({"x": 1.0}, {"x": 1}) == ".x"
    order = codec.first_difference({"a": 1, "b": 2}, {"b": 2, "a": 1})
    assert order is not None and "keys in the order" in order
    assert codec.first_difference({"a": 1}, {"a": 1, "b": 2}) == ".b (only in one of them)"
    assert codec.first_difference([1, 2], [1]) == ". (lengths 2 and 1)"


def scale(values: np.ndarray, factor: float, out: np.ndarray, offset: float = 1.0) -> float:
    """Write ``values * factor + offset`` into ``out`` and return the sum."""
    if factor == 0.0:
        raise ZeroDivisionError("division by zero")
    out[:] = values * factor + offset
    return float(out.sum())


def test_case_records_arguments_result_and_changes() -> None:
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


def test_case_records_an_exception() -> None:
    case = Case("demo/scale", scale, "A demo.")
    assert case.call("zero factor", np.array([1.0]), 0.0, np.zeros(1)) is None
    (call,) = case.document({})["calls"]
    assert call["raises"] == {"type": "ZeroDivisionError", "message": "division by zero"}
    assert "result" not in call and "after" not in call


def _reads_a_missing_attribute(value: float) -> float:
    """Raise ``AttributeError`` here, as a target with a mistake does."""
    return value + codec.no_such_name  # type: ignore[attr-defined]


def test_case_refuses_a_mistake_of_the_target() -> None:
    case = Case("case/reads_a_missing_attribute", _reads_a_missing_attribute, "A mistake.")
    with pytest.raises(ValueError, match="mistake in the target"):
        case.call("missing name", 1.0)


def test_case_records_an_attribute_error_of_called_code() -> None:
    # shlex.split reads from its argument: the AttributeError is raised in shlex.py, by the
    # called code for its input, and is an outcome like any other exception.
    case = Case("case/split", shlex.split, "An AttributeError that called code raises.")
    assert case.call("an int for a string", 5) is None
    (call,) = case.document({})["calls"]
    assert call["raises"]["type"] == "AttributeError"


def test_case_needs_calls_and_distinct_labels() -> None:
    case = Case("demo/scale", scale, "A demo.")
    with pytest.raises(ValueError, match="no calls"):
        case.document({})
    case.call("a", np.array([1.0]), 1.0, np.zeros(1))
    with pytest.raises(ValueError, match="used twice"):
        case.call("a", np.array([1.0]), 1.0, np.zeros(1))


def test_a_compiled_function_is_named_by_its_source() -> None:
    from akkudoktoreos.devices.models import inverter

    assert function_name(inverter.ac_charge_factor) == (
        "akkudoktoreos.devices.models.inverter:ac_charge_factor"
    )


def retype(items: list[Any], table: dict[str, Any]) -> None:
    """Change values to others that Python takes as equal, and the order of a dict."""
    items[0] = True
    table["b"] = table.pop("b")
    table["a"] = table.pop("a")


def test_case_records_changes_python_takes_as_equal() -> None:
    case = Case("demo/retype", retype, "A demo.")
    case.call("one to true", [1], {"a": 1, "b": 2})
    (call,) = case.document({})["calls"]
    assert call["args"] == {"items": [1], "table": {"a": 1, "b": 2}}
    assert call["after"] == {"items": [True], "table": {"b": 2, "a": 1}}
    assert list(call["after"]["table"]) == ["b", "a"]


def combine(a: np.ndarray, b: np.ndarray, parts: list[np.ndarray]) -> np.ndarray:
    """Add ``b`` to ``a`` in place and return ``a`` itself."""
    a += b
    return a


def test_case_records_which_values_are_one_object() -> None:
    case = Case("demo/combine", combine, "A demo.")
    one = np.array([1.0, 2.0])
    case.call("independent", one.copy(), one.copy(), [])
    case.call("the same array twice", one, one, [])
    base = np.arange(6.0)
    case.call("views of one array", base[:4], base[2:], [base, base])
    document = case.document({})
    independent, same, views = document["calls"]
    # The result is the first argument itself in every call.
    assert independent["aliases"] == [{"kind": "same", "paths": ["args.a", "result"]}]
    assert same["aliases"] == [{"kind": "same", "paths": ["args.a", "args.b", "result"]}]
    assert codec.decode(same["result"], document["shared"]).tolist() == [2.0, 4.0]
    assert views["aliases"] == [
        {"kind": "same", "paths": ["args.a", "result"]},
        {"kind": "same", "paths": ["args.parts[0]", "args.parts[1]"]},
        {
            "kind": "overlap",
            "paths": ["args.a", "args.b", "args.parts[0]", "args.parts[1]", "result"],
        },
    ]
    # Equal arguments in two calls are stored once, which says nothing about aliases.
    assert aliases([("args.a", one.copy()), ("args.b", one.copy())]) == []
    assert list(same) == ["label", "args", "result", "after", "aliases"]


def halves(x: np.ndarray, divisor: float, scale: list[float]) -> dict[str, Any]:
    """Return ``x / divisor`` per element in two forms."""
    if divisor == 0.0:
        raise ZeroDivisionError("float division by zero")
    return {"array": x / divisor, "list": [float(value / divisor) for value in x], "count": 3}


def test_a_sweep_records_its_number_of_elements() -> None:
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


def first(x: np.ndarray) -> np.ndarray:
    """Return the first element only."""
    return x[:1].copy()


def test_a_case_names_its_function() -> None:
    assert names_function("models/inverter/ac_charge_factor", "pkg.inverter:ac_charge_factor")
    assert names_function("models/inverter/ac_charge_factor_each", "pkg.inverter:ac_charge_factor")
    assert names_function("time/now/utc", "pkg.time:Clock.now")
    assert names_function("gbm/binning/find_thresholds", "pkg.binning:_find_thresholds")
    assert not names_function("gbm/binning/thresholds", "pkg.binning:_find_thresholds")
    assert not names_function("gbm/binning/_", "pkg.binning:__")
    assert not names_function("numeric/njit_true_div", "pkg.numeric:python_true_div")
    assert not names_function("numeric/python_true_division", "pkg.numeric:python_true_div")
    with pytest.raises(ValueError, match="does not name its function"):
        Case("demo/other", scale, "A demo.")
